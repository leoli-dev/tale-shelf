//! 按需听审已保留的候选。放行未决录音或请求本地合成均需另行取得完成授权。
use super::*;
use crate::tts::queue::pending::select_take;
use decision::Match;
use listening::{Confidence, Fault};

pub(super) struct Held {
    pub(super) attempt: i64,
    pub(super) clip: Clip,
    pub(super) evidence: Value,
    pub(super) row: sqlx::sqlite::SqliteRow,
}

impl Held {
    fn eligible(&self) -> bool {
        // A spelling discrepancy can be resolved by listening. Do not let
        // it override missing speech, changed numbers or a broken signal.
        self.clip.signal == Signal::Normal
            && matches!(
                self.evidence["transcript"].as_str(),
                None | Some("exact" | "discrepancy")
            )
    }
}

impl Task<'_> {
    async fn judge_held(self, p: &Passage<'_>, takes: &[Held]) -> Result<Option<usize>> {
        let first = &takes[0];
        if takes.len() == 1 {
            if !first.eligible() {
                return Ok(None);
            }
            let transcript:Option<String> = sqlx::query_scalar(
                "SELECT result FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND attempt=0 AND kind='asr' AND fingerprint=?")
                .bind(self.id).bind(self.ordinal).bind(&first.clip.hash).fetch_optional(&self.worker.pool).await?;
            let heard: decision::Transcript = transcript
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or(decision::Transcript::Verdict(Match::Exact));
            let verdict = self
                .call(0, "listen", &first.clip.hash)
                .run(|conn| async move {
                    listening::listen(
                        &conn,
                        p,
                        &first.clip.bytes,
                        "",
                        None,
                        heard.question(p.passage),
                    )
                    .await
                })
                .await?;
            let clean = verdict.fault == Fault::Clean && verdict.confidence == Confidence::High;
            let confirmed = heard.question(p.passage).is_none() || verdict.confirmed;
            return Ok((clean && confirmed).then_some(0));
        }
        // Each later take challenges the current winner in both orders.
        // A disputed pair cannot win. Keep the incumbent only as a
        // reference so a later take can still win two independent votes.
        let mut best = 0;
        let mut disputed = false;
        for (n, other) in takes.iter().enumerate().skip(1) {
            let base = &takes[best];
            let (ab, ba) = self.duel(p, &base.clip, &other.clip, other.attempt).await?;
            match decision::blind_choice(
                ab,
                ba,
                !disputed && base.eligible(),
                other.eligible(),
                false,
            ) {
                Decision::Keep => (),
                Decision::Replace => {
                    best = n;
                    disputed = false;
                }
                Decision::Undecided => disputed = true,
            }
        }
        Ok((!disputed).then_some(best))
    }

    pub(super) async fn held(self, p: &Passage<'_>, only: Option<i64>) -> Result<Vec<Held>> {
        let rows=sqlx::query("SELECT t.attempt,t.file_path,t.result,t.fingerprint,
            (SELECT l.result FROM tts_auto_calls l WHERE l.job_id=t.job_id AND l.ordinal=t.ordinal
               AND l.attempt=t.attempt AND l.kind='asr' AND l.fingerprint=t.fingerprint) AS asr,
            (SELECT l.result FROM tts_auto_calls l WHERE l.job_id=t.job_id AND l.ordinal=t.ordinal
               AND l.attempt=t.attempt AND l.kind='analysis' AND l.fingerprint=t.fingerprint) AS analysis,
            (SELECT l.result FROM tts_auto_calls l WHERE l.job_id=t.job_id AND l.ordinal=t.ordinal
               AND l.attempt=t.attempt AND l.kind='listen' AND l.fingerprint=t.fingerprint) AS opinion
            FROM tts_auto_calls t WHERE t.job_id=? AND t.ordinal=? AND t.kind='candidate' AND t.file_path IS NOT NULL
            AND (?3 IS NULL OR t.attempt=?3) ORDER BY t.attempt")
            .bind(self.id).bind(self.ordinal).bind(only).fetch_all(&self.worker.pool).await?;
        let mut takes = Vec::new();
        for row in rows {
            let info: Value = serde_json::from_str(row.get("result"))?;
            let measured = info["duration_ms"]
                .as_i64()
                .map(|ms| (row.get("fingerprint"), ms));
            let clip = Clip::stored(self, row.get("file_path"), p.passage, measured).await?;
            if clip.hash != row.get::<&str, _>("fingerprint") {
                return Err(Stop::Changed.into());
            }
            takes.push(Held {
                attempt: row.get("attempt"),
                clip,
                evidence: info["evidence"].clone(),
                row,
            });
        }
        if takes.first().map(|t| t.attempt) != Some(only.unwrap_or(0)) {
            return Err(Stop::Changed.into());
        }
        Ok(takes)
    }

    async fn review_part(self, last: i64, p: &Passage<'_>) -> Result<()> {
        let mut takes = self.held(p, None).await?;
        if takes.last().map(|t| t.attempt) != Some(last) {
            return Err(Stop::Changed.into());
        }
        // Do not bill the same waveform twice after an identical manual retake.
        let mut digests = std::collections::HashSet::new();
        takes.retain(|t| digests.insert(t.clip.hash.clone()));
        let blocked = takes.iter().all(|t| !t.eligible());
        let winner = if blocked {
            None
        } else {
            self.judge_held(p, &takes).await?
        };
        let outcome = if blocked {
            "blocked"
        } else if winner.is_some() {
            "selected"
        } else {
            "undecided"
        };
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        let n=sqlx::query(
            "UPDATE tts_review_listens SET outcome=? WHERE job_id=? AND ordinal=? AND last_attempt=?
             AND outcome='pending' AND EXISTS(SELECT 1 FROM tts_auto_jobs a WHERE a.job_id=tts_review_listens.job_id
               AND a.listen_allowed=1 AND a.profile_version=tts_review_listens.workflow_version)",
        )
        .bind(outcome).bind(self.id).bind(self.ordinal).bind(last)
        .execute(&mut *tx).await?;
        if n.rows_affected() != 1 {
            return Err(Stop::Revoked.into());
        }
        if let Some(n) = winner {
            let t = &takes[n];
            select_take(
                &mut tx,
                self.id,
                self.ordinal,
                t.attempt,
                &t.clip.hash,
                &t.row,
                false,
            )
            .await
            .map_err(|_| Stop::Changed)?;
        }
        tx.commit().await?;
        Ok(())
    }
}

