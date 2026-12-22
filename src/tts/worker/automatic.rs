//! 按需对每个片段执行质检循环。原始分块归属、合并和发布仍由常规队列管理。
//! 事务内不得发送 HTTP 请求。
use super::*;
use crate::tts::reading_ai::{
    automatic,
    listening::{self, Passage, Vote},
    workflow::{self, Listen, Settings, Site},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use std::fmt;
mod decision;
mod existing;
mod finish;
mod ledger;
mod local_checks;
#[cfg(test)]
pub(in crate::tts) use local_checks::{during_detector_wait, wait_for_detector_settlement};
mod pending;
mod planning;
mod selection;
mod takes;
use decision::{Assessment, Decision, Signal};
pub(in crate::tts) use takes::valid_manual;
use takes::{Clip, Method, Retake, Trial};

#[derive(Clone, Copy)]
struct Task<'a> {
    worker: &'a Worker,
    id: &'a str,
    ordinal: i64,
    binding: Option<&'a reference::Binding>,
}
pub(super) struct Speech<'a> {
    pub ctx: &'a ProviderCtx<'a>,
    pub source: &'a str,
    pub script: &'a planner::script::Script,
    pub offsets: &'a [usize],
    pub policy: &'a planner::Policy,
    pub voice: &'a str,
    pub binding: Option<&'a reference::Binding>,
    pub options: &'a Map<String, Value>,
    pub timeout: Duration,
    pub legacy: bool,
    pub manual: &'a str,
}
struct Span<'a> {
    p: Passage<'a>,
    start: usize,
    end: usize,
}
impl<'a> Span<'a> {
    fn new(text: &'a str, offsets: &[usize], start: usize, end: usize) -> Result<Self> {
        let char_at = |n: usize| offsets.get(n).copied().unwrap_or(text.len());
        let (a, b) = (char_at(start), char_at(end));
        if a >= b || end >= offsets.len() {
            return Err(Stop::Changed.into());
        }
        Ok(Self {
            p: Passage {
                before: &text[char_at(start.saturating_sub(24))..a],
                passage: &text[a..b],
                after: &text[b..char_at(end + 24)],
                focus: None,
                target: None,
            },
            start,
            end,
        })
    }
}
fn digest(x: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(x))
}

