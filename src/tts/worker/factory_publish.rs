//! 持久化发布已校验的语音工厂成品。网络传输、解码、复制和报告处理均在写事务之外完成。
//! 最后在媒体锁保护下开启短事务，复核租约、当前尝试、授权、控制状态和冻结标识，
//! 让已验证的私有媒体副本与时间轴、质检及警告摘要一同可见。
use super::factory_jobs::{backoff, fail, release, same_credentials};
use super::*;
use crate::{
    audio::merge::{measure_mp3_file, Cancellation, OperationBudget},
    auth::now_ms,
    files::{Files, PrivateFile},
    tts::factory::{
        self,
        task::{Expected, State},
        Error,
    },
};
use serde_json::{json, Value};
use sqlx::{sqlite::SqliteRow, Row, SqliteConnection};
use uuid::Uuid;

const CHANGED: (&str, &str) = ("FACTORY_CHANGED", "正文、参考声音或来源已变更。");
const UNAVAILABLE: (&str, &str) = ("FACTORY_UNAVAILABLE", "来源暂时无法完成入库，将自动重试。");
const EXPIRED: (&str, &str) = ("FACTORY_EXPIRED", "原任务已不可用。");
const CONFLICT: (&str, &str) = ("FACTORY_CONFLICT", "任务身份或响应不匹配，已停止处理。");
const STORAGE: (&str, &str) = (
    "FACTORY_STORAGE",
    "本地存储暂时不可用，将自动重试；远端成品保留。",
);
const REFERENCE: (&str, &str) = (
    "FACTORY_REFERENCE",
    "参考录音不可用或已损坏，修复后将继续入库；也可取消任务。",
);
const INVALID: (&str, &str) = (
    "FACTORY_INVALID",
    "远端成品未通过完整性校验，已保留在来源，可取消后清理。",
);
const OVERSIZE: (&str, &str) = (
    "FACTORY_OVERSIZE",
    "整节成品超出本站可接收的大小上限，已保留在来源，需取消后清理。",
);
enum Failure {
    Transient((&'static str, &'static str)),
    Permanent {
        phase: &'static str,
        reason: (&'static str, &'static str),
    },
}

fn classify(error: &Error, task_lookup: bool) -> Failure {
    use factory::Problem;
    match error {
        Error::Http {
            problem: Some(Problem::NotFound | Problem::Gone),
            ..
        } => Failure::Permanent {
            phase: if task_lookup { "conflict" } else { "ready" },
            reason: if task_lookup { EXPIRED } else { INVALID },
        },
        Error::Http {
            problem: Some(Problem::IdConflict),
            ..
        } => Failure::Permanent {
            phase: "conflict",
            reason: CONFLICT,
        },
        Error::InvalidInput => Failure::Permanent {
            phase: "conflict",
            reason: CONFLICT,
        },
        Error::Protocol | Error::Integrity | Error::TooLarge => Failure::Permanent {
            phase: "ready",
            reason: INVALID,
        },
        Error::Storage | Error::InsufficientSpace => Failure::Transient(STORAGE),
        Error::Connect | Error::Timeout | Error::Transport | Error::Configuration => {
            Failure::Transient(UNAVAILABLE)
        }
        Error::Http { .. } => Failure::Transient(UNAVAILABLE),
    }
}

enum DecodeError {
    Storage,
    Invalid,
}

fn io_decode(e: &std::io::Error) -> DecodeError {
    if e.raw_os_error().is_some()
        || matches!(
            e.kind(),
            std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::NotFound
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::Interrupted
        )
    {
        DecodeError::Storage
    } else {
        DecodeError::Invalid
    }
}