impl Worker {
    pub(in crate::tts::worker) async fn review_existing(&self, id: &str) -> Result<bool> {
        let rows=sqlx::query("SELECT l.ordinal,l.last_attempt,c.start_char,c.end_char
            FROM tts_review_listens l JOIN tts_job_chunks c ON c.job_id=l.job_id AND c.ordinal=l.ordinal
            WHERE l.job_id=? AND l.outcome='pending' ORDER BY l.ordinal")
            .bind(id).fetch_all(&self.pool).await?;
        if rows.is_empty() && !self.finishing_ready(id).await? {
            return Ok(false);
        }
        let source:String=sqlx::query_scalar("SELECT r.text FROM tts_jobs j JOIN section_revisions r ON r.id=j.section_revision_id WHERE j.id=?")
            .bind(id).fetch_one(&self.pool).await?;
        let offsets: Vec<_> = source
            .char_indices()
            .map(|(i, _)| i)
            .chain([source.len()])
            .collect();
        for row in rows {
            let task = Task {
                worker: self,
                id,
                ordinal: row.get("ordinal"),
                binding: None,
            };
            let part = async {
                let span = Span::new(
                    &source,
                    &offsets,
                    row.get::<i64, _>("start_char") as usize,
                    row.get::<i64, _>("end_char") as usize,
                )?;
                task.review_part(row.get("last_attempt"), &span.p).await
            }
            .await;
            if let Err(e) = part {
                let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                if !self.boundary_in(&mut tx, id).await? {
                    tx.commit().await?;
                    return Ok(true);
                }
                // Do not replay a possibly billed call. Untouched parts and
                // pre-upload failures can be submitted again by the owner.
                let reason = e.downcast_ref::<Stop>();
                if !matches!(reason, Some(Stop::Revoked)) {
                    let outcome = if matches!(reason, Some(Stop::Connect)) {
                        "unavailable"
                    } else {
                        "interrupted"
                    };
                    sqlx::query(
                        "UPDATE tts_review_listens SET outcome=? WHERE job_id=? AND ordinal=? AND outcome='pending'",
                    )
                    .bind(outcome).bind(id).bind(task.ordinal).execute(&mut *tx).await?;
                }
                sqlx::query("DELETE FROM tts_review_listens WHERE job_id=? AND outcome='pending'")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                // An unavailable judge must not turn a separately approved
                // local completion into a new bill or a manual voting queue.
                // A revoked grant or changed input must stop both actions.
                if !matches!(
                    reason,
                    Some(
                        Stop::Connect
                            | Stop::Offline
                            | Stop::Uncertain
                            | Stop::Model
                            | Stop::RateLimit
                    )
                ) {
                    sqlx::query("DELETE FROM tts_finish_parts WHERE job_id=?
                        AND NOT EXISTS(SELECT 1 FROM tts_auto_calls d WHERE d.job_id=tts_finish_parts.job_id
                        AND d.ordinal=tts_finish_parts.ordinal AND d.kind='decision')")
                        .bind(id).execute(&mut *tx).await?;
                }
                tx.commit().await?;
                break;
            }
        }
        match self.finish_scheduled(id, &source, &offsets, None).await {
            Ok(false) => return Ok(false),
            Ok(true) => (),
            Err(e) => {
                self.auto_error(id, e).await?;
                return Ok(true);
            }
        }
        if let Err(e) = self.check_pending(id).await {
            if matches!(e.downcast_ref::<Stop>(), Some(Stop::Lost)) {
                return Ok(true);
            }
            return Err(e);
        }
        self.complete(id).await?;
        Ok(true)
    }
}
