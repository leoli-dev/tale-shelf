//! 对齐租约持久化，全局串行执行。
//! 发布检查与文件重命名在同一 SQLite 写事务和媒体快照独占锁内完成。
pub(crate) mod artifacts;
mod diagnostics;
mod routes;
#[cfg(test)]
mod tests;
use super::{
    align,
    audio_timings::{AudioTimings, Granularity, Span},
    speech::{self, SpeechTimestamper},
    subtitle,
};
use crate::{
    files::Files,
    worker_ops::{
        begin_immediate_cancellable, is_shutdown_error, log_error, Shutdown, ShutdownInterrupted,
    },
};
pub(super) use routes::routes;
use sqlx::{Row, SqlitePool};
use std::{sync::Arc, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub const SUFFIXES: [&str; 3] = [".timings.json", ".srt", ".vtt"];
/// 根据识别结果判定音频是否完整覆盖正文。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completeness {
    Pass,
    Warn,
    Reject,
}
/// 部分原文在音频中缺失，逐字时间会依赖插值。对同一音频重试无法补齐内容，
/// 此类本地问题不计入语音识别服务的故障统计。
#[derive(Clone, Copy, Debug)]
pub struct AudioIncomplete {
    pub level: Completeness,
    /// 全部已发布单元中未读单元的比例。
    pub unspoken_ratio: f64,
    /// 各分块中最高的未读比例。
    pub worst_chunk_ratio: f64,
    pub unspoken_units: usize,
    pub units: usize,
}
impl AudioIncomplete {
    /// 规范化 JSON 存入 `rendition_alignments.audio_incomplete`，由 `/alignment` 原样返回。
    pub fn to_json(self) -> String {
        let round = |v: f64| (v * 1e6).round() / 1e6;
        serde_json::json!({
            "level": match self.level {Completeness::Reject=>"reject",Completeness::Warn=>"warning",Completeness::Pass=>"pass"},
            "unspoken_ratio": round(self.unspoken_ratio),
            "worst_chunk_ratio": round(self.worst_chunk_ratio),
            "unspoken_units": self.unspoken_units,
            "units": self.units,
        })
        .to_string()
    }
    /// 严格读取持久化的诊断结果。格式异常按无记录处理。接口只返回拒绝或警告，
    /// 不能存储 `"pass"` 级别。
    pub fn parse(raw: &str) -> Option<AudioIncomplete> {
        let v: serde_json::Value = serde_json::from_str(raw).ok()?;
        let level = match v.get("level")?.as_str()? {
            "reject" => Completeness::Reject,
            "warning" => Completeness::Warn,
            _ => return None,
        };
        let ratio = |key: &str| {
            v.get(key)?
                .as_f64()
                .filter(|n| n.is_finite() && (0. ..=1.).contains(n))
        };
        let count = |key: &str| v.get(key)?.as_u64().map(|n| n as usize);
        Some(AudioIncomplete {
            level,
            unspoken_ratio: ratio("unspoken_ratio")?,
            worst_chunk_ratio: ratio("worst_chunk_ratio")?,
            unspoken_units: count("unspoken_units")?,
            units: count("units")?,
        })
    }
}
impl std::fmt::Display for AudioIncomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // a chunk-only rejection can round the rendition
        // share to zero, so the worst-chunk share is always stated. The
        // fixed "audio incomplete" prefix stays the route's category marker.
        let percent = |v: f64| format!("{:.1}%", v * 100.);
        write!(
            f,
            "audio incomplete: {} of text not heard (worst chunk {})",
            percent(self.unspoken_ratio),
            percent(self.worst_chunk_ratio)
        )
    }
}
impl std::error::Error for AudioIncomplete {}
/// 整个版本未读比例达到 5%，或单个分块达到 20%，就拒绝发布逐字时间轴。较小的缺口只产生警告。
pub(crate) fn assess_completeness(aligned: &align::Alignment) -> AudioIncomplete {
    let units = aligned.spans.len();
    let unspoken_ratio = aligned.unspoken_units as f64 / units.max(1) as f64;
    let worst_chunk_ratio = aligned
        .windows
        .iter()
        .map(|w| w.unspoken as f64 / w.units.max(1) as f64)
        .fold(0., f64::max);
    let level = if unspoken_ratio >= 0.05 || worst_chunk_ratio >= 0.20 {
        Completeness::Reject
    } else if unspoken_ratio > 0. || worst_chunk_ratio > 0.05 {
        Completeness::Warn
    } else {
        Completeness::Pass
    };
    AudioIncomplete {
        level,
        unspoken_ratio,
        worst_chunk_ratio,
        unspoken_units: aligned.unspoken_units,
        units,
    }
}