async fn validate_mp3(
    private: &PrivateFile,
    samples: u64,
    duration_ms: u64,
) -> std::result::Result<(), DecodeError> {
    use std::os::unix::fs::OpenOptionsExt;
    if samples == 0 || duration_ms == 0 || samples / 24 != duration_ms {
        return Err(DecodeError::Invalid);
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(private.path())
        .map_err(|e| io_decode(&e))?;
    let metadata = file.metadata().map_err(|e| io_decode(&e))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(DecodeError::Invalid);
    }
    // The private copy was hashed while it was written into its own inode.
    // Decode only if the open descriptor and path still name that exact copy.
    if !private.matches(&metadata) {
        return Err(DecodeError::Storage);
    }
    let blocks =
        usize::try_from(samples.div_ceil(120_000_000).max(1)).map_err(|_| DecodeError::Invalid)?;
    let bounds =
        OperationBudget::from_plan(blocks, 1, samples).map_err(|_| DecodeError::Invalid)?;
    let (actual, ms) = measure_mp3_file(private.path(), bounds, Cancellation::new())
        .await
        .map_err(|e| io_decode(&e))?;
    let after = file.metadata().map_err(|e| io_decode(&e))?;
    let path_meta = std::fs::symlink_metadata(private.path()).map_err(|e| io_decode(&e))?;
    if !private.matches(&after) || !private.matches(&path_meta) {
        return Err(DecodeError::Storage);
    }
    // The Factory contract verifies a full gapless decode against the
    // timeline's exact sample count; no tolerance may swallow or add samples.
    if actual != samples || ms != duration_ms {
        return Err(DecodeError::Invalid);
    }
    Ok(())
}

async fn defer_in(c: &mut SqliteConnection, id: &str, (code, message): (&str, &str)) -> Result<()> {
    let failures: i64 = sqlx::query_scalar(
        "SELECT publish_failures FROM tts_factory_attempts WHERE job_id=? AND current=1",
    )
    .bind(id)
    .fetch_one(&mut *c)
    .await?;
    let now = now_ms();
    sqlx::query(
        "UPDATE tts_factory_attempts SET publish_failures=publish_failures+1
         WHERE job_id=? AND current=1 AND phase='ready'",
    )
    .bind(id)
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "UPDATE tts_jobs SET status='retry_wait',control=NULL,error_code=?,error_message=?,
         lease_owner=NULL,lease_expires_at_ms=NULL,next_attempt_at_ms=?,updated_at_ms=?
         WHERE id=? AND status='running'",
    )
    .bind(code)
    .bind(message)
    .bind(now + backoff(failures, 0).max(1000))
    .bind(now)
    .bind(id)
    .execute(&mut *c)
    .await?;
    Ok(())
}

fn warning_json(warnings: &[factory::reports::WarningInfo]) -> String {
    let items: Vec<Value> = warnings
        .iter()
        .enumerate()
        .map(|(ordinal, warning)| {
            json!({
                "ordinal": ordinal,
                "chunk": warning.chunk,
                "attempt": warning.attempt,
                "aligned": warning.aligned,
                "marks": warning.marks,
                "start_char": warning.start_char,
                "end_char": warning.end_char,
                "start_utf16": warning.start_utf16,
                "end_utf16": warning.end_utf16,
                "start_ms": warning.start_ms,
                "end_ms": warning.end_ms,
                "chars": warning.chars,
                "reasons": warning.reasons,
                "repair_round": warning.repair_round,
                "restored": warning.restored.map(|(segments, reused)| {
                    json!({"segments": segments, "reused": reused})
                }),
            })
        })
        .collect();
    Value::Array(items).to_string()
}

fn remove_published(files: &Files, rel: &str) {
    if let Ok(path) = files.resolve(rel) {
        let _ = std::fs::remove_file(path);
    }
    for suffix in crate::audio::alignment::SUFFIXES {
        if let Ok(path) = files.resolve(&format!("{rel}{suffix}")) {
            let _ = std::fs::remove_file(path);
        }
    }
    let _ = crate::audio::alignment::artifacts::discard(files, rel);
}

fn digest_text(text: &str) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
}

struct Prepared {
    section: factory::input::Section,
    timings: crate::audio::audio_timings::AudioTimings,
    timeline_sha: String,
    quality_sha: String,
    warnings_json: String,
    summary_json: String,
    timeline_json: String,
    quality_json: String,
    chunk_map: String,
}

enum SaveResult {
    Committed,
    Stopped,
    Conflict,
    Storage,
}

