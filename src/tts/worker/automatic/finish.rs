//! 仅在单独获准后执行完成步骤。不调用云端听审、不改写既有决定，也不推断所有者选中的片段。
use super::*;
use crate::tts::queue::pending::select_take;
use crate::tts::reading_ai::detection::ToneReport;
use existing::Held;
use listening::{Confidence, Fault, Finding};

pub(super) fn local_checks(mut w: Settings) -> Settings {
    w.listen = Listen::Off;
    w.analyze = None;
    w.acoustic = true;
    w
}

impl Worker {
    pub(super) async fn finishing_ready(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_auto_jobs a JOIN tts_jobs j ON j.id=a.job_id
              WHERE a.job_id=? AND j.chunks_total>0 AND j.chunks_total=j.chunks_done
              AND a.checked=j.chunks_total AND a.manual_part IS NULL
              AND (EXISTS(SELECT 1 FROM tts_finish_parts f WHERE f.job_id=a.job_id)
                OR (a.profile_id='site-workflow' AND a.review_digest IS NULL AND
                  a.checked=(SELECT count(*) FROM tts_auto_calls d WHERE d.job_id=a.job_id AND d.kind='decision'))))",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    // False requests a normal VoiceStudio session only for approved repairs.
    // An already accepted take or a job with no retries never needs that session.
    pub(in crate::tts::worker) async fn finish_scheduled(
        &self,
        id: &str,
        text: &str,
        offsets: &[usize],
        speech: Option<&Speech<'_>>,
    ) -> Result<bool> {
        let mut after = -1_i64;
        loop {
            let rows = sqlx::query("SELECT f.ordinal,f.first_try,f.tries,f.use_text,c.start_char,c.end_char
            FROM tts_finish_parts f JOIN tts_job_chunks c ON c.job_id=f.job_id AND c.ordinal=f.ordinal
            JOIN tts_auto_calls t ON t.job_id=f.job_id AND t.ordinal=f.ordinal
              AND t.kind='candidate' AND t.attempt=0 AND t.file_path IS NOT NULL
            WHERE f.job_id=? AND f.ordinal>? AND c.status='done'
            AND NOT EXISTS(SELECT 1 FROM tts_review_listens l WHERE l.job_id=f.job_id AND l.ordinal=f.ordinal AND l.outcome='pending')
            ORDER BY f.ordinal LIMIT 32")
            .bind(id).bind(after).fetch_all(&self.pool).await?;
            let Some(last) = rows.last() else {
                return Ok(true);
            };
            after = last.get("ordinal");
            if speech.is_none() && rows.iter().any(|r| r.get::<i64, _>("tries") > 0) {
                return Ok(false);
            }
            for row in rows {
                let ordinal = row.get("ordinal");
                let task = Task {
                    worker: self,
                    id,
                    ordinal,
                    binding: speech.and_then(|s| s.binding),
                };
                let span = Span::new(
                    text,
                    offsets,
                    row.get::<i64, _>("start_char") as usize,
                    row.get::<i64, _>("end_char") as usize,
                )?;
                task.finish_one(
                    &span,
                    speech,
                    row.get("first_try"),
                    row.get("tries"),
                    row.get("use_text"),
                )
                .await?;
            }
        }
    }
}

// Prefer audible, complete speech over a nicer delivery with missing words.
// An unscored manual take has no positive transcription evidence. Preserve
// the earlier take on a tie. These ranks are not model confidence scores.
fn rank(
    signal: Signal,
    transcript: Option<&str>,
    finding: Option<&Finding>,
    score: Option<i64>,
) -> (i32, i64) {
    let mut evidence = match transcript {
        Some("exact") => 5,
        Some("discrepancy") => 4,
        None => 3,
        Some("missing" | "extra") => 2,
        _ => 1,
    };
    if let Some(f) = finding {
        match (f.fault, f.confidence) {
            (Fault::Clean, Confidence::High) => (),
            (Fault::Missing | Fault::Repeat | Fault::Substitution, Confidence::High) => {
                evidence = evidence.min(2)
            }
            (Fault::Clean | Fault::Uncertain, _) => (),
            (_, Confidence::High) => evidence = evidence.min(3),
            _ => evidence = evidence.min(4),
        }
    }
    if signal == Signal::Suspicious {
        evidence -= 2;
    }
    (evidence, score.unwrap_or_default())
}

impl Held {
    // Reuse only a verified dictionary rule at an explicit mismatch. The
    // detected sound and the raw listener output are never TTS instructions.
    fn hint(&self, rules: &str, voice: &Speech<'_>, text: &str) -> Option<String> {
        let tones: ToneReport = serde_json::from_value(self.evidence.get("tones")?.clone()).ok()?;
        local_checks::tone_finding(&tones, rules, voice, text).correction
    }