#[derive(Debug, Clone, Copy)]
enum Stop {
    Lost,
    SerialRequired,
    Revoked,
    Changed,
    Media,
    Exhausted,
    Uncertain,
    Offline,
    Connect,
    RateLimit,
    Model,
    Synthesis,
    Failed,
}
impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("automatic narration interrupted")
    }
}
impl std::error::Error for Stop {}
impl Stop {
    fn reason(self) -> (&'static str, &'static str) {
        match self {
            Self::Revoked => (
                "AUTO_REVOKED",
                "模型、语音来源、正文或授权已变化，已停止全自动朗读",
            ),
            Self::Changed => ("AUTO_CHANGED", "录音或分段已变化，无法安全继续"),
            Self::Media => ("AUTO_MEDIA", "片段无法解码或超出听审限制，未发布"),
            Self::Exhausted => ("AUTO_EXHAUSTED", "本节自动重读次数已用尽，未发布"),
            Self::Uncertain => ("AUTO_UNCERTAIN", "上次请求结果不明，可能已计费，未自动重发"),
            Self::Connect => ("AUTO_CONNECT", "所选服务暂时无法连接，等待原服务恢复"),
            Self::Offline => ("AUTO_OFFLINE", "未取得完整的服务响应，已停止自动发送"),
            Self::RateLimit => ("AUTO_QUOTA", "所选服务限流或额度不足，未自动重发"),
            Self::Model => ("AUTO_MODEL", "所选服务拒绝请求，请检查密钥和模型权限"),
            Self::Synthesis => ("AUTO_SYNTHESIS", "重读合成失败，未发布"),
            _ => ("AUTO_FAILED", "全自动朗读未完成，未发布"),
        }
    }
}
async fn fail(c: &mut SqliteConnection, id: &str, why: Stop) -> Result<()> {
    let (code, message) = why.reason();
    sqlx::query("UPDATE tts_jobs SET status='failed',control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,
        error_code=?1,error_message=?2,finished_at_ms=?3,updated_at_ms=?3 WHERE id=?4 AND status='running'")
        .bind(code).bind(message).bind(crate::auth::now_ms()).bind(id).execute(&mut *c).await?;
    Ok(())
}

pub(super) fn revoked() -> Box<dyn std::error::Error + Send + Sync> {
    Stop::Revoked.into()
}
impl Worker {
    pub(super) async fn auto_error(
        &self,
        id: &str,
        error: Box<dyn std::error::Error + Send + Sync>,
    ) -> Result<()> {
        if storage_full(error.as_ref()) {
            return self.hold_media(id).await;
        }
        let why = error
            .downcast_ref::<Stop>()
            .copied()
            .unwrap_or(Stop::Failed);
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if self.boundary_in(&mut tx, id).await? && !matches!(why, Stop::Lost) {
            if matches!(
                why,
                Stop::Connect
                    | Stop::Model
                    | Stop::RateLimit
                    | Stop::Offline
                    | Stop::Uncertain
                    | Stop::Synthesis
            ) && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=? AND profile_id=?)",
            )
            .bind(id)
            .bind(workflow::SITE)
            .fetch_one(&mut *tx)
            .await?
            {
                // Only pre-upload connection failures may be retried unattended.
                let (code, message) = why.reason();
                let now = crate::auth::now_ms();
                let retry = matches!(why, Stop::Connect);
                sqlx::query("UPDATE tts_jobs SET status=CASE WHEN ? AND attempts<5 THEN 'retry_wait' ELSE 'paused' END,
                    next_attempt_at_ms=CASE WHEN ? AND attempts<5 THEN ? ELSE NULL END,
                    attempts=attempts+1,control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,error_code=?,error_message=?,updated_at_ms=? WHERE id=? AND status='running'")
                    .bind(retry).bind(retry).bind(now+60_000).bind(code).bind(message).bind(now).bind(id).execute(&mut *tx).await?;
            } else {
                fail(&mut tx, id, why).await?
            }
        }
        tx.commit().await?;
        Ok(())
    }
    pub(super) async fn prepare_auto(&self, id: &str) -> Result<Option<planner::Policy>> {
        let job = sqlx::query(
            "SELECT a.effective_plan, j.planner_json,j.model_key,j.options_json, j.section_revision_id, r.text
          FROM tts_auto_jobs a JOIN tts_jobs j ON j.id=a.job_id
          JOIN section_revisions r ON r.id=j.section_revision_id WHERE a.job_id=?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = job else { return Ok(None) };
        let task = Task {
            worker: self,
            id,
            ordinal: -1,
            binding: None,
        };
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let grant = task.gate(&mut tx, false).await;
        tx.commit().await?;
        grant?;
        let original: planner::Policy = serde_json::from_str(row.get("planner_json"))?;
        let model = row.get::<&str, _>("model_key");
        if !original.narration()
            || !original.supports(model)
            || serde_json::from_str::<Value>(row.get("options_json"))?["language"] != "zh"
        {
            return Err(Stop::Changed.into());
        }
        if let Some(raw) = row.get::<Option<&str>, _>("effective_plan") {
            // Resuming may add validated readings and phrasing, never switch
            // the speech engine, the planner version or the source limits.
            let effective: planner::Policy = serde_json::from_str(raw)?;
            if !effective.supports(model)
                || effective.version != original.version
                || effective.qwen_simplify != original.qwen_simplify
                || effective.qwen_clock != original.qwen_clock
                || effective.max_input_chars != original.max_input_chars
                || effective.chunk_chars != original.chunk_chars
                || std::mem::discriminant(&effective.rule) != std::mem::discriminant(&original.rule)
            {
                return Err(Stop::Changed.into());
            }
            return Ok(Some(effective));
        }
        let text: String = row.get("text");
        let rev: String = row.get("section_revision_id");
        let (policy, n, expected) = task.plan(original, text, &rev).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let gate = task.gate(&mut tx, false).await;
        if gate.is_ok() {
            sqlx::query("UPDATE tts_auto_jobs SET effective_plan=?,readings=?,expected_readings=?,phase='generating' WHERE job_id=? AND effective_plan IS NULL")
                .bind(serde_json::to_string(&policy)?).bind(n as i64).bind(expected).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        gate?;
        Ok(Some(policy))
    }
    // At most one new original may overlap the preceding local checks. Drain
    // a saved prefix after a pause or restart, including any pending retake,
    // before authorizing another send. Never overlap a recheck or manual job.
    pub(super) async fn before_original(
        &self,
        id: &str,
        speech: &Speech<'_>,
        fresh: bool,
    ) -> Result<bool> {
        let mut previous = None;
        loop {
            let (checked, done, total, manual, started, quick): (i64,i64,i64,bool,bool,bool) = sqlx::query_as(
                "SELECT a.checked,j.chunks_done,j.chunks_total,a.manual_part IS NOT NULL,
                    EXISTS(SELECT 1 FROM tts_auto_calls t WHERE t.job_id=j.id AND t.ordinal=a.checked),a.quick
                 FROM tts_auto_jobs a JOIN tts_jobs j ON j.id=a.job_id WHERE a.job_id=?"
            ).bind(id).fetch_one(&self.pool).await?;
            self.pipeline.water(id, done, checked, false);
            if checked > done || done > total || previous == Some(checked) {
                return Err(Stop::Changed.into());
            }
            if manual {
                self.audit_chunk(id, speech, false).await?;
                continue;
            }
            if checked == done {
                return Ok(false);
            }
            // Only speculate on a recording this lease just committed.
            // A restored prefix may already have spent a retry or detector call.
            if fresh
                && checked + 1 == done
                && done < total
                && !started
                && self.pipeline.eligible(&self.pool, id, quick).await?
            {
                return Ok(true);
            }
            previous = Some(checked);
            self.audit_chunk(id, speech, false).await?;
        }
    }

    pub(super) async fn audit_chunk(
        &self,
        id: &str,
        speech: &Speech<'_>,
        checks_only: bool,
    ) -> Result<()> {
        let pending:Option<(i64,i64,Option<String>)>=sqlx::query_as("SELECT manual_part,manual_attempt,manual_rule FROM tts_auto_jobs WHERE job_id=? AND manual_part IS NOT NULL")
            .bind(id).fetch_optional(&self.pool).await?;
        if let Some((ordinal, attempt, rule)) = pending {
            if checks_only {
                return Err(Stop::Changed.into());
            }
            Task {
                worker: self,
                id,
                ordinal,
                binding: speech.binding,
            }
            .manual(speech, ordinal, attempt, rule)
            .await?;
            return self.check_pending(id).await;
        }
        let record=sqlx::query("SELECT c.ordinal,c.start_char,c.end_char,c.file_path,c.recording_hash,c.duration_ms,a.finish_mode,a.quick FROM tts_auto_jobs a JOIN tts_job_chunks c
          ON c.job_id=a.job_id AND c.ordinal=a.checked WHERE a.job_id=? AND c.status='done'")
          .bind(id).fetch_optional(&self.pool).await?;
        let Some(c) = record else { return Ok(()) };
        let task = Task {
            worker: self,
            id,
            ordinal: c.get("ordinal"),
            binding: speech.binding,
        };
        let _audit = self.pipeline.stage(id, task.ordinal, 0, "audit");
        let span = Span::new(
            speech.source,
            speech.offsets,
            c.get::<i64, _>("start_char") as usize,
            c.get::<i64, _>("end_char") as usize,
        )?;
        let path = c.get::<Option<&str>, _>("file_path").ok_or(Stop::Changed)?;
        let measured = c
            .get::<Option<&str>, _>("recording_hash")
            .zip(c.get::<Option<i64>, _>("duration_ms"));
        let base = Clip::stored(task, path, span.p.passage, measured).await?;
        if c.get::<Option<&str>, _>("recording_hash")
            .is_some_and(|h| h != base.hash)
        {
            return Err(Stop::Changed.into());
        }
        let quick: bool = c.get("quick");
        let paired = self.pipeline.eligible(&self.pool, id, quick).await?;
        if checks_only && !paired {
            // The next original is already reserved. Leave checked unchanged
            // until its writer settles and the outer loop drains the prefix.
            return Ok(());
        }
        let mut settings = task.audit_settings(quick).await?;
        let initial = match task
            .assess(&base, &span.p, speech, 0, settings.as_ref(), paired)
            .await
        {
            Err(e) if matches!(e.downcast_ref::<Stop>(), Some(Stop::SerialRequired)) => {
                if checks_only {
                    return Ok(());
                }
                // The last original or a restored prefix has no sibling.
                // Retry once without pairing, through the ordinary claim gates.
                settings = task.audit_settings(quick).await?;
                task.assess(&base, &span.p, speech, 0, settings.as_ref(), false)
                    .await?
            }
            result => result?,
        };
        let issue = initial.issue();
        if initial.clear() {
            return task
                .accept(&base, 0, Retake::default(), None, initial.tone_note)
                .await;
        }
        // Keep ambiguous findings visible. Do not spend a retake on weak
        // evidence or publish an unusable recording to avoid a review.
        if quick
            && initial.signal != Signal::Invalid
            && (!initial.needs_quick_retake() || ledger::remaining_sends(task, 1).await? == 0)
        {
            return task
                .accept(&base, 0, Retake::default(), Some(issue), initial.tone_note)
                .await;
        }
        if checks_only {
            // The next original is using the provider slot. Its response must
            // settle before any retake. The local results are already durable.
            return Ok(());
        }
        if let Some(w) = &settings {
            task.retain(&base, 0, &Retake::default(), Some((&initial, w)))
                .await?
        }
        // In local completion mode only the original can be sent to Astra.
        // All retakes, including those within the initial section limit,
        // skip cloud analysis and the two paid comparison calls.
        let mode = c.get::<Option<&str>, _>("finish_mode");
        let local_retry = quick || mode == Some("local");
        let text_choice = mode == Some("text");
        let retry_settings = settings.clone().map(|w| {
            if local_retry {
                finish::local_checks(w)
            } else {
                w
            }
        });
        let mut fallback = None;
        let local = local_retry
            || settings
                .as_ref()
                .is_some_and(|w| matches!(w.listen, Listen::Off | Listen::Fallback));
        use planner::script::{self, Pronunciation};
        let layer = speech.policy.retake_layer();
        // Both orders get the same original words. Do not include either
        // take's assessment, preferred pronunciation or substituted spelling.
        let focus = initial
            .finding
            .correction
            .as_deref()
            .filter(|_| layer == Some(Pronunciation::QwenRetake))
            .and_then(|rule| script::repeated_target_phrase(span.p.passage, rule));
        let comparison = Passage { focus, ..span.p };
        let mut correction = layer
            .zip(initial.finding.correction.clone())
            .map(|(l, rule)| (l.preferred(&rule), rule))
            .filter(|(l, _)| *l != Pronunciation::QwenParticle);
        let mut repeated_defect = false;
        let retry_without_hints = initial.phrasing_fault()
            && layer == Some(Pronunciation::Cosy)
            && speech.policy.cosy_readings.as_deref().unwrap_or("") != speech.manual;
        let mut previous = None;
        let mut require_split = false;
        let attempts = if quick { 1 } else { 2 };
        for attempt in 1..=attempts {
            if settings.as_ref().is_some_and(|w| !w.retake) {
                break;
            }
            let remaining = ledger::remaining_sends(task, attempt).await?;
            if remaining == 0 || (require_split && remaining < 2) {
                break;
            }
            let trial = match &correction {
                Some((layer, rule)) => Some(Trial::Correct(*layer, rule)),
                None if retry_without_hints => Some(Trial::WithoutSuggestions),
                None => None,
            };
            let (alt, detail) = match speech
                .alternative(task, &span, attempt, trial, remaining, require_split)
                .await
            {
                Ok(Some(take)) => take,
                Ok(None) => {
                    require_split = true;
                    continue;
                }
                Err(e)
                    if (local_retry || text_choice)
                        && matches!(
                            e.downcast_ref::<Stop>(),
                            Some(Stop::Synthesis | Stop::Uncertain | Stop::Media)
                        ) =>
                {
                    break
                }
                Err(e) => return Err(e),
            };
            if alt.hash == base.hash || previous.as_ref() == Some(&alt.hash) {
                continue;
            }
            previous = Some(alt.hash.clone());
            let checked = task
                .assess(
                    &alt,
                    &span.p,
                    speech,
                    attempt,
                    retry_settings.as_ref(),
                    quick && paired,
                )
                .await?;
            if let Some(w) = &retry_settings {
                task.retain(&alt, attempt, &detail, Some((&checked, w)))
                    .await?
            }
            if let (Some(l), Some(hint)) = (layer, &checked.finding.correction) {
                let first = initial.finding.correction.as_deref();
                let same = l == Pronunciation::QwenRetake
                    && first.is_some_and(|rule| script::same_target(span.p.passage, rule, hint));
                let next = if same
                    && detail.reading_method
                        == Some(Method::Correction(Pronunciation::QwenHomophone))
                {
                    Pronunciation::QwenRetake
                } else {
                    l.preferred(hint)
                };
                correction = (same || next != Pronunciation::QwenParticle).then(|| {
                    let pair = if attempt == 1
                        && next == Pronunciation::QwenHomophone
                        && detail.reading_method == Some(Method::Correction(next))
                    {
                        first.and_then(|rule| script::paired_homophones(span.p.passage, rule, hint))
                    } else {
                        None
                    };
                    (next, pair.unwrap_or_else(|| hint.clone()))
                });
                // Both distinct recordings were flagged with high confidence
                // at the same source offset and tone. A relative preference
                // between them cannot establish that either is correct.
                if same {
                    repeated_defect = true;
                    continue;
                }
            }
            if local {
                // A passing retake ends synthesis. The text judge still
                // compares its evidence to the original before adoption.
                if text_choice && checked.clear() {
                    break;
                }
                if checked.clear() {
                    return task
                        .accept(&alt, attempt, detail, Some(issue), checked.tone_note)
                        .await;
                }
                let score = pending::score(&checked);
                if checked.eligible()
                    && fallback
                        .as_ref()
                        .is_none_or(|(best, _, _, _, _)| score > *best)
                {
                    fallback = Some((score, attempt, alt, detail, checked));
                }
                continue;
            }
            if !checked.eligible() && !initial.eligible() {
                continue;
            }
            let verdict = task.duel(&comparison, &base, &alt, attempt).await?;
            match decision::choose(&initial, &checked, verdict.0, verdict.1) {
                Decision::Keep if repeated_defect => continue,
                Decision::Keep => {
                    return task
                        .accept(&base, 0, Retake::default(), Some(issue), false)
                        .await;
                }
                Decision::Replace => {
                    return task.accept(&alt, attempt, detail, Some(issue), false).await
                }
                Decision::Undecided => (),
            }
        }
        if let Some(w) = settings {
            if w.listen == Listen::Fallback {
                let verdict = task
                    .audible(
                        &base,
                        &span.p,
                        speech,
                        0,
                        decision::Transcript::Verdict(initial.heard),
                        initial.signal,
                    )
                    .await?;
                if let Some((_, attempt, alt, detail, checked)) = fallback.filter(|_| !local_retry)
                {
                    let alt_verdict = task
                        .audible(
                            &alt,
                            &span.p,
                            speech,
                            attempt,
                            decision::Transcript::Verdict(checked.heard),
                            checked.signal,
                        )
                        .await?;
                    if verdict.eligible() || alt_verdict.eligible() {
                        let (ab, ba) = task.duel(&comparison, &base, &alt, attempt).await?;
                        match decision::choose(&verdict, &alt_verdict, ab, ba) {
                            Decision::Keep if !repeated_defect => {
                                return task
                                    .accept(&base, 0, Retake::default(), Some(issue), false)
                                    .await
                            }
                            Decision::Replace => {
                                return task.accept(&alt, attempt, detail, Some(issue), false).await
                            }
                            _ => (),
                        }
                    }
                } else if verdict.clear() && !repeated_defect {
                    return task
                        .accept(&base, 0, Retake::default(), Some(issue), false)
                        .await;
                }
            }
            return task.defer(issue).await;
        }
        task.review(&base, issue).await
    }
}

impl Task<'_> {
    async fn audit_settings(self, quick: bool) -> Result<Option<Settings>> {
        let mut settings = self.settings().await?;
        if quick {
            let w = settings.as_mut().ok_or(Stop::Revoked)?;
            w.analyze = None;
            w.listen = Listen::Off;
        }
        Ok(settings)
    }

    async fn settings(self) -> Result<Option<Settings>> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT json_set(w.settings,'$.tone_policy',a.tone_policy,
                 '$.listen',CASE WHEN a.listen_allowed THEN w.settings->>'listen' ELSE 'off' END)
            FROM speech_workflow w,tts_auto_jobs a WHERE a.job_id=? AND a.profile_id=?",
        )
        .bind(self.id)
        .bind(workflow::SITE)
        .fetch_optional(&self.worker.pool)
        .await?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    async fn assess(
        self,
        clip: &Clip,
        p: &Passage<'_>,
        speech: &Speech<'_>,
        attempt: i64,
        settings: Option<&Settings>,
        paired: bool,
    ) -> Result<Assessment> {
        if clip.signal == Signal::Invalid {
            return Ok(Assessment {
                tone_note: false,
                signal: clip.signal,
                heard: decision::Match::Unintelligible,
                finding: listening::Finding {
                    fault: listening::Fault::Noise,
                    confidence: listening::Confidence::High,
                    correction: None,
                    confirmed: false,
                },
            });
        }
        if let Some(w) = settings {
            return self.local(clip, p, speech, attempt, w, paired).await;
        }
        let heard = self
            .call(attempt, "asr", &clip.hash)
            .run(|conn| async move {
                let raw = listening::transcribe(&conn, &clip.bytes).await?;
                Ok(decision::Transcript::assess(
                    speech.policy,
                    p.passage,
                    &raw,
                    attempt,
                    clip.signal,
                ))
            })
            .await?;
        let finding = self
            .call(attempt, "listen", &clip.hash)
            .run(|conn| async move {
                listening::listen(
                    &conn,
                    p,
                    &clip.bytes,
                    speech.manual,
                    speech.policy.retake_layer(),
                    heard.question(p.passage),
                )
                .await
            })
            .await?;
        Ok(Assessment {
            tone_note: false,
            signal: clip.signal,
            heard: heard.resolve(&finding),
            finding,
        })
    }

    async fn duel(
        self,
        p: &Passage<'_>,
        base: &Clip,
        alt: &Clip,
        attempt: i64,
    ) -> Result<(Vote, Vote)> {
        let hash = digest(format!("{}/{}", base.hash, alt.hash));
        // Vary first position without exposing seeds, prior assessments, ASR
        // results or generation order. Two independent, stateless requests.
        let reversed = Sha256::digest(format!("{}{attempt}{}", self.id, self.ordinal))[0] & 1 == 1;
        let (a, b) = if reversed { (alt, base) } else { (base, alt) };
        let ab = self
            .call(attempt, "ab", &hash)
            .run(|c| async move { listening::compare(&c, p, &a.bytes, &b.bytes).await })
            .await?;
        let ba = self
            .call(attempt, "ba", &hash)
            .run(|c| async move { listening::compare(&c, p, &b.bytes, &a.bytes).await })
            .await?;
        Ok(if reversed { (ba, ab) } else { (ab, ba) })
    }

    async fn accept(
        self,
        clip: &Clip,
        attempt: i64,
        detail: Retake,
        issue: Option<&str>,
        tone_note: bool,
    ) -> Result<()> {
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        let path = if let Some(stage) = &clip.combined {
            let path = format!("audio/tmp-jobs/{}/{}.mp3", self.id, uuid::Uuid::new_v4());
            self.worker.files.publish(stage, &path)?;
            path
        } else {
            clip.path.clone().ok_or(Stop::Changed)?
        };
        let Retake {
            seed,
            split,
            reading_method,
        } = detail;
        let changed=sqlx::query("UPDATE tts_job_chunks SET file_path=?,duration_ms=?,repair_seed=coalesce(?,repair_seed)
            WHERE job_id=? AND ordinal=? AND status='done'")
            .bind(path).bind(clip.ms).bind(seed).bind(self.id).bind(self.ordinal).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(Stop::Lost.into());
        }
        let mut report = json!({"seed":seed,"split":split,"reading_method":reading_method,"issue":issue,"manual":false});
        if tone_note {
            report["tone_note"] = json!(true);
        }
        if issue.is_some() {
            let (local, quick): (bool, bool) = sqlx::query_as(
                "SELECT finish_mode IS 'local',quick FROM tts_auto_jobs WHERE job_id=?",
            )
            .bind(self.id)
            .fetch_one(&mut *tx)
            .await?;
            if attempt > 0 && (local || quick) {
                report["finish"] = json!("local_match");
            } else if quick {
                report["finish"] = json!("only");
            }
        }
        sqlx::query("INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint,result) VALUES(?,?,?,'decision',?,?)")
           .bind(self.id).bind(self.ordinal).bind(attempt).bind(&clip.hash).bind(report.to_string())
           .execute(&mut *tx).await?;
        finish_part(&mut tx, self.id, self.ordinal, attempt > 0, issue).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn review(self, clip: &Clip, issue: &str) -> Result<()> {
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        sqlx::query("UPDATE tts_auto_jobs SET phase='review',issue=?,current_part=?,review_digest=? WHERE job_id=?")
            .bind(issue).bind(self.ordinal+1).bind(&clip.hash).bind(self.id).execute(&mut *tx).await?;
        sqlx::query("UPDATE tts_auto_calls SET file_path=NULL WHERE job_id=? AND ordinal=?")
            .bind(self.id)
            .bind(self.ordinal)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE tts_jobs SET status='paused',lease_owner=NULL,lease_expires_at_ms=NULL,
            error_code='AUTO_REVIEW',error_message='未找到两次盲选都认可的版本，已保留原段，未发布',updated_at_ms=? WHERE id=?")
            .bind(crate::auth::now_ms()).bind(self.id).execute(&mut *tx).await?;
        tx.commit().await?;
        Err(Stop::Lost.into())
    }
}

pub(in crate::tts) async fn finish_part(
    c: &mut SqliteConnection,
    id: &str,
    ordinal: i64,
    replaced: bool,
    issue: Option<&str>,
) -> Result<()> {
    let n=sqlx::query("UPDATE tts_auto_jobs SET checked=checked+1,replaced=replaced+?,phase='generating',
          issue=coalesce(?,issue),review_digest=NULL,current_part=NULL WHERE job_id=? AND checked=?")
        .bind(i64::from(replaced)).bind(issue).bind(id).bind(ordinal).execute(&mut *c).await?;
    if n.rows_affected() != 1 {
        return Err(Stop::Lost.into());
    }
    sqlx::query("UPDATE tts_auto_calls SET file_path=NULL WHERE job_id=? AND ordinal=? AND file_path IS NOT NULL")
        .bind(id).bind(ordinal).execute(c).await?;
    Ok(())
}

pub(super) async fn publishable(c: &mut SqliteConnection, id: &str) -> Result<bool> {
    let state: Option<bool> = sqlx::query_scalar(
        "SELECT checked=j.chunks_total AND checked>0 AND review_digest IS NULL
            AND checked=(SELECT count(*) FROM tts_auto_calls WHERE job_id=? AND kind='decision')
            FROM tts_auto_jobs a JOIN tts_jobs j ON a.job_id=j.id WHERE j.id=?",
    )
    .bind(id)
    .bind(id)
    .fetch_optional(&mut *c)
    .await?;
    let Some(ready) = state else { return Ok(true) };
    if !ready || !automatic::authorized(c, id).await? {
        fail(c, id, if ready { Stop::Revoked } else { Stop::Changed }).await?;
        return Ok(false);
    }
    sqlx::query("UPDATE tts_auto_jobs SET phase='complete' WHERE job_id=?")
        .bind(id)
        .execute(c)
        .await?;
    Ok(true)
}

pub(super) fn is_changed(e: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    matches!(e.downcast_ref::<Stop>(), Some(Stop::Changed))
}
pub(super) fn is_lost(e: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    matches!(e.downcast_ref::<Stop>(), Some(Stop::Lost))
}
pub(super) fn changed() -> Box<dyn std::error::Error + Send + Sync> {
    Stop::Changed.into()
}
pub(super) fn verified(file: &mut std::fs::File, expected: Option<&str>) -> Result<bool> {
    use std::io::{Read, Seek};
    let Some(expected) = expected else {
        return Ok(false);
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > listening::MAX_BYTES as u64 {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    let size = std::io::copy(&mut file.take(listening::MAX_BYTES as u64 + 1), &mut hasher)?;
    file.rewind()?;
    Ok(size == meta.len() && format!("{:x}", hasher.finalize()) == expected)
}