pub fn seed(text: &str, map: &str) -> AudioTimings {
    let mut offsets = vec![0i64];
    for c in text.chars() {
        offsets.push(offsets.last().unwrap() + c.len_utf16() as i64);
    }
    let spans = super::timings::chunks(map, text.chars().count() as i64)
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            Span::new(
                offsets[c.start_char as usize],
                offsets[c.end_char as usize],
                c.start_ms as f64 / 1000.,
                c.end_ms as f64 / 1000.,
            )
        })
        .collect();
    AudioTimings::new(Granularity::Chunk, spans, None)
}
pub(crate) fn recognition_chunks(
    text: &str,
    raw: &str,
) -> std::result::Result<Vec<Span>, &'static str> {
    if serde_json::from_str::<serde_json::Value>(raw).is_ok_and(|v| v.is_null()) {
        return Ok(Vec::new());
    }
    let chunks = super::timings::stored_chunks(raw, text.chars().count() as i64)
        .ok_or("invalid audio boundaries")?;
    let mut offsets = vec![0_i64];
    for c in text.chars() {
        offsets.push(offsets.last().unwrap() + c.len_utf16() as i64);
    }
    Ok(chunks
        .into_iter()
        .map(|c| {
            Span::new(
                offsets[c.start_char as usize],
                offsets[c.end_char as usize],
                c.start_ms as f64 / 1000.,
                c.end_ms as f64 / 1000.,
            )
        })
        .collect())
}
// Only the upload loses synthesis boundaries. Keep the trimmed packet's
// original UTF-16 range for local matching (including supplementary scalars).
struct Recognition {
    anchors: Vec<Span>,
    whole: bool,
}
impl Recognition {
    fn new(text: &str, raw: &str, whole: bool) -> Result<Self> {
        let mut anchors = recognition_chunks(text, raw)?;
        if whole {
            let rows: Vec<serde_json::Value> = serde_json::from_str(raw)?;
            if rows.len() != anchors.len() || anchors.is_empty() {
                return Err("missing packet mapping".into());
            }
            for (row, span) in rows.iter().zip(&mut anchors) {
                let lo = row["spoken_start_utf16"]
                    .as_i64()
                    .ok_or("missing packet start")?;
                let hi = row["spoken_end_utf16"]
                    .as_i64()
                    .ok_or("missing packet end")?;
                if lo < span.lower() || hi > span.upper() || lo >= hi {
                    return Err("invalid packet mapping".into());
                }
                *span = Span::new(lo, hi, span.start, span.end);
            }
        }
        Ok(Self { anchors, whole })
    }
    fn uploads(&self) -> &[Span] {
        if self.whole {
            &[]
        } else {
            &self.anchors
        }
    }
}

#[test]
fn planner_uploads_use_whole_section_with_trimmed_local_anchors() {
    let text = " 🪸甲。 乙。";
    let raw = r#"[{"start_char":0,"end_char":5,"start_ms":0,"end_ms":3000,"spoken_start_utf16":1,"spoken_end_utf16":5},{"start_char":5,"end_char":7,"start_ms":3000,"end_ms":5000,"spoken_start_utf16":6,"spoken_end_utf16":8}]"#;
    let plan = Recognition::new(text, raw, true).unwrap();
    assert_eq!(plan.anchors[0].range, [1, 5]);
    assert_eq!(plan.anchors[1].range, [6, 8]);
    assert_eq!(
        crate::stt::openai::windows(plan.uploads(), 5., 10.)
            .unwrap()
            .len(),
        1
    );
    let legacy = Recognition::new(text, raw, false).unwrap();
    assert_eq!(
        crate::stt::openai::windows(legacy.uploads(), 5., 10.)
            .unwrap()
            .len(),
        2
    );
}
pub fn read_file(files: &Files, path: &str, limit: u64) -> std::io::Result<Vec<u8>> {
    read_file_handle(files, path, limit).map(|(bytes, _)| bytes)
}
fn read_file_handle(
    files: &Files,
    path: &str,
    limit: u64,
) -> std::io::Result<(Vec<u8>, std::fs::File)> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(files.resolve(path)?)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > limit {
        return Err(std::io::Error::other("artifact unavailable"));
    }
    let mut bytes = Vec::new();
    (&file).take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::other("artifact too large"));
    }
    Ok((bytes, file))
}
pub fn write_artifacts(
    files: &Files,
    path: &str,
    text: &str,
    timings: &AudioTimings,
) -> Result<()> {
    artifacts::write(files, path, text, timings)
}
pub fn current(files: &Files, path: &str) -> Option<AudioTimings> {
    if artifacts::pending(files, path) {
        return None;
    }
    serde_json::from_slice(
        &read_file(files, &format!("{path}.timings.json"), 64 * 1024 * 1024).ok()?,
    )
    .ok()
}
pub async fn enqueue(
    c: &mut sqlx::SqliteConnection,
    id: &str,
    force: bool,
) -> std::result::Result<(), sqlx::Error> {
    diagnostics::preserve(c, id, "unchecked").await?;
    if force {
        sqlx::query("UPDATE rendition_alignments SET status='queued',attempts=0,next_attempt_at_ms=0,suspend_count=0,force=1,generation=generation+1,lease_owner=NULL,lease_expires_at_ms=NULL,last_error=NULL,updated_at_ms=? WHERE rendition_id=? AND status NOT IN ('queued','running')").bind(crate::auth::now_ms()).bind(id).execute(c).await?;
    } else {
        sqlx::query("UPDATE rendition_alignments SET status='queued',attempts=0,next_attempt_at_ms=0,suspend_count=0,generation=generation+1,lease_owner=NULL,lease_expires_at_ms=NULL,last_error=NULL,updated_at_ms=? WHERE rendition_id=? AND status='failed' AND granularity!='word'").bind(crate::auth::now_ms()).bind(id).execute(c).await?;
    }
    Ok(())
}
#[derive(Clone, Debug)]
pub struct Claim {
    pub id: String,
    pub owner: String,
    pub generation: i64,
}
#[derive(Clone)]
pub struct Worker {
    pub pool: SqlitePool,
    pub files: Arc<Files>,
    #[cfg(test)]
    pub fail_marker_sync: bool,
}
pub async fn begin_snapshot(
    state: &crate::library::LibraryState,
    headers: &axum::http::HeaderMap,
) -> std::result::Result<
    (
        std::fs::File,
        sqlx::Transaction<'static, sqlx::Sqlite>,
        String,
    ),
    crate::http::ApiError,
