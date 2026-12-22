//! 未决片段会阻止发布，后续片段仍可合成。放行录音需要核对摘要并取得所有者明确授权。
use super::*;
use crate::tts::reading_ai::listening::{Confidence, Fault};
use std::io::Write;

pub(super) fn score(a: &Assessment) -> u8 {
    if a.signal == Signal::Invalid {
        return 0;
    }
    let mut points = 100u8;
    if a.signal == Signal::Suspicious {
        points = points.saturating_sub(25)
    }
    points = points.saturating_sub(match a.heard {
        decision::Match::Exact => 0,
        decision::Match::Discrepancy => 15,
        decision::Match::Numeric | decision::Match::Unintelligible => 60,
        _ => 40,
    });
    points.saturating_sub(match (a.finding.fault, a.finding.confidence) {
        (Fault::Clean, Confidence::High) => 0,
        (Fault::Clean | Fault::Uncertain, _) => 10,
        (_, Confidence::High) => 35,
        _ => 20,
    })
}

impl Task<'_> {
    // Keep one complete playable file per take, including combined split
    // attempts. Do not expose or reuse the internal half-packets as choices.
    pub(super) async fn retain(
        self,
        clip: &Clip,
        attempt: i64,
        detail: &Retake,
        reviewed: Option<(&Assessment, &Settings)>,
    ) -> Result<()> {
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, true).await {
            tx.commit().await?;
            return Err(e);
        }
        let existing:Option<String>=sqlx::query_scalar("SELECT fingerprint FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND attempt=? AND kind='candidate'")
            .bind(self.id).bind(self.ordinal).bind(attempt).fetch_optional(&mut *tx).await?;
        if let Some(hash) = existing {
            if hash != clip.hash {
                return Err(Stop::Changed.into());
            }
            return Ok(());
        }
        // Only include enabled checks. In particular, a skipped transcript
        // is not evidence for a perfect match. Do not retain provider text.
        let mut evidence = json!({});
        if let Some((verdict, settings)) = reviewed {
            if settings.transcribe && clip.signal != Signal::Invalid {
                evidence["transcript"] = json!(verdict.heard);
            }
            if settings.acoustic {
                evidence["signal"] = clip.metrics();
            }
            if settings.tones && clip.signal != Signal::Invalid {
                let raw: Option<String> = sqlx::query_scalar(
                    "SELECT result FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND attempt=? AND kind='tone' AND fingerprint=?")
                    .bind(self.id).bind(self.ordinal).bind(attempt).bind(&clip.hash).fetch_optional(&mut *tx).await?;
                let report = raw
                    .as_deref()
                    .map(serde_json::from_str::<crate::tts::reading_ai::detection::ToneReport>)
                    .transpose()?
                    .unwrap_or_default();
                evidence["tones"] = json!(report);
            }
        }
        let a = reviewed.map(|(assessment, _)| assessment);
        let value = json!({"evidence":evidence,"issue":a.filter(|x|!x.clear()).map(Assessment::issue),"score":a.map(score),
            "seed":detail.seed,"split":detail.split,"reading_method":detail.reading_method,"duration_ms":clip.ms,
            "manual":attempt>=3 && reviewed.is_none()});
        let (stage, mut f) = self.worker.files.stage_file()?;
        f.write_all(&clip.bytes)?;
        f.sync_all()?;
        let path = format!("audio/tmp-jobs/{}/{}.mp3", self.id, uuid::Uuid::new_v4());
        sqlx::query("INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint,result,file_path) VALUES(?,?,?,'candidate',?,?,?)")
            .bind(self.id).bind(self.ordinal).bind(attempt).bind(&clip.hash).bind(value.to_string()).bind(&path).execute(&mut *tx).await?;
        self.worker.files.publish(&stage, &path)?;
        if let Err(e) = tx.commit().await {
            let _ = std::fs::remove_file(self.worker.files.resolve(&path)?);
            return Err(e.into());
        }
        Ok(())
    }

    pub(super) async fn defer(self, issue: &str) -> Result<()> {
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        let n=sqlx::query("UPDATE tts_auto_jobs SET checked=checked+1,phase='generating',issue=?,current_part=NULL
             WHERE job_id=? AND checked=? AND EXISTS(SELECT 1 FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND kind='candidate' AND attempt=0 AND file_path IS NOT NULL)")
            .bind(issue).bind(self.id).bind(self.ordinal).bind(self.id).bind(self.ordinal).execute(&mut *tx).await?;
        if n.rows_affected() != 1 {
            return Err(Stop::Changed.into());
        }
        crate::tts::queue::pending::schedule_finish(&mut tx, self.id, self.ordinal, None).await?;
        sqlx::query("UPDATE tts_auto_calls SET file_path=NULL WHERE job_id=? AND ordinal=? AND kind IN ('synthesis','second')")
            .bind(self.id).bind(self.ordinal).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn manual(
        self,
        speech: &Speech<'_>,
        part: i64,
        attempt: i64,
        rule: Option<String>,
    ) -> Result<()> {
        let (start,end):(i64,i64)=sqlx::query_as("SELECT start_char,end_char FROM tts_job_chunks WHERE job_id=? AND ordinal=? AND status='done'")
            .bind(self.id).bind(part).fetch_one(&self.worker.pool).await?;
        let span = Span::new(speech.source, speech.offsets, start as usize, end as usize)?;
        let trial = if let Some(rule) = &rule {
            let layer = speech.policy.retake_layer().ok_or(Stop::Changed)?;
            Some(Trial::Correct(layer.preferred(rule), rule))
        } else {
            None
        };
        let task = Task {
            ordinal: part,
            ..self
        };
        let take = speech
            .alternative(task, &span, attempt, trial, 1, false)
            .await?;
        if let Some((clip, detail)) = take {
            task.retain(&clip, attempt, &detail, None).await?;
        }
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = task.gate(&mut tx, true).await {
            tx.commit().await?;
            return Err(e);
        }
        sqlx::query("UPDATE tts_auto_jobs SET manual_part=NULL,manual_attempt=NULL,manual_rule=NULL WHERE job_id=?").bind(self.id).execute(&mut *tx).await?;
        sqlx::query("UPDATE tts_auto_calls SET file_path=NULL WHERE job_id=? AND ordinal=? AND attempt=? AND kind='synthesis'").bind(self.id).bind(part).bind(attempt).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

impl Worker {
    pub(in crate::tts::worker) async fn check_pending(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let pending:Option<(i64,String,Option<String>)>=sqlx::query_as("SELECT ordinal,fingerprint,result->>'issue' FROM tts_auto_calls
            WHERE job_id=? AND kind='candidate' AND attempt=0 AND file_path IS NOT NULL ORDER BY ordinal LIMIT 1")
            .bind(id).fetch_optional(&mut *tx).await?;
        if let Some((part, hash, issue)) = pending {
            if self.boundary_in(&mut tx, id).await? {
                sqlx::query("UPDATE tts_auto_jobs SET phase='review',current_part=?,review_digest=?,issue=? WHERE job_id=?").bind(part+1).bind(hash).bind(issue).bind(id).execute(&mut *tx).await?;
                sqlx::query("UPDATE tts_jobs SET status='paused',lease_owner=NULL,lease_expires_at_ms=NULL,
                    error_code='AUTO_REVIEW',error_message='本节已生成完毕，请在待复核中选定存疑片段',updated_at_ms=? WHERE id=? AND status='running'")
                    .bind(crate::auth::now_ms()).bind(id).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            return Err(Stop::Lost.into());
        }
        Ok(())
    }
}