    fn local_match(&self, first: i64) -> bool {
        self.attempt >= first
            && self.clip.signal == Signal::Normal
            && self.evidence["transcript"] == "exact"
            && serde_json::from_str::<Value>(self.row.get("result"))
                .is_ok_and(|v| v["score"] == 100)
    }
    fn rank(&self) -> Result<(i32, i64)> {
        let opinion = self
            .row
            .get::<Option<&str>, _>("opinion")
            .map(serde_json::from_str::<Finding>)
            .transpose()?;
        let info: Value = serde_json::from_str(self.row.get("result"))?;
        Ok(rank(
            self.clip.signal,
            self.evidence["transcript"].as_str(),
            opinion.as_ref(),
            info["score"].as_i64(),
        ))
    }
}

impl Task<'_> {
    async fn finish_one(
        self,
        span: &Span<'_>,
        speech: Option<&Speech<'_>>,
        first: i64,
        tries: i64,
        use_text: bool,
    ) -> Result<()> {
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        sqlx::query("UPDATE tts_auto_jobs SET phase='finishing',current_part=? WHERE job_id=?")
            .bind(self.ordinal + 1)
            .bind(self.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let mut takes = self.held(&span.p, None).await?;
        if tries > 0 {
            let voice = speech.ok_or(Stop::Changed)?;
            let settings = self.settings().await?.ok_or(Stop::Revoked)?;
            let mut checks = local_checks(settings.clone());
            if use_text {
                checks.analyze = Some(settings.analyze.ok_or(Stop::Revoked)?);
            }
            if !checks.transcribe || !checks.retake {
                return Err(Stop::Revoked.into());
            }
            let rules: Option<String> =
                sqlx::query_scalar("SELECT expected_readings FROM tts_auto_jobs WHERE job_id=?")
                    .bind(self.id)
                    .fetch_one(&self.worker.pool)
                    .await?;
            for attempt in first..first + tries {
                // A lease may have changed hands after retain() committed.
                if takes
                    .iter()
                    .any(|t| t.local_match(if use_text { 1 } else { first }))
                {
                    break;
                }
                if takes.iter().any(|t| t.attempt == attempt) {
                    continue;
                }
                let rule = takes
                    .iter()
                    .rev()
                    .filter(|t| t.attempt < attempt)
                    .find_map(|t| {
                        t.hint(
                            rules.as_deref().unwrap_or(voice.manual),
                            voice,
                            span.p.passage,
                        )
                    });
                let trial = voice
                    .policy
                    .retake_layer()
                    .zip(rule.as_deref())
                    .map(|(layer, rule)| Trial::Correct(layer.preferred(rule), rule));
                let next = voice
                    .alternative(self, span, attempt, trial, 1, false)
                    .await;
                let (clip, detail) = match next {
                    Ok(Some(take)) => take,
                    Ok(None) => continue,
                    Err(e)
                        if matches!(
                            e.downcast_ref::<Stop>(),
                            Some(Stop::Uncertain | Stop::Synthesis | Stop::Media)
                        ) =>
                    {
                        break
                    }
                    Err(e) => return Err(e),
                };
                if clip.signal == Signal::Invalid || takes.iter().any(|t| t.clip.hash == clip.hash)
                {
                    continue;
                }
                let check = match self
                    .local(&clip, &span.p, voice, attempt, &checks, false)
                    .await
                {
                    Ok(check) => check,
                    Err(e)
                        if matches!(
                            e.downcast_ref::<Stop>(),
                            Some(
                                Stop::Connect
                                    | Stop::Model
                                    | Stop::Uncertain
                                    | Stop::Offline
                                    | Stop::RateLimit
                                    | Stop::Media
                            )
                        ) =>
                    {
                        break
                    }
                    Err(e) => return Err(e),
                };
                self.retain(&clip, attempt, &detail, Some((&check, &checks)))
                    .await?;
                takes.extend(self.held(&span.p, Some(attempt)).await?);
                takes.sort_by_key(|take| take.attempt);
            }
        }
        let mut best = None;
        let mut usable = vec![];
        for t in &takes {
            if t.clip.signal == Signal::Invalid
                || usable
                    .iter()
                    .any(|prev: &&Held| prev.clip.hash == t.clip.hash)
            {
                continue;
            }
            usable.push(t);
            let quality = t.rank()?;
            if best.is_none_or(|(q, _)| quality > q) {
                best = Some((quality, t));
            }
        }
        let compare = use_text && usable.len() > 1;
        let pick = if compare {
            self.choose_text(span.p.passage, &usable).await?
        } else {
            None
        };
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        if let Some((_, fallback)) = best {
            let t = pick.unwrap_or(fallback);
            let result = if pick.is_some() {
                "text"
            } else if compare {
                "text_fallback"
            } else if t.local_match(first) {
                "local_match"
            } else if usable.len() == 1 {
                "only"
            } else {
                "best"
            };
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
            let tone_note = t.local_match(1)
                && t.evidence
                    .get("tones")
                    .is_some_and(|e| e["aligned"] != true || e["compared"] == 0);
            sqlx::query("UPDATE tts_auto_calls SET result=json_set(result,'$.finish',?,'$.issue',coalesce(result->>'issue','uncertain'),'$.tone_note',json(?))
              WHERE job_id=? AND ordinal=? AND kind='decision'")
                .bind(result).bind(if tone_note{"true"}else{"false"}).bind(self.id).bind(self.ordinal).execute(&mut *tx).await?;
        } else {
            // Silence or severe clipping in every take cannot become a book.
            // Leave the original available to the owner for a targeted repair.
            sqlx::query("DELETE FROM tts_finish_parts WHERE job_id=? AND ordinal=?")
                .bind(self.id)
                .bind(self.ordinal)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