> {
    let media = state
        .files
        .snapshot_guard()
        .await
        .map_err(crate::library::internal)?;
    let (tx, user) = crate::library::begin(state, headers, false).await?;
    Ok((media, tx, user))
}
// Call with the caller's SQLite snapshot, including backups. Only acknowledged
// completed generations may classify a remaining transaction as cleanup debris,
// independently of a later queued or failed force request.
pub async fn load_in(
    c: &mut sqlx::SqliteConnection,
    files: &Files,
    id: &str,
    path: &str,
    text: &str,
) -> Result<(AudioTimings, [Vec<u8>; 3])> {
    if !artifacts::pending(files, path) {
        return artifacts::load(files, path, text);
    }
    let generation: Option<i64> = sqlx::query_scalar("SELECT completed_generation FROM rendition_alignments WHERE rendition_id=? AND completed_generation IS NOT NULL AND artifacts_ready=1")
        .bind(id).fetch_optional(c).await?;
    load_generation(files, id, path, text, generation)
}

// Bulk readers already have the acknowledged generation in their snapshot.
fn load_generation(
    files: &Files,
    id: &str,
    path: &str,
    text: &str,
    generation: Option<i64>,
) -> Result<(AudioTimings, [Vec<u8>; 3])> {
    if let Some(generation) = generation {
        artifacts::load_completed(
            files,
            path,
            text,
            &Claim {
                id: id.into(),
                generation,
                owner: String::new(),
            },
        )
    } else {
        artifacts::load(files, path, text)
    }
}
impl Worker {
    async fn cleanup_publication(&self, claim: &Claim, path: &str) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let completed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rendition_alignments WHERE rendition_id=? AND generation=? AND status='done')")
            .bind(&claim.id).bind(claim.generation).fetch_one(&mut *tx).await?;
        if completed {
            let text: String = sqlx::query_scalar("SELECT r.text FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id WHERE a.id=? AND a.file_path=?")
                .bind(&claim.id).bind(path).fetch_one(&mut *tx).await?;
            artifacts::cleanup_completed(&self.files, path, &text, claim)?;
        }
        tx.commit().await?;
        Ok(())
    }
    #[cfg(test)]
    pub async fn claim(&self) -> Result<Option<Claim>> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let claim = self.claim_in(&mut tx).await?;
        tx.commit().await?;
        Ok(claim)
    }
    pub(crate) async fn claim_configured(&self) -> Result<Option<(Claim, crate::stt::Config)>> {
        self.claim_configured_until(&Shutdown::never()).await
    }
    pub(crate) async fn claim_configured_until(
        &self,
        shutdown: &Shutdown,
    ) -> Result<Option<(Claim, crate::stt::Config)>> {
        #[cfg(test)]
        {
            self.claim_configured_with_gates(shutdown, None, None).await
        }
        #[cfg(not(test))]
        {
            self.claim_configured_impl(shutdown).await
        }
    }
    #[cfg(test)]
    pub(crate) async fn claim_configured_with_gates(
        &self,
        shutdown: &Shutdown,
        before_write: Option<&Arc<crate::tts::worker::TestGate>>,
        before_commit: Option<&Arc<crate::tts::worker::TestGate>>,
    ) -> Result<Option<(Claim, crate::stt::Config)>> {
        self.claim_configured_impl(shutdown, before_write, before_commit)
            .await
    }
    async fn claim_configured_impl(
        &self,
        shutdown: &Shutdown,
        #[cfg(test)] before_write: Option<&Arc<crate::tts::worker::TestGate>>,
        #[cfg(test)] before_commit: Option<&Arc<crate::tts::worker::TestGate>>,
    ) -> Result<Option<(Claim, crate::stt::Config)>> {
        let Some(mut tx) = begin_immediate_cancellable(&self.pool, shutdown).await? else {
            return Ok(None);
        };
        let config = crate::stt::Config::routed(&mut tx, "alignment").await?;
        if !config.view.enabled
            || config.view.endpoint_url.is_empty()
            || config.view.health_status == "auth_failed"
            || shutdown.is_triggered()
        {
            tx.rollback().await?;
            return Ok(None);
        }
        let claim = self
            .claim_in_until(
                &mut tx,
                shutdown,
                #[cfg(test)]
                before_write,
                #[cfg(test)]
                before_commit,
            )
            .await?;
        if shutdown.is_triggered() {
            tx.rollback().await?;
            return Ok(None);
        }
        tx.commit().await?;
        Ok(claim.map(|claim| (claim, config)))
    }
    /// 本地租约过期处理和发布修复不依赖远端是否可用。后台任务中断不占用识别失败次数。
    #[cfg(test)]
    pub(crate) async fn recover_maintenance(&self) -> Result<()> {
        self.recover_batch(0).await.map(|_| ())
    }
    pub(crate) async fn recover_batch(&self, after: i64) -> Result<i64> {
        self.recover_batch_until(after, &Shutdown::never()).await
    }
    pub(crate) async fn recover_batch_until(&self, after: i64, shutdown: &Shutdown) -> Result<i64> {
        #[cfg(test)]
        {
            self.recover_batch_with_hook(after, shutdown, None).await
        }
        #[cfg(not(test))]
        {
            self.recover_batch_impl(after, shutdown).await
        }
    }
    #[cfg(test)]
    pub(crate) async fn recover_batch_with_hook(
        &self,
        after: i64,
        shutdown: &Shutdown,
        before_guard: Option<&Arc<tokio::sync::Notify>>,
    ) -> Result<i64> {
        self.recover_batch_impl(after, shutdown, before_guard).await
    }
    async fn recover_batch_impl(
        &self,
        after: i64,
        shutdown: &Shutdown,
        #[cfg(test)] before_guard: Option<&Arc<tokio::sync::Notify>>,
    ) -> Result<i64> {
        if shutdown.is_triggered() {
            return Ok(after);
        }
        let now = crate::auth::now_ms();
        // Keyset batches are selected without the shared media/writer guards.
        let rows=sqlx::query("SELECT a.rowid AS cursor,a.id,a.file_path,j.generation,j.completed_generation FROM audio_renditions a JOIN rendition_alignments j ON j.rendition_id=a.id WHERE a.rowid>? AND (j.status='queued' OR (j.status='running' AND j.lease_expires_at_ms<=?)) ORDER BY a.rowid LIMIT 32").bind(after).bind(now).fetch_all(&self.pool).await?;
        let next = if rows.len() == 32 {
            rows.last().unwrap().get("cursor")
        } else {
            0
        };
        #[cfg(test)]
        if let Some(notify) = before_guard {
            notify.notify_one();
        }
        let Some(_guard) = self.guard_until(shutdown).await? else {
            return Ok(after);
        };
        let Some(mut tx) = begin_immediate_cancellable(&self.pool, shutdown).await? else {
            return Ok(after);
        };
        let mut completed = Vec::new();
        for row in rows {
            let eligible:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rendition_alignments WHERE rendition_id=? AND generation=? AND (status='queued' OR (status='running' AND lease_expires_at_ms<=?)))").bind(row.get::<&str,_>("id")).bind(row.get::<i64,_>("generation")).bind(now).fetch_one(&mut *tx).await?;
            if !eligible {
                continue;
            }
            let path: &str = row.get("file_path");
            if !artifacts::pending(&self.files, path) {
                continue;
            }
            let (text,raw):(String,String)=sqlx::query_as("SELECT r.text,a.chunk_map_json FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id WHERE a.id=?").bind(row.get::<&str,_>("id")).fetch_one(&mut *tx).await?;
            let claim = Claim {
                id: row.get("id"),
                generation: row.get("generation"),
                owner: String::new(),
            };
            let previous: Option<i64> = row.get("completed_generation");
            if artifacts::published(&self.files, path, &text, &claim).unwrap_or(false) {
                if artifacts::sync_published(&self.files, path).is_err() {
                    continue;
                }
                sqlx::query("UPDATE rendition_alignments SET status='done',granularity='word',artifacts_ready=1,completed_generation=generation,last_error=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=? WHERE rendition_id=?").bind(now).bind(&claim.id).execute(&mut *tx).await?;
                completed.push((claim, path.to_owned()));
            } else if artifacts::recover_after(
                &self.files,
                path,
                previous.map(|g| (claim.id.as_str(), g)),
            )
            .is_ok()
            {
                let timings = artifacts::load(&self.files, path, &text)
                    .map(|(t, _)| t)
                    .unwrap_or_else(|_| seed(&text, &raw));
                if write_artifacts(&self.files, path, &text, &timings).is_ok() {
                    sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1,granularity=? WHERE rendition_id=?").bind(if timings.granularity==Granularity::Word{"word"}else{"chunk"}).bind(&claim.id).execute(&mut *tx).await?;
                }
            }
        }
        sqlx::query("UPDATE rendition_alignments SET status='queued',attempts=max(0,attempts-1),lease_owner=NULL,lease_expires_at_ms=NULL,last_error=NULL,next_attempt_at_ms=0 WHERE status='running' AND lease_expires_at_ms<=?").bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        for (claim, path) in completed {
            self.cleanup_publication(&claim, &path).await?;
        }
        Ok(next)
    }
    #[cfg(test)]
    async fn claim_in(&self, c: &mut sqlx::SqliteConnection) -> Result<Option<Claim>> {
        self.claim_in_until(c, &Shutdown::never(), None, None).await
    }
    async fn claim_in_until(
        &self,
        c: &mut sqlx::SqliteConnection,
        shutdown: &Shutdown,
        #[cfg(test)] before_write: Option<&Arc<crate::tts::worker::TestGate>>,
        #[cfg(test)] before_commit: Option<&Arc<crate::tts::worker::TestGate>>,
    ) -> Result<Option<Claim>> {
        let now = crate::auth::now_ms();
        sqlx::query("UPDATE rendition_alignments SET status='queued',attempts=max(0,attempts-1),lease_owner=NULL,lease_expires_at_ms=NULL,last_error=NULL WHERE status='running' AND lease_expires_at_ms<=?").bind(now).execute(&mut *c).await?;
        if shutdown.is_triggered() {
            return Ok(None);
        }
        let busy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM rendition_alignments WHERE status='running')",
        )
        .fetch_one(&mut *c)
        .await?;
        if busy || shutdown.is_triggered() {
            return Ok(None);
        }
        let next: Option<(String,i64)> = sqlx::query_as("SELECT rendition_id,generation FROM rendition_alignments WHERE status='queued' AND next_attempt_at_ms<=? ORDER BY updated_at_ms,rendition_id LIMIT 1").bind(now).fetch_optional(&mut *c).await?;
        #[cfg(test)]
        if let Some(gate) = before_write {
            gate.pause_async().await;
        }
        if shutdown.is_triggered() {
            return Ok(None);
        }
        let claim = if let Some((id, generation)) = next {
            let owner = uuid::Uuid::new_v4().to_string();
            sqlx::query("UPDATE rendition_alignments SET status='running',last_error=NULL,attempts=attempts+1,stt_version=(SELECT version FROM stt_settings WHERE singleton=1),lease_owner=?,lease_expires_at_ms=?,updated_at_ms=? WHERE rendition_id=?").bind(&owner).bind(now+60_000).bind(now).bind(&id).execute(&mut *c).await?;
            Some(Claim {
                id,
                owner,
                generation,
            })
        } else {
            None
        };
        #[cfg(test)]
        if claim.is_some() {
            if let Some(gate) = before_commit {
                gate.pause_async().await;
            }
        }
        Ok(claim)
    }
    async fn owns(&self, c: &mut sqlx::SqliteConnection, claim: &Claim) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rendition_alignments WHERE rendition_id=? AND status='running' AND generation=? AND lease_owner=? AND lease_expires_at_ms>?)").bind(&claim.id).bind(claim.generation).bind(&claim.owner).bind(crate::auth::now_ms()).fetch_one(c).await?)
    }
    async fn guard(&self) -> Result<std::fs::File> {
        self.guard_until(&Shutdown::never())
            .await?
            .ok_or_else(|| ShutdownInterrupted.into())
    }
    async fn guard_until(&self, shutdown: &Shutdown) -> Result<Option<std::fs::File>> {
        loop {
            if shutdown.is_triggered() {
                return Ok(None);
            }
            if let Some(guard) = self.files.deletion_guard()? {
                return Ok(Some(guard));
            }
            if shutdown.sleep(Duration::from_millis(100)).await {
                return Ok(None);
            }
        }
    }
    pub async fn execute(&self, claim: &Claim, engine: &dyn SpeechTimestamper) -> Result<()> {
        self.execute_until(claim, engine, &Shutdown::never()).await
    }
    pub(crate) async fn execute_until(
        &self,
        claim: &Claim,
        engine: &dyn SpeechTimestamper,
        shutdown: &Shutdown,
    ) -> Result<()> {
        let observed_at = crate::auth::now_ms();
        let timer = std::time::Instant::now();
        struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _cancel_guard = CancelOnDrop(cancel.clone());
        let heartbeat = async {
            loop {
                if shutdown.sleep(Duration::from_secs(15)).await {
                    // Stop extending the 60s lease once shutdown starts while
                    // allowing in-flight work to finish within the grace window.
                    std::future::pending::<()>().await;
                }
                let now = crate::auth::now_ms();
                let n=sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=? WHERE rendition_id=? AND status='running' AND generation=? AND lease_owner=? AND lease_expires_at_ms>?").bind(now+60_000).bind(&claim.id).bind(claim.generation).bind(&claim.owner).bind(now).execute(&self.pool).await?;
                if n.rows_affected() == 0 {
                    return Ok::<(), sqlx::Error>(());
                }
            }
        };
        let work = async {
            let result = self
                .execute_inner(claim, engine, cancel, observed_at, timer)
                .await;
            if let Err(error) = result {
                let message = error.to_string();
                let category = match message.as_str() {
                    "stt offline" => "offline",
                    "stt auth failed" => "auth_failed",
                    "stt unavailable" | "stt timeout" => "error",
                    // the STT answered, but the answer's content
                    // shape is not usable for this audio. These findings are
                    // deterministic: never charge STT health (observe below
                    // skips "content") and never blindly retry them.
                    "invalid stt response"
                    | "unmatched stt response"
                    | "stt response limit"
                    | "speech recognition returned no tokens" => "content",
                    _ => "local",
                };
                let media = if category == "local"
                    && !matches!(message.as_str(), "stt disabled" | "stt revoked")
                {
                    let _guard = self.files.snapshot_guard().await?;
                    let source: Option<(String, i64)> = sqlx::query_as(
                        "SELECT file_path,byte_size FROM audio_renditions WHERE id=?",
                    )
                    .bind(&claim.id)
                    .fetch_optional(&self.pool)
                    .await?;
                    if let Some((path, bytes)) = source {
                        diagnostics::probe(&self.files, &path, bytes).await
                    } else {
                        return Ok(());
                    }
                } else {
                    "unchecked"
                };
                let now = crate::auth::now_ms();
                let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                if !self.owns(&mut tx, claim).await? {
                    return Ok(());
                }
                let (attempts,suspends,version):(i64,i64,Option<i64>)=sqlx::query_as("SELECT attempts,suspend_count,stt_version FROM rendition_alignments WHERE rendition_id=?").bind(&claim.id).fetch_one(&mut *tx).await?;
                if engine.config_version().is_some() && !matches!(category, "local" | "content") {
                    if let Some(version) = version {
                        let observation = engine.observation().unwrap_or(speech::Observation {
                            started_at_ms: observed_at,
                            latency_ms: timer.elapsed().as_millis() as i64,
                        });
                        crate::stt::observe_alignment(
                            &mut tx,
                            version,
                            observation.started_at_ms,
                            category,
                            observation.latency_ms,
                            false,
                        )
                        .await?;
                    }
                }
                let suspended = matches!(
                    message.as_str(),
                    "stt offline" | "stt auth failed" | "stt disabled" | "stt revoked"
                );
                // only transport/service outages are retried.
                // Content-shape findings fail immediately with a distinct
                // message instead of three deterministic retries.
                let retryable = matches!(message.as_str(), "stt unavailable" | "stt timeout");
                let last_error = match category {
                    "offline" => "stt offline",
                    "auth_failed" => "stt auth failed",
                    "local" if suspended => "stt disabled",
                    "local" => "alignment media unavailable; retry after checking audio",
                    _ if message == "stt timeout" => "stt timeout",
                    "content" => "STT response not usable for this audio",
                    _ => "alignment unavailable; retry after checking external STT",
                };
                let delay = if suspended {
                    (2000_i64.saturating_mul(1_i64 << suspends.min(5))).min(60_000)
                } else {
                    2000
                };
                sqlx::query("UPDATE rendition_alignments SET status=?,attempts=?,suspend_count=?,last_error=?,lease_owner=NULL,lease_expires_at_ms=NULL,next_attempt_at_ms=?,updated_at_ms=? WHERE rendition_id=?")
                    .bind(if suspended||retryable&&attempts<3 {"queued"}else{"failed"}).bind(if suspended {(attempts-1).max(0)}else{attempts}).bind(if suspended {suspends+1}else{0})
                    .bind(last_error).bind(now+delay).bind(now).bind(&claim.id).execute(&mut *tx).await?;
                if !(suspended || retryable && attempts < 3) {
                    diagnostics::preserve(&mut tx, &claim.id, media).await?;
                }
                tx.commit().await?;
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        tokio::select! { result=work=>result, result=heartbeat=>{result?;Ok(())} }
    }
    async fn execute_inner(
        &self,
        claim: &Claim,
        engine: &dyn SpeechTimestamper,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        observed_at: i64,
        timer: std::time::Instant,
    ) -> Result<()> {
        let (path, text, duration, timings, audio, metadata, language, recognition) = {
            let _guard = self.guard().await?;
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            if !self.owns(&mut tx, claim).await? {
                return Ok(());
            }
            if let Some(version) = engine.config_version() {
                let claimed: Option<i64> = sqlx::query_scalar(
                    "SELECT stt_version FROM rendition_alignments WHERE rendition_id=?",
                )
                .bind(&claim.id)
                .fetch_one(&mut *tx)
                .await?;
                if claimed != Some(version) {
                    return Err("stt disabled".into());
                }
            }
            let row=sqlx::query("SELECT a.file_path,a.chunk_map_json,a.planner_json,a.duration_ms,a.options_json,r.text,j.speech_language,j.completed_generation FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id JOIN rendition_alignments j ON j.rendition_id=a.id WHERE a.id=?").bind(&claim.id).fetch_one(&mut *tx).await?;
            let path: String = row.get("file_path");
            let text: String = row.get("text");
            if artifacts::published(&self.files, &path, &text, claim)? {
                artifacts::sync_published(&self.files, &path)?;
                sqlx::query("UPDATE rendition_alignments SET status='done',granularity='word',artifacts_ready=1,completed_generation=generation,last_error=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=? WHERE rendition_id=?").bind(crate::auth::now_ms()).bind(&claim.id).execute(&mut *tx).await?;
                tx.commit().await?;
                self.cleanup_publication(claim, &path).await?;
                return Ok(());
            }
            artifacts::recover_after(
                &self.files,
                &path,
                row.get::<Option<i64>, _>("completed_generation")
                    .map(|generation| (claim.id.as_str(), generation)),
            )?;
            let duration = row.get::<i64, _>("duration_ms") as f64 / 1000.;
            use std::os::unix::fs::OpenOptionsExt;
            let audio = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(self.files.resolve(&path)?)?;
            if !audio.metadata()?.is_file() {
                return Err("audio unavailable".into());
            }
            let intact = artifacts::load(&self.files, &path, &text).ok();
            let timings = intact
                .as_ref()
                .map(|(t, _)| t.clone())
                .or_else(|| {
                    current(&self.files, &path)
                        .filter(|t| artifacts::valid_timings(&text, t).is_ok())
                })
                .unwrap_or_else(|| seed(&text, row.get("chunk_map_json")));
            // Repair missing/partial triples before a potentially failing STT request.
            if intact.is_none() {
                write_artifacts(&self.files, &path, &text, &timings)?;
            }
            sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1,granularity=? WHERE rendition_id=?").bind(if timings.granularity==Granularity::Word {"word"} else {"chunk"}).bind(&claim.id).execute(&mut *tx).await?;
            let force: bool =
                sqlx::query_scalar("SELECT force FROM rendition_alignments WHERE rendition_id=?")
                    .bind(&claim.id)
                    .fetch_one(&mut *tx)
                    .await?;
            if !force
                && timings.granularity == Granularity::Word
                && timings.words.as_ref().is_some_and(|w| !w.is_empty())
            {
                sqlx::query("UPDATE rendition_alignments SET status='done',completed_generation=generation,last_error=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=? WHERE rendition_id=?").bind(crate::auth::now_ms()).bind(&claim.id).execute(&mut *tx).await?;
                tx.commit().await?;
                return Ok(());
            }
            let recognition = Recognition::new(
                &text,
                row.get("chunk_map_json"),
                row.get::<Option<&str>, _>("planner_json").is_some(),
            )?;
            tx.commit().await?;
            let metadata = audio.metadata()?;
            let language =
                speech::asset_language(row.get("options_json"), row.get("speech_language"));
            (
                path,
                text,
                duration,
                timings,
                audio,
                metadata,
                language,
                recognition,
            )
        };
        let locale = speech::locale(&language, &text);
        // Planner cuts are alignment anchors only. Use the same bounded
        // whole-recording windows as quality checks for upload.

        let output = engine
            .transcribe_measured(audio.try_clone()?, locale, recognition.uploads(), duration)
            .await?;
        let tokens = output.tokens;
        if tokens.is_empty() {
            return Err("speech recognition returned no tokens".into());
        }
        let mut chunks = recognition.anchors;
        let duration = output
            .duration
            .unwrap_or_else(|| duration.max(tokens.iter().map(|t| t.end).fold(0., f64::max)));
        if output.duration.is_some() {
            for chunk in &mut chunks {
                chunk.start = chunk.start.min(duration);
                chunk.end = chunk.end.min(duration);
            }
        }
        let reference = text.clone();
        let aligned = tokio::task::spawn_blocking(move || {
            align::align_cancellable_with_evidence(
                &reference,
                &tokens,
                Some(&chunks),
                duration,
                align::Limits::default(),
                || cancel.load(std::sync::atomic::Ordering::Relaxed),
            )
        })
        .await?;
        if aligned.spans.is_empty() || aligned.matched_anchors == 0 {
            return Err("unmatched stt response".into());
        }
        // gate: the audio must have spoken the text. Rejecting keeps
        // the chunk-level triple (seed/intact) and never publishes fabricated
        // word timings; warning still publishes word timings but persists the
        // diagnostic for the UI.
        let completeness = assess_completeness(&aligned);
        if completeness.level == Completeness::Reject {
            // Rejection is a publication-shaped state change: fence it like
            // the word-level publication below. A stale lease or a moved or
            // deleted rendition must not overwrite the disk triple or the row
            // state of a newer generation.
            let _guard = self.guard().await?;
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            if !self.owns(&mut tx, claim).await? {
                return Ok(());
            }
            let current_path: Option<String> =
                sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
                    .bind(&claim.id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if current_path.as_deref() != Some(&path) {
                return Ok(());
            }
            // A previously published word-level triple (forced recompute of
            // an already aligned rendition) must not survive the rejection:
            // downgrade the artifacts and clear the acknowledged word
            // generation in the same transaction. Leaving the acknowledgement
            // behind would make recovery keep validating a chunk disk state
            // against a word publication ("acknowledged prior publication is
            // not word aligned") and block .alignment-txn reclamation.
            if timings.granularity == Granularity::Word {
                let chunked = AudioTimings::new(Granularity::Chunk, timings.chunks, None);
                write_artifacts(&self.files, &path, &text, &chunked)?;
            }
            let now = crate::auth::now_ms();
            let changed=sqlx::query("UPDATE rendition_alignments SET status='failed',artifacts_ready=1,granularity='chunk',completed_generation=NULL,audio_incomplete=?,last_error=?,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=?,suspend_count=0 WHERE rendition_id=? AND generation=? AND status='running' AND lease_owner=? AND lease_expires_at_ms>?")
                .bind(completeness.to_json()).bind(completeness.to_string()).bind(now).bind(&claim.id).bind(claim.generation).bind(&claim.owner).bind(now).execute(&mut *tx).await?;
            if changed.rows_affected() == 1 {
                diagnostics::preserve(&mut tx, &claim.id, "unchecked").await?;
                tx.commit().await?;
            }
            return Ok(());
        }
        let mut words = aligned.spans;
        if output.duration.is_some() {
            for word in &mut words {
                word.start = word.start.clamp(0., duration);
                word.end = word.end.clamp(word.start, duration);
            }
        }
        if let Some(version) = engine.config_version() {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            if !self.owns(&mut tx, claim).await? {
                return Ok(());
            }
            let observation = engine.observation().unwrap_or(speech::Observation {
                started_at_ms: observed_at,
                latency_ms: timer.elapsed().as_millis() as i64,
            });
            crate::stt::observe_alignment(
                &mut tx,
                version,
                observation.started_at_ms,
                "ok",
                observation.latency_ms,
                false,
            )
            .await?;
            tx.commit().await?;
        }
        let _guard = self.guard().await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !self.owns(&mut tx, claim).await? {
            return Ok(());
        }
        let current_path: Option<String> =
            sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
                .bind(&claim.id)
                .fetch_optional(&mut *tx)
                .await?;
        if current_path.as_deref() != Some(&path) {
            return Ok(());
        }
        use std::os::unix::fs::MetadataExt;
        let current_metadata = std::fs::metadata(self.files.resolve(&path)?)?;
        if current_metadata.ino() != metadata.ino()
            || current_metadata.dev() != metadata.dev()
            || current_metadata.len() != metadata.len()
            || current_metadata.modified()? != metadata.modified()?
        {
            return Err("audio changed during alignment".into());
        }
        let refined = AudioTimings::new(Granularity::Word, timings.chunks, Some(words));
        let previous: Option<i64> = sqlx::query_scalar(
            "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&claim.id)
        .fetch_one(&mut *tx)
        .await?;
        #[cfg(test)]
        if self.fail_marker_sync {
            use std::os::unix::fs::PermissionsExt;
            artifacts::write_generation_with_marker_sync(
                &self.files,
                &path,
                &text,
                &refined,
                (claim, previous),
                |directory| {
                    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o500))?;
                    Err(std::io::Error::other(
                        "injected marker directory sync failure",
                    ))
                },
            )?;
        } else {
            artifacts::write_generation_after(
                &self.files,
                &path,
                &text,
                &refined,
                claim,
                previous,
            )?;
        }
        #[cfg(not(test))]
        artifacts::write_generation_after(&self.files, &path, &text, &refined, claim, previous)?;
        sqlx::query("UPDATE rendition_alignments SET status='done',granularity='word',completed_generation=generation,last_error=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=?,audio_incomplete=? WHERE rendition_id=?").bind(crate::auth::now_ms()).bind(if completeness.level==Completeness::Warn {Some(completeness.to_json())}else{None}).bind(&claim.id).execute(&mut *tx).await?;
        tx.commit().await?;
        self.cleanup_publication(claim, &path).await?;
        Ok(())
    }
    pub async fn run(self) {
        self.run_until(Shutdown::never()).await;
    }
    pub(crate) async fn run_until(self, shutdown: Shutdown) {
        let mut cursor = 0;
        let mut maintenance = tokio::time::Instant::now();
        loop {
            if shutdown.is_triggered() {
                break;
            }
            if tokio::time::Instant::now() >= maintenance {
                match self.recover_batch_until(cursor, &shutdown).await {
                    Ok(next) => cursor = next,
                    Err(err) if is_shutdown_error(err.as_ref()) => break,
                    Err(err) => log_error("alignment_recover", None, err.as_ref()),
                }
                if shutdown.is_triggered() {
                    break;
                }
                maintenance = tokio::time::Instant::now() + Duration::from_secs(30);
            }
            match self.claim_configured_until(&shutdown).await {
                Ok(Some((claim, config))) => {
                    if shutdown.is_triggered() {
                        break;
                    }
                    let engine = crate::stt::OpenAiCompatibleTimestamper::leased(
                        config,
                        self.pool.clone(),
                        claim.clone(),
                    );
                    if let Err(err) = self.execute_until(&claim, &engine, &shutdown).await {
                        if !is_shutdown_error(err.as_ref()) {
                            log_error("alignment_execute", Some(&claim.id), err.as_ref());
                        }
                    }
                }
                Ok(None) => {
                    if shutdown.sleep(Duration::from_secs(2)).await {
                        break;
                    }
                }
                Err(err) if is_shutdown_error(err.as_ref()) => break,
                Err(err) => {
                    log_error("alignment_claim", None, err.as_ref());
                    if shutdown.sleep(Duration::from_secs(2)).await {
                        break;
                    }
                }
            }
        }
    }
}
