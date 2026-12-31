//! 仅负责调度。允许并行处理仍须执行常规的派发、调用记录和发布检查。
use super::*;
use std::time::Instant;

#[derive(Clone)]
pub(super) struct Pipeline {
    double: bool,
    local_source: String,
    timings: bool,
    #[cfg(test)]
    pub measured: Option<Arc<tokio::sync::Notify>>,
}

impl Pipeline {
    pub fn from_env() -> Self {
        Self {
            double: matches!(
                std::env::var("TALESHELF_TTS_WINDOW").as_deref(),
                Err(std::env::VarError::NotPresent) | Ok("2")
            ),
            local_source: std::env::var("TALESHELF_TTS_LOCAL_SOURCE").unwrap_or_default(),
            timings: std::env::var("TALESHELF_TTS_TIMINGS").as_deref() == Ok("1"),
            #[cfg(test)]
            measured: None,
        }
    }

    // Pin both the provider and its destination. An administrator changing
    // the URL must opt in again. The STT route must explicitly say local.
    pub async fn eligible<'c>(
        &self,
        c: impl sqlx::Executor<'c, Database = sqlx::Sqlite>,
        id: &str,
        quick: bool,
    ) -> Result<bool> {
        if !self.double || quick || self.local_source.is_empty() {
            return Ok(self.double && quick);
        }
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_auto_jobs a
             JOIN tts_jobs j ON j.id=a.job_id
             JOIN tts_providers p ON p.id=j.provider_id AND p.version=a.provider_version
             JOIN tts_job_chunks c ON c.job_id=j.id AND c.ordinal=a.checked
             CROSS JOIN speech_workflow w CROSS JOIN speech_stt s
             WHERE a.job_id=? AND a.profile_id=? AND NOT a.quick
               AND p.kind='voicestudio' AND p.enabled AND p.max_concurrency=1
               AND (p.id || '=' || p.base_url) = ?
               AND j.kind='section' AND j.check_source IS NULL
               AND a.effective_plan->>'version' IN (?,?)
               AND a.effective_plan->>'model'=j.model_key
               AND c.status='done' AND NOT c.qwen_split AND c.recording_hash IS NOT NULL
               AND c.duration_ms>0 AND a.manual_part IS NULL AND a.review_digest IS NULL
               AND NOT a.listen_allowed AND w.settings->>'listen'='off'
               AND w.settings->>'analyze' IS NULL AND w.settings->>'transcribe'=1
               AND s.purpose='automatic' AND s.service='local' AND s.enabled
               AND s.credential_id IS NULL AND length(trim(s.endpoint_url))>0
               AND s.health_status!='auth_failed')",
        )
        .bind(id)
        .bind(crate::tts::reading_ai::workflow::SITE)
        .bind(&self.local_source)
        .bind(planner::COSY_NARRATION)
        .bind(planner::NARRATION)
        .fetch_one(c)
        .await?)
    }

    pub fn stage<'a>(
        &self,
        id: &'a str,
        ordinal: i64,
        attempt: i64,
        name: &'static str,
    ) -> Option<Timer<'a>> {
        self.timings.then(|| Timer {
            id,
            ordinal,
            attempt,
            name,
            start: Instant::now(),
        })
    }
    pub fn water(&self, id: &str, done: i64, checked: i64, sending: bool) {
        if self.timings {
            let in_flight = done - checked + i64::from(sending);
            if let Some(valid_id) = crate::worker_ops::canonical_uuid(id) {
                crate::worker_ops::log_raw(&format!(
                    "TTS pipeline job={valid_id} done={done} checked={checked} sending={sending} in_flight={in_flight}"
                ));
            } else {
                crate::worker_ops::log_raw(&format!(
                    "TTS pipeline done={done} checked={checked} sending={sending} in_flight={in_flight}"
                ));
            }
        }
    }
}

pub(super) struct Timer<'a> {
    id: &'a str,
    ordinal: i64,
    attempt: i64,
    name: &'static str,
    start: Instant,
}
impl Drop for Timer<'_> {
    fn drop(&mut self) {
        if let Some(valid_id) = crate::worker_ops::canonical_uuid(self.id) {
            crate::worker_ops::log_raw(&format!(
                "TTS pipeline job={} chunk={} attempt={} stage={} elapsed_ms={}",
                valid_id,
                self.ordinal,
                self.attempt,
                self.name,
                self.start.elapsed().as_millis()
            ));
        } else {
            crate::worker_ops::log_raw(&format!(
                "TTS pipeline chunk={} attempt={} stage={} elapsed_ms={}",
                self.ordinal,
                self.attempt,
                self.name,
                self.start.elapsed().as_millis()
            ));
        }
    }
}

#[cfg(test)]
impl Worker {
    pub(in crate::tts) fn test_pipeline(
        &mut self,
        double: bool,
        source: String,
        measured: Option<Arc<tokio::sync::Notify>>,
    ) {
        self.pipeline.double = double;
        self.pipeline.local_source = source;
        self.pipeline.measured = measured;
    }

    pub(crate) fn test_emit_pipeline_water(&self, id: &str) {
        self.pipeline.water(id, 1, 0, true);
    }

    pub(crate) fn test_timer_drop_during_unwind(&self, id: &str) {
        let mut pipeline = self.pipeline.clone();
        pipeline.timings = true;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _timer = pipeline.stage(id, 0, 0, "stage_sync_hash");
            panic!("synthetic unwind with active pipeline timer");
        }));
        assert!(result.is_err());
    }
}