impl Worker {
    /// 同一目标轮换凭据时，成品及其授权仍有效。在调用方写事务中核对当前尝试和现用凭据。
    /// 确认轮换后释放租约交给新凭据接管，避免误判为冲突、失败或永久丢弃。
    async fn ready_rotated(
        &self,
        c: &mut SqliteConnection,
        id: &str,
        initial: &SqliteRow,
    ) -> Result<bool> {
        let row: Option<(i64, Option<Vec<u8>>, bool, bool)> = sqlx::query_as(
            "SELECT f.provider_version,p.secret_envelope,
                EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=f.job_id
                    AND a.current=1 AND a.phase='ready' AND a.task_id=?
                    AND a.resource_id=? AND a.request_sha256=? AND a.failure_code IS NULL),
                EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=f.job_id)
             FROM tts_factory_jobs f JOIN tts_providers p ON p.id=f.provider_id
             WHERE f.job_id=?",
        )
        .bind(initial.get::<&str, _>("task_id"))
        .bind(initial.get::<Option<&str>, _>("resource_id"))
        .bind(initial.get::<Option<&str>, _>("request_sha256"))
        .bind(id)
        .fetch_optional(&mut *c)
        .await?;
        let Some((version, secret, same_attempt, authorized)) = row else {
            return Ok(false);
        };
        Ok(authorized
            && same_attempt
            && (version != initial.get::<i64, _>("provider_version")
                || secret != initial.get::<Option<Vec<u8>>, _>("secret_envelope")))
    }

    async fn publish_defer(
        &self,
        id: &str,
        initial: &SqliteRow,
        (code, message): (&str, &str),
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control").is_some()
            || job.get::<bool, _>("user_paused")
        {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        if self.ready_rotated(&mut tx, id, initial).await? {
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(());
        }
        defer_in(&mut tx, id, (code, message)).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn publish_fail(
        &self,
        id: &str,
        initial: &SqliteRow,
        phase: &str,
        (code, message): (&str, &str),
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control") == Some("cancel")
            || job.get::<bool, _>("user_paused")
        {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        if self.ready_rotated(&mut tx, id, initial).await? {
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(());
        }
        fail(&mut tx, id, phase, (code, message)).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn handle_failure(&self, id: &str, initial: &SqliteRow, failure: Failure) -> Result<()> {
        match failure {
            Failure::Transient(reason) => self.publish_defer(id, initial, reason).await,
            Failure::Permanent { phase, reason } => {
                self.publish_fail(id, initial, phase, reason).await
            }
        }
    }

    fn same_ready(a: &SqliteRow, b: &SqliteRow) -> bool {
        a.get::<String, _>("task_id") == b.get::<String, _>("task_id")
            && a.get::<Option<String>, _>("failure_code")
                == b.get::<Option<String>, _>("failure_code")
            && a.get::<Option<String>, _>("resource_id")
                == b.get::<Option<String>, _>("resource_id")
            && a.get::<Option<String>, _>("request_sha256")
                == b.get::<Option<String>, _>("request_sha256")
            && a.get::<Option<String>, _>("expected_sha256")
                == b.get::<Option<String>, _>("expected_sha256")
            && a.get::<Option<String>, _>("retry_of") == b.get::<Option<String>, _>("retry_of")
            && a.get::<String, _>("revision_id") == b.get::<String, _>("revision_id")
            && a.get::<String, _>("text_sha256") == b.get::<String, _>("text_sha256")
            && a.get::<String, _>("config_sha256") == b.get::<String, _>("config_sha256")
            && a.get::<String, _>("provider_id") == b.get::<String, _>("provider_id")
            && a.get::<String, _>("model_id") == b.get::<String, _>("model_id")
            && a.get::<String, _>("model_key") == b.get::<String, _>("model_key")
            && a.get::<String, _>("reference_id") == b.get::<String, _>("reference_id")
            && a.get::<i64, _>("reference_version") == b.get::<i64, _>("reference_version")
            && a.get::<String, _>("reference_hash") == b.get::<String, _>("reference_hash")
            && a.get::<String, _>("origin") == b.get::<String, _>("origin")
            && a.get::<String, _>("ca_sha256") == b.get::<String, _>("ca_sha256")
            && a.get::<String, _>("options") == b.get::<String, _>("options")
            && a.get::<String, _>("readings") == b.get::<String, _>("readings")
            && a.get::<String, _>("breaks") == b.get::<String, _>("breaks")
            && a.get::<String, _>("owner_id") == b.get::<String, _>("owner_id")
            && a.get::<String, _>("job_book_id") == b.get::<String, _>("job_book_id")
            && a.get::<String, _>("job_section_id") == b.get::<String, _>("job_section_id")
            && a.get::<String, _>("job_owner_id") == b.get::<String, _>("job_owner_id")
            && a.get::<String, _>("job_options_json") == b.get::<String, _>("job_options_json")
            && a.get::<Option<String>, _>("job_reference_voice_name")
                == b.get::<Option<String>, _>("job_reference_voice_name")
            && a.get::<String, _>("base_url") == b.get::<String, _>("base_url")
            && a.get::<String, _>("settings_json") == b.get::<String, _>("settings_json")
    }

    async fn ready_recheck_in(
        &self,
        c: &mut SqliteConnection,
        id: &str,
        initial: &SqliteRow,
    ) -> Result<Option<(SqliteRow, SqliteRow)>> {
        let Some(job) = self.owned(c, id).await? else {
            return Ok(None);
        };
        if !self.boundary_in(c, id).await? {
            return Ok(None);
        }
        let Some(f) = sqlx::query(Self::ready_row())
            .bind(id)
            .fetch_optional(&mut *c)
            .await?
        else {
            fail(c, id, "conflict", CONFLICT).await?;
            return Ok(None);
        };
        if f.get::<Option<&str>, _>("failure_code").is_some() || !Self::same_ready(initial, &f) {
            fail(c, id, "conflict", CONFLICT).await?;
            return Ok(None);
        }
        let authorized: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=?)",
        )
        .bind(id)
        .fetch_one(&mut *c)
        .await?;
        if !authorized {
            fail(c, id, "retired", CHANGED).await?;
            return Ok(None);
        }
        if !same_credentials(initial, &f) {
            // The staged copy was produced with the retired secret. Keep the
            // ready attempt and let the new credential claim it again.
            release(c, id, None).await?;
            return Ok(None);
        }
        Ok(Some((job, f)))
    }

    /// 发起下一次网络操作前，确认当前就绪的尝试仍持有租约和授权，并处理待生效的取消或暂停。
    /// 在写事务外读取挂载的 CA 证书，返回前紧邻下一次 HTTP 请求，
    /// 按数据库时钟再次检查租约和控制状态。
    async fn ready_boundary(
        &self,
        id: &str,
        task: &str,
        resource: &str,
        hash: &str,
        initial: &SqliteRow,
    ) -> Result<bool> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(_) = self.owned(&mut tx, id).await? else {
            return Ok(false);
        };
        if !self.boundary_in(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(false);
        }
        let current: Option<(i64, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT f.provider_version,p.secret_envelope
             FROM tts_factory_attempts a
             JOIN tts_factory_jobs f ON f.job_id=a.job_id
             JOIN tts_providers p ON p.id=f.provider_id
             WHERE a.job_id=? AND a.current=1 AND a.phase='ready' AND a.task_id=?
               AND a.resource_id=? AND a.request_sha256=? AND a.failure_code IS NULL",
        )
        .bind(id)
        .bind(task)
        .bind(resource)
        .bind(hash)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((version, secret)) = current else {
            if !self.factory_authorized(&mut tx, id).await? {
                fail(&mut tx, id, "retired", CHANGED).await?;
            } else {
                fail(&mut tx, id, "conflict", CONFLICT).await?;
            }
            tx.commit().await?;
            return Ok(false);
        };
        if !self.factory_authorized(&mut tx, id).await? {
            fail(&mut tx, id, "retired", CHANGED).await?;
            tx.commit().await?;
            return Ok(false);
        }
        if version != initial.get::<i64, _>("provider_version")
            || secret != initial.get::<Option<Vec<u8>>, _>("secret_envelope")
        {
            // Same target and authorization, rotated credential. Keep the
            // ready result claimable by the new credential; issue no request
            // with the retired one.
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(false);
        }
        // The provider target and mounted CA digest are part of the frozen
        // identity. Fail closed for this pass if either changed.
        let target: Option<(String, String, String, String)> = sqlx::query_as(
            "SELECT f.origin,f.ca_sha256,p.base_url,p.settings_json
             FROM tts_factory_attempts a
             JOIN tts_factory_jobs f ON f.job_id=a.job_id
             JOIN tts_providers p ON p.id=f.provider_id
             WHERE a.job_id=? AND a.current=1 AND a.phase='ready' AND a.task_id=?
               AND a.resource_id=? AND a.request_sha256=? AND a.failure_code IS NULL",
        )
        .bind(id)
        .bind(task)
        .bind(resource)
        .bind(hash)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((origin, ca_sha256, base_url, settings_json)) = target else {
            tx.rollback().await?;
            return Ok(false);
        };
        let settings: serde_json::Value = match serde_json::from_str(&settings_json) {
            Ok(value) => value,
            Err(_) => {
                tx.rollback().await?;
                return Ok(false);
            }
        };
        tx.commit().await?;
        // The asynchronous CA read is outside any writer transaction. Only the
        // frozen target digest is compared here; the final check below re-reads
        // the lease/control with the database clock immediately before return.
        let matches =
            match factory::provider::Target::read(&base_url, &self.factory_http_hosts, &settings)
                .await
            {
                Ok(target) => target.origin == origin && target.fingerprint() == ca_sha256,
                Err(_) => false,
            };
        #[cfg(test)]
        if let Some(gate) = &self.boundary_gate {
            gate.pause_async().await;
        }
        if !matches {
            self.publish_defer(id, initial, UNAVAILABLE).await?;
            return Ok(false);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(_) = self.owned(&mut tx, id).await? else {
            return Ok(false);
        };
        if !self.boundary_in(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(false);
        }
        let current: Option<(i64, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT f.provider_version,p.secret_envelope
             FROM tts_factory_attempts a
             JOIN tts_factory_jobs f ON f.job_id=a.job_id
             JOIN tts_providers p ON p.id=f.provider_id
             WHERE a.job_id=? AND a.current=1 AND a.phase='ready' AND a.task_id=?
               AND a.resource_id=? AND a.request_sha256=? AND a.failure_code IS NULL",
        )
        .bind(id)
        .bind(task)
        .bind(resource)
        .bind(hash)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((version, secret)) = current else {
            if !self.factory_authorized(&mut tx, id).await? {
                fail(&mut tx, id, "retired", CHANGED).await?;
            } else {
                fail(&mut tx, id, "conflict", CONFLICT).await?;
            }
            tx.commit().await?;
            return Ok(false);
        };
        if !self.factory_authorized(&mut tx, id).await? {
            fail(&mut tx, id, "retired", CHANGED).await?;
            tx.commit().await?;
            return Ok(false);
        }
        if version != initial.get::<i64, _>("provider_version")
            || secret != initial.get::<Option<Vec<u8>>, _>("secret_envelope")
        {
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(false);
        }
        let target_now: Option<(String, String, String, String)> = sqlx::query_as(
            "SELECT f.origin,f.ca_sha256,p.base_url,p.settings_json
             FROM tts_factory_attempts a
             JOIN tts_factory_jobs f ON f.job_id=a.job_id
             JOIN tts_providers p ON p.id=f.provider_id
             WHERE a.job_id=? AND a.current=1 AND a.phase='ready' AND a.task_id=?
               AND a.resource_id=? AND a.request_sha256=? AND a.failure_code IS NULL",
        )
        .bind(id)
        .bind(task)
        .bind(resource)
        .bind(hash)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(target_now) = target_now else {
            tx.rollback().await?;
            return Ok(false);
        };
        if target_now != (origin, ca_sha256, base_url, settings_json) {
            defer_in(&mut tx, id, UNAVAILABLE).await?;
            tx.commit().await?;
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }

    fn ready_row() -> &'static str {
        "SELECT f.*,a.task_id,a.phase AS attempt_phase,a.retry_of,a.failure_code,a.resource_id,
            a.request_sha256,a.expected_sha256,p.id,p.base_url,p.settings_json,
            p.secret_envelope,p.label AS provider_label,m.display_name AS model_display_name,
            j.book_id AS job_book_id,j.section_id AS job_section_id,j.owner_id AS job_owner_id,
            j.options_json AS job_options_json,j.reference_voice_name AS job_reference_voice_name
         FROM tts_factory_jobs f JOIN tts_factory_attempts a USING(job_id)
         JOIN tts_jobs j ON j.id=f.job_id
         JOIN tts_providers p ON p.id=f.provider_id AND p.kind='factory'
         JOIN tts_models m ON m.provider_id=p.id AND m.model_key=f.model_key
         WHERE f.job_id=? AND a.current=1 AND a.phase='ready'"
    }

    pub(super) async fn execute_factory_ready(&self, id: &str) -> Result<()> {
        if !self.boundary(id).await? {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let Some(f) = sqlx::query(Self::ready_row())
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(());
        };
        if f.get::<Option<&str>, _>("failure_code").is_some() {
            return Ok(());
        }
        let Some(resource) = f.get::<Option<&str>, _>("resource_id").map(str::to_owned) else {
            return Ok(());
        };
        let Some(confirmed) = f
            .get::<Option<&str>, _>("request_sha256")
            .map(str::to_owned)
        else {
            return Ok(());
        };
        let task_id = f.get::<&str, _>("task_id").to_owned();
        let uuid = Uuid::parse_str(&task_id)?;
        let rebuilt = match queue::factory::rebuild(&mut tx, &f).await {
            Ok(input) => input,
            Err(e) if e.status().is_server_error() => {
                tx.rollback().await?;
                self.publish_defer(id, &f, UNAVAILABLE).await?;
                return Ok(());
            }
            Err(_) => {
                tx.rollback().await?;
                self.publish_fail(id, &f, "retired", CHANGED).await?;
                return Ok(());
            }
        };
        let hash = rebuilt
            .section
            .fingerprint_from_digest(&rebuilt.reference.digest);
        if f.get::<Option<&str>, _>("expected_sha256")
            .is_some_and(|expected| expected != hash)
            || confirmed != hash
        {
            tx.rollback().await?;
            self.publish_fail(id, &f, "conflict", CONFLICT).await?;
            return Ok(());
        }
        tx.rollback().await?;
        // Verify the original recording outside any writer transaction. The
        // frozen database binding is still rechecked in the short boundary and
        // final transactions below.
        if rebuilt.reference.load(&self.files).await.is_err() {
            self.publish_defer(id, &f, REFERENCE).await?;
            return Ok(());
        }
        let Some(client) = self.factory_client(&f, &f).await else {
            self.publish_defer(id, &f, UNAVAILABLE).await?;
            return Ok(());
        };
        let section = rebuilt.section;
        let reference = rebuilt.reference;
        let expected = Expected {
            id: uuid,
            request_sha256: Some(&confirmed),
        };
        // Recheck after releasing the read snapshot and before the first
        // network request of this pass.
        if !self
            .ready_boundary(id, &task_id, &resource, &confirmed, &f)
            .await?
        {
            return Ok(());
        }

        let task = match client.query(expected, &section).await {
            Ok(task) => task,
            Err(error) => {
                let failure = classify(&error, true);
                return self.handle_failure(id, &f, failure).await;
            }
        };
        let State::Succeeded(success) = task.state() else {
            return self.publish_fail(id, &f, "ready", INVALID).await;
        };
        if success.resource_id().to_string() != resource {
            return self.publish_fail(id, &f, "conflict", CONFLICT).await;
        }
        if success.exceeds_local_limit() {
            return self.publish_fail(id, &f, "ready", OVERSIZE).await;
        }
        if !self
            .ready_boundary(id, &task_id, &resource, &confirmed, &f)
            .await?
        {
            return Ok(());
        }
        let staged = match client
            .receive_guarded(
                expected,
                &section,
                &task,
                self.files.stage_dir(),
                || async {
                    match self
                        .ready_boundary(id, &task_id, &resource, &confirmed, &f)
                        .await
                    {
                        Ok(allowed) => {
                            Ok::<bool, Box<dyn std::error::Error + Send + Sync>>(allowed)
                        }
                        Err(error) => Err(error),
                    }
                },
            )
            .await
        {
            Ok(Some(staged)) => staged,
            Ok(None) => return Ok(()),
            Err(factory::ReceiveFailure::Factory(error)) => {
                let failure = classify(&error, false);
                return self.handle_failure(id, &f, failure).await;
            }
            Err(factory::ReceiveFailure::Guard(error)) => return Err(error),
        };
        if !self
            .ready_boundary(id, &task_id, &resource, &confirmed, &f)
            .await?
        {
            return Ok(());
        }
        let factory::Staged {
            audio,
            audio_bytes: expected_bytes,
            audio_sha256: audio_sha,
            timeline_json,
            quality_json,
            chunk_map,
            samples,
            duration_ms,
            summary,
            verdict,
            warnings,
        } = staged;
        // Copy the verified stream into an independent private inode while
        // hashing. The original writable download handle is never promoted.
        let source = audio.to_path_buf();
        let files = self.files.clone();
        let audio_sha_for_copy = audio_sha.clone();
        #[cfg(test)]
        let copy_gate = self.copy_gate.clone();
        let copied = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            let progress = move |_total: u64| {
                if let Some(gate) = &copy_gate {
                    gate.pause_blocking();
                }
            };
            #[cfg(not(test))]
            let progress = |_: u64| {};
            files.private_copy_with(&source, expected_bytes, &audio_sha_for_copy, progress)
        })
        .await;
        let private = match copied {
            Ok(Ok(private)) => private,
            _ => return self.publish_defer(id, &f, STORAGE).await,
        };
        drop(audio);
        match validate_mp3(&private, samples, duration_ms).await {
            Ok(()) => {}
            Err(DecodeError::Storage) => return self.publish_defer(id, &f, STORAGE).await,
            Err(DecodeError::Invalid) => return self.publish_fail(id, &f, "ready", INVALID).await,
        }
        // Report verification/normalization and artifact preparation are CPU
        // and serialization work; keep them out of the writer transaction and
        // let the select heartbeat keep renewing the lease concurrently.
        let warning_count = warnings.len() as i64;
        let prepared = tokio::task::spawn_blocking(move || {
            let timings = crate::audio::alignment::seed(section.text(), &chunk_map);
            let timeline_sha = digest_text(&timeline_json);
            let quality_sha = digest_text(&quality_json);
            let warnings_json = warning_json(&warnings);
            let summary_json = serde_json::to_string(&summary)?;
            Ok::<Prepared, Box<dyn std::error::Error + Send + Sync>>(Prepared {
                section,
                timings,
                timeline_sha,
                quality_sha,
                warnings_json,
                summary_json,
                timeline_json,
                quality_json,
                chunk_map,
            })
        })
        .await??;
        let Prepared {
            section,
            timings,
            timeline_sha,
            quality_sha,
            warnings_json,
            summary_json,
            timeline_json,
            quality_json,
            chunk_map,
        } = prepared;
        // Reverify the original WAV outside the final writer transaction; the
        // short transaction below rechecks the current lease/control/attempt.
        if reference.load(&self.files).await.is_err() {
            return self.publish_defer(id, &f, REFERENCE).await;
        }
        let media = self.files.snapshot_guard().await?;
        let bucket = f.get::<&str, _>("job_book_id").to_owned();
        let part = f.get::<&str, _>("job_section_id").to_owned();
        let rendition = Uuid::new_v4().to_string();
        let rel = format!("audio/{bucket}/{part}/{rendition}.mp3");
        // Precheck before writing artifacts so a paused/canceled/lost lease does
        // not prepare files that must immediately be discarded.
        {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            let Some((_job, _)) = self.ready_recheck_in(&mut tx, id, &f).await? else {
                tx.commit().await?;
                return Ok(());
            };
            let already: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tts_factory_reports WHERE task_id=? OR job_id=?)",
            )
            .bind(&task_id)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if already {
                tx.rollback().await?;
                return self.publish_fail(id, &f, "conflict", CONFLICT).await;
            }
            tx.commit().await?;
        }
        let files = self.files.clone();
        let rel_for_artifacts = rel.clone();
        let written = tokio::task::spawn_blocking(move || {
            crate::audio::alignment::write_artifacts(
                &files,
                &rel_for_artifacts,
                section.text(),
                &timings,
            )
        })
        .await;
        if !matches!(written, Ok(Ok(()))) {
            remove_published(&self.files, &rel);
            return self.publish_defer(id, &f, STORAGE).await;
        }
        #[cfg(test)]
        if let Some(checkpoint) = &self.publication_checkpoints {
            checkpoint.before.notify_one();
            checkpoint.enter.notified().await;
        }
        let save: Result<SaveResult> = async {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            let Some((_job, active)) = self.ready_recheck_in(&mut tx, id, &f).await? else {
                tx.commit().await?;
                return Ok(SaveResult::Stopped);
            };
            let already: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tts_factory_reports WHERE task_id=? OR job_id=?)",
            )
            .bind(&task_id)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if already {
                tx.rollback().await?;
                return Ok(SaveResult::Conflict);
            }
            if self.files.publish_private(&private, &rel).is_err() {
                tx.rollback().await?;
                return Ok(SaveResult::Storage);
            }
            let provider_label: String = active.get("provider_label");
            let model_display_name: String = active.get("model_display_name");
            let voice_name: Option<&str> = active.get("job_reference_voice_name");
            sqlx::query(
                "INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_id,
                 provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,
                 options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms,
                 reference_voice_id,reference_voice_name,media_sha256)
                 VALUES(?,?,?,?,?,'factory',?,?,?,'',?,?,?,?,?,?,?,CAST(unixepoch('subsec')*1000 AS INTEGER),?,?,?)",
            )
            .bind(&rendition)
            .bind(&bucket)
            .bind(&part)
            .bind(active.get::<&str, _>("revision_id"))
            .bind(active.get::<&str, _>("provider_id"))
            .bind(&provider_label)
            .bind(active.get::<&str, _>("model_key"))
            .bind(&model_display_name)
            .bind(voice_name.unwrap_or("参考声音"))
            .bind(active.get::<&str, _>("job_options_json"))
            .bind(&rel)
            .bind(expected_bytes as i64)
            .bind(duration_ms as i64)
            .bind(&chunk_map)
            .bind(active.get::<&str, _>("job_owner_id"))
            .bind(active.get::<&str, _>("reference_id"))
            .bind(voice_name)
            .bind(&audio_sha)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO tts_factory_reports(rendition_id,job_id,task_id,resource_id,revision_id,
                 request_sha256,text_sha256,audio_sha256,timeline_sha256,quality_sha256,
                 timeline_json,quality_json,summary_json,verdict,warnings_json,warning_count,
                 duration_ms,samples,created_at_ms)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,CAST(unixepoch('subsec')*1000 AS INTEGER))",
            )
            .bind(&rendition)
            .bind(id)
            .bind(&task_id)
            .bind(&resource)
            .bind(active.get::<&str, _>("revision_id"))
            .bind(&confirmed)
            .bind(active.get::<&str, _>("text_sha256"))
            .bind(&audio_sha)
            .bind(&timeline_sha)
            .bind(&quality_sha)
            .bind(&timeline_json)
            .bind(&quality_json)
            .bind(&summary_json)
            .bind(&verdict)
            .bind(&warnings_json)
            .bind(warning_count)
            .bind(duration_ms as i64)
            .bind(samples as i64)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE rendition_alignments SET status='done',granularity='chunk',artifacts_ready=1,
                 completed_generation=NULL,last_error=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,
                 speech_language='zh',updated_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
                 WHERE rendition_id=?",
            )
            .bind(&rendition)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE tts_factory_attempts SET phase='retired',failure_code=NULL
                 WHERE task_id=? AND phase='ready' AND current=1",
            )
            .bind(&task_id)
            .execute(&mut *tx)
            .await?;
            let updated = sqlx::query(
                "UPDATE tts_jobs SET status='completed',control=NULL,error_code=NULL,error_message=NULL,
                 lease_owner=NULL,lease_expires_at_ms=NULL,next_attempt_at_ms=NULL,
                 result_rendition_id=?,finished_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER),
                 updated_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER),chars_done=chars_total
                 WHERE id=? AND status='running' AND lease_owner=?
                   AND lease_expires_at_ms>CAST(unixepoch('subsec')*1000 AS INTEGER)",
            )
            .bind(&rendition)
            .bind(id)
            .bind(&self.id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if updated != 1 {
                return Err(sqlx::Error::RowNotFound.into());
            }
            tx.commit().await?;
            Ok(SaveResult::Committed)
        }
        .await;
        match save {
            Ok(SaveResult::Committed) => {
                drop(media);
                Ok(())
            }
            Ok(SaveResult::Stopped) => {
                remove_published(&self.files, &rel);
                let _ = media;
                Ok(())
            }
            Ok(SaveResult::Conflict) => {
                remove_published(&self.files, &rel);
                let _ = media;
                self.publish_fail(id, &f, "conflict", CONFLICT).await
            }
            Ok(SaveResult::Storage) => {
                remove_published(&self.files, &rel);
                let _ = media;
                self.publish_defer(id, &f, STORAGE).await
            }
            Err(error) => {
                remove_published(&self.files, &rel);
                let _ = media;
                Err(error)
            }
        }
    }
}
