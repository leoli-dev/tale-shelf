//! 每个租约只发一次 POST 或 GET。发送前先提交结果未定的状态。
//! 失去租约或未收到响应均不构成再次生成的授权。
use super::{
    factory::{
        self,
        provider::{Fault, Target},
        task::{Expected, State, Task},
        Client, Error, Problem,
    },
    queue, secrets, Result, Worker,
};
use crate::auth::now_ms;
use sqlx::{sqlite::SqliteRow, Row, SqliteConnection};
use uuid::Uuid;

const MAX_SENDS: i64 = 5;
const CONFLICT: (&str, &str) = ("FACTORY_CONFLICT", "任务身份或响应不匹配，已停止处理。");
const UNAVAILABLE: (&str, &str) = ("FACTORY_UNAVAILABLE", "来源无法完成本次生成。");
const EXPIRED: (&str, &str) = ("FACTORY_EXPIRED", "原任务已不可用。");
const CHANGED: (&str, &str) = ("FACTORY_CHANGED", "正文、参考声音或来源已变更。");
const INVALID_SECTION: (&str, &str) = (
    "FACTORY_UPLOAD_REJECTED",
    "来源拒绝了本节文字、读音或参考录音（invalid_section_or_reference）。若来源仍是旧版本，可能尚未支持未标注的英文、数字、其他拉丁字母或常见连接符；可升级来源服务后重试，或仅为需要的片段设置读音、调整停顿，或更换参考录音/逐字稿。",
);
// The validated result exists at the source but exceeds what this site will
// receive. Keep it out of automatic history cleanup.
const OVERSIZE: (&str, &str) = (
    "FACTORY_OVERSIZE",
    "整节成品超出本站可接收的大小上限，已保留在来源，需取消后清理。",
);
const EXECUTE_ROW: &str = "SELECT f.*,a.task_id,a.phase,a.retry_of,a.expected_sha256,a.request_sha256,a.failures,a.failure_code,
            a.dispatch,j.attempts,p.id,p.base_url,p.settings_json,p.secret_envelope,
            (SELECT reuse_until_ms FROM tts_factory_attempts parent WHERE parent.task_id=a.retry_of
             AND parent.job_id=a.job_id AND parent.phase='reusable') AS parent_until,
            -- A DELETE of the parent was acknowledged before this lease began.
            EXISTS(SELECT 1 FROM tts_factory_attempts parent WHERE parent.task_id=a.retry_of
             AND parent.job_id=a.job_id AND parent.phase='retired' AND parent.remote_phase='deleted') AS parent_fenced
            FROM tts_factory_jobs f JOIN tts_factory_attempts a USING(job_id) JOIN tts_jobs j ON j.id=f.job_id
            JOIN tts_providers p ON p.id=f.provider_id AND p.kind='factory'
            WHERE f.job_id=? AND a.current=1 AND a.phase IN ('pending','uncertain','resend','poll')";

enum Cleanup {
    /// 远端任务已标记删除，后续引用该任务的上传或重试均会失败。
    Deleted,
    /// 此标识已属于其他请求。不得操作该任务，也不能据此确认原请求状态。
    Suppressed,
}

pub(super) fn backoff(failures: i64, minimum: i64) -> i64 {
    minimum.max((3000_i64 << failures.clamp(0, 7)).min(300_000))
}

pub(super) async fn fail(
    c: &mut SqliteConnection,
    id: &str,
    phase: &str,
    (code, message): (&str, &str),
) -> Result<()> {
    sqlx::query(
        "UPDATE tts_factory_attempts SET phase=?,failure_code=? WHERE job_id=? AND current=1",
    )
    .bind(phase)
    .bind(code)
    .bind(id)
    .execute(&mut *c)
    .await?;
    let now = now_ms();
    sqlx::query("UPDATE tts_jobs SET status=CASE control WHEN 'pause' THEN 'paused' ELSE 'failed' END,error_code=?,error_message=?,control=NULL,
        lease_owner=NULL,lease_expires_at_ms=NULL,next_attempt_at_ms=NULL,finished_at_ms=CASE WHEN control IS NULL THEN ? END,updated_at_ms=? WHERE id=?")
        .bind(code).bind(message).bind(now).bind(now).bind(id).execute(c).await?;
    Ok(())
}

pub(super) async fn release(c: &mut SqliteConnection, id: &str, delay: Option<i64>) -> Result<()> {
    let now = now_ms();
    sqlx::query("UPDATE tts_jobs SET status=CASE control WHEN 'pause' THEN 'paused' ELSE 'retry_wait' END,
        control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,next_attempt_at_ms=?,updated_at_ms=? WHERE id=?")
        .bind(delay.map(|d|now+d.max(1000))).bind(now).bind(id).execute(c).await?;
    Ok(())
}

/// 同一目标轮换凭据时，只替换加密的密钥并递增来源版本。
/// 在一次写入中同步更新活动尝试与来源版本，使旧快照能识别新版本及信封，
/// 其他冻结的身份字段保持不变。
pub(super) fn same_credentials(a: &SqliteRow, b: &SqliteRow) -> bool {
    a.get::<i64, _>("provider_version") == b.get::<i64, _>("provider_version")
        && a.get::<Option<Vec<u8>>, _>("secret_envelope")
            == b.get::<Option<Vec<u8>>, _>("secret_envelope")
}

impl Worker {
    async fn factory_release(&self, id: &str, delay: Option<i64>) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control") == Some("cancel") {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        release(&mut tx, id, delay).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn factory_fail(&self, id: &str, phase: &str, reason: (&str, &str)) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control") == Some("cancel") {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        fail(&mut tx, id, phase, reason).await?;
        tx.commit().await?;
        Ok(())
    }

    /// 仅当当前轮次和冻结标识仍匹配时，才确认重建失败。若读取快照后同一目标轮换了凭据，
    /// 应释放租约，让新凭据重建并继续原任务，不能终止仍有效的尝试。
    async fn factory_fail_changed(
        &self,
        id: &str,
        snapshot: &SqliteRow,
        phase: &str,
        reason: (&str, &str),
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control") == Some("cancel") {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        let Some(current) = sqlx::query(EXECUTE_ROW)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(());
        };
        if !Self::same_attempt(snapshot, &current) {
            return Ok(());
        }
        if !self.factory_authorized(&mut tx, id).await? {
            fail(&mut tx, id, "retired", CHANGED).await?;
            tx.commit().await?;
            return Ok(());
        }
        if !same_credentials(snapshot, &current) {
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(());
        }
        fail(&mut tx, id, phase, reason).await?;
        tx.commit().await?;
        Ok(())
    }

    /// 外部读取完成后，在发起依赖该结果的请求或事务前重新核对冻结输入。调用方持有短写事务。
    pub(super) async fn factory_authorized(
        &self,
        c: &mut SqliteConnection,
        id: &str,
    ) -> Result<bool> {
        Ok(
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=?)",
            )
            .bind(id)
            .fetch_one(&mut *c)
            .await?,
        )
    }

    fn same_attempt(a: &SqliteRow, b: &SqliteRow) -> bool {
        a.get::<String, _>("task_id") == b.get::<String, _>("task_id")
            && a.get::<String, _>("phase") == b.get::<String, _>("phase")
            && a.get::<Option<String>, _>("retry_of") == b.get::<Option<String>, _>("retry_of")
            && a.get::<Option<String>, _>("expected_sha256")
                == b.get::<Option<String>, _>("expected_sha256")
            && a.get::<Option<String>, _>("request_sha256")
                == b.get::<Option<String>, _>("request_sha256")
            && a.get::<i64, _>("failures") == b.get::<i64, _>("failures")
            && a.get::<Option<String>, _>("failure_code")
                == b.get::<Option<String>, _>("failure_code")
            && a.get::<i64, _>("dispatch") == b.get::<i64, _>("dispatch")
            && a.get::<i64, _>("attempts") == b.get::<i64, _>("attempts")
            && a.get::<Option<i64>, _>("parent_until") == b.get::<Option<i64>, _>("parent_until")
            && a.get::<bool, _>("parent_fenced") == b.get::<bool, _>("parent_fenced")
            && a.get::<String, _>("owner_id") == b.get::<String, _>("owner_id")
            && a.get::<String, _>("revision_id") == b.get::<String, _>("revision_id")
            && a.get::<String, _>("provider_id") == b.get::<String, _>("provider_id")
            && a.get::<String, _>("model_id") == b.get::<String, _>("model_id")
            && a.get::<String, _>("model_key") == b.get::<String, _>("model_key")
            && a.get::<String, _>("reference_id") == b.get::<String, _>("reference_id")
            && a.get::<i64, _>("reference_version") == b.get::<i64, _>("reference_version")
            && a.get::<String, _>("reference_hash") == b.get::<String, _>("reference_hash")
            && a.get::<String, _>("origin") == b.get::<String, _>("origin")
            && a.get::<String, _>("ca_sha256") == b.get::<String, _>("ca_sha256")
            && a.get::<String, _>("text_sha256") == b.get::<String, _>("text_sha256")
            && a.get::<String, _>("config_sha256") == b.get::<String, _>("config_sha256")
            && a.get::<String, _>("options") == b.get::<String, _>("options")
            && a.get::<String, _>("readings") == b.get::<String, _>("readings")
            && a.get::<String, _>("breaks") == b.get::<String, _>("breaks")
            && a.get::<String, _>("base_url") == b.get::<String, _>("base_url")
            && a.get::<String, _>("settings_json") == b.get::<String, _>("settings_json")
    }

    // Cleanup is allowed with a disabled provider, but only at the frozen
    // origin and with the exact CA bytes used to construct this client.
    pub(super) async fn factory_client(&self, p: &SqliteRow, target: &SqliteRow) -> Option<Client> {
        let settings = serde_json::from_str(p.get("settings_json")).ok()?;
        let t = Target::read(p.get("base_url"), &self.factory_http_hosts, &settings)
            .await
            .ok()?;
        if t.origin != target.get::<&str, _>("origin")
            || t.fingerprint() != target.get::<&str, _>("ca_sha256")
        {
            return None;
        }
        let ring = crate::crypto::MasterKeyRing::load(self.factory_keyring.as_deref()?).ok()?;
        let token = secrets::decrypt(
            &ring,
            Uuid::parse_str(p.get("id")).ok()?,
            "factory",
            p.get::<Option<&[u8]>, _>("secret_envelope")?,
        )
        .ok()?;
        let client = t.client(&self.factory_http_hosts, &token).ok()?;
        #[cfg(test)]
        let client = {
            let mut client = client;
            client.verify_gate = self.verify_gate.clone();
            client.stage_gate = self.stage_gate.clone();
            client.available_override = self.available_override.clone();
            client
        };
        Some(client)
    }

    pub(super) async fn factory_health(&self, p: &SqliteRow) -> Result<()> {
        let id: &str = p.get("id");
        let Some(target) = sqlx::query(
            "SELECT origin,ca_sha256 FROM tts_factory_live WHERE provider_id=? LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(());
        };
        let Some(client) = self.factory_client(p, &target).await else {
            return Ok(());
        };
        if client.probe().await.is_ok() {
            sqlx::query("UPDATE tts_providers SET health_status='ok',health_message=NULL,health_checked_at_ms=?
                WHERE id=? AND version=? AND health_checked_at_ms IS ? AND health_status=?")
                .bind(now_ms()).bind(id).bind(p.get::<i64,_>("version"))
                .bind(p.get::<Option<i64>,_>("health_checked_at_ms")).bind(p.get::<&str,_>("health_status"))
                .execute(&self.pool).await?;
        }
        Ok(())
    }

    pub(in crate::tts) async fn factory_cleanup(&self) -> Result<()> {
        let Some(d)=sqlx::query("SELECT d.*,p.id,p.settings_json,p.secret_envelope,p.base_url,p.version AS provider_version FROM tts_factory_deletions d
            JOIN tts_providers p ON p.id=d.provider_id AND p.kind='factory' WHERE d.due_ms<=? ORDER BY d.due_ms,d.task_id LIMIT 1")
            .bind(now_ms()).fetch_optional(&self.pool).await? else{return Ok(())};
        let uuid = Uuid::parse_str(d.get("task_id"))?;
        let result = async {
            let client = self
                .factory_client(&d, &d)
                .await
                .ok_or(Error::Configuration)?;
            match client.can_delete(uuid, d.get("expected_sha256")).await? {
                factory::DeleteCheck::Conflict => return Ok(Cleanup::Suppressed),
                factory::DeleteCheck::Terminal => {
                    // The DELETE itself might time out. Persist the end of
                    // generation before waiting for storage reclamation.
                    sqlx::query("UPDATE tts_factory_deletions SET holds_slot=0 WHERE task_id=?")
                        .bind(d.get::<&str, _>("task_id"))
                        .execute(&self.pool)
                        .await
                        .map_err(|_| Error::Storage)?;
                }
                factory::DeleteCheck::NeedsFence => {}
            }
            client.delete(uuid).await.map(|()| Cleanup::Deleted)
        }
        .await;
        // Only a well-formed, different identity (or an explicit id_conflict)
        // permanently suppresses deletion. Network failures, a lost 204 and any
        // untrustworthy reply keep the outbox row for another pass.
        match result {
            Ok(Cleanup::Deleted) => {
                // A DELETE tombstone fences every late upload, including a
                // retry that names this task as its parent. Remember it in the
                // same transaction that retires the outbox row.
                let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                sqlx::query("UPDATE tts_factory_attempts SET remote_phase='deleted' WHERE task_id=? AND phase='retired'")
                    .bind(d.get::<&str, _>("task_id"))
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("DELETE FROM tts_factory_deletions WHERE task_id=?")
                    .bind(d.get::<&str, _>("task_id"))
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
            Ok(Cleanup::Suppressed)
            | Err(Error::Http {
                problem: Some(Problem::IdConflict),
                ..
            }) => {
                sqlx::query("DELETE FROM tts_factory_deletions WHERE task_id=?")
                    .bind(d.get::<&str, _>("task_id"))
                    .execute(&self.pool)
                    .await?;
            }
            Err(e) => {
                let rotated: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM tts_providers WHERE id=? AND kind='factory'
                        AND (version<>? OR secret_envelope IS NOT ?))",
                )
                .bind(d.get::<&str, _>("provider_id"))
                .bind(d.get::<i64, _>("provider_version"))
                .bind(d.get::<Option<&[u8]>, _>("secret_envelope"))
                .fetch_one(&self.pool)
                .await?;
                if rotated {
                    // The request used the previous secret. Keep the outbox
                    // row and let the new credential retry without penalty.
                    sqlx::query("UPDATE tts_factory_deletions SET due_ms=0 WHERE task_id=?")
                        .bind(d.get::<&str, _>("task_id"))
                        .execute(&self.pool)
                        .await?;
                } else {
                    let minimum = match e {
                        Error::Http { retry_after, .. } => retry_after.as_millis() as i64,
                        _ => 0,
                    };
                    sqlx::query(
                        "UPDATE tts_factory_deletions SET due_ms=?,failures=failures+1 WHERE task_id=?",
                    )
                    .bind(now_ms() + backoff(d.get("failures"), minimum))
                    .bind(d.get::<&str, _>("task_id"))
                    .execute(&self.pool)
                    .await?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn execute_factory(&self, id: &str) -> Result<()> {
        // Short state lock: resolve ready handoff, controls and take a stable
        // control snapshot. All CPU and file work below runs without a writer
        // lock.
        let paused_before = {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            let Some(job) = self.owned(&mut tx, id).await? else {
                return Ok(());
            };
            let current_phase: Option<String> = sqlx::query_scalar(
                "SELECT phase FROM tts_factory_attempts WHERE job_id=? AND current=1",
            )
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            if current_phase.as_deref() == Some("ready") {
                tx.commit().await?;
                return self.execute_factory_ready(id).await;
            }
            let paused = job.get::<Option<&str>, _>("effective_control") == Some("pause")
                || job.get::<bool, _>("user_paused");
            if job.get::<Option<&str>, _>("effective_control") == Some("cancel") {
                self.boundary_in(&mut tx, id).await?;
                tx.commit().await?;
                return Ok(());
            }
            if paused && current_phase.as_deref() == Some("pending") {
                self.boundary_in(&mut tx, id).await?;
                tx.commit().await?;
                return Ok(());
            }
            tx.commit().await?;
            paused
        };
        // Read the attempt, provider credential and frozen binding in one
        // snapshot and rebuild from that exact row. A rotation committed before
        // the snapshot is already visible in both the job and provider rows.
        let (f, rebuilt) = {
            let mut tx = self.pool.begin().await?;
            let Some(f) = sqlx::query(EXECUTE_ROW)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
            else {
                tx.rollback().await?;
                return Ok(());
            };
            let rebuilt = queue::factory::rebuild(&mut tx, &f).await;
            tx.rollback().await?;
            match rebuilt {
                Ok(input) => (f, input),
                Err(e) if e.status().is_server_error() => {
                    self.factory_release(id, Some(30_000)).await?;
                    return Ok(());
                }
                // Authorization or a frozen identity no longer holds.
                Err(_) => {
                    self.factory_fail_changed(id, &f, "retired", CHANGED)
                        .await?;
                    return Ok(());
                }
            }
        };
        let phase: &str = f.get("phase");
        let queue::factory::Rebuilt { section, reference } = rebuilt;
        // Status checks must not depend on reading the WAV. The database digest
        // belongs to the frozen owner/version/transcript binding. Recompute
        // the full request hash with it even for an unacknowledged upload.
        let hash = section.fingerprint_from_digest(&reference.digest);
        let Some(client) = self.factory_client(&f, &f).await else {
            self.factory_release(id, Some(60_000)).await?;
            return Ok(());
        };
        let uuid = Uuid::parse_str(f.get("task_id"))?;
        let confirmed: Option<&str> = f.get("request_sha256");
        // The Factory decides reuse with its own clock. A parent that looks
        // expired here may still admit a child that was already uploaded.
        // After local expiry nothing more is sent, and a negative lookup is
        // final only after the parent's tombstone was acknowledged earlier.
        let parent_expired = |row: &SqliteRow| {
            row.get::<Option<&str>, _>("retry_of").is_some()
                && row
                    .get::<Option<i64>, _>("parent_until")
                    .is_none_or(|until| until <= now_ms())
        };
        // Pending has no possible admission. Probe after an explicit
        // refusal, but a failed connection sent nothing to probe for.
        // Resend, in contrast, always has an older unresolved upload.
        let sends = f.get::<i64, _>("attempts");
        let upload = !paused_before
            && !parent_expired(&f)
            && sends < MAX_SENDS
            && f.get::<Option<&str>, _>("failure_code").is_none()
            && (phase == "resend" || (phase == "pending" && f.get::<i64, _>("failures") == 0));
        if f.get::<Option<&str>, _>("expected_sha256")
            .is_some_and(|h| h != hash)
            || confirmed.is_some_and(|h| h != hash)
            || (upload && confirmed.is_some())
        {
            self.factory_fail(id, "conflict", CONFLICT).await?;
            return Ok(());
        }
        enum Wav {
            NotNeeded,
            Loaded(Vec<u8>),
            Missing,
            Damaged,
        }
        let wav = if upload {
            match reference.load(&self.files).await {
                Ok(bytes) => Wav::Loaded(bytes),
                // The older POST can still commit. Keep reconciling its key
                // without sending any new bytes or treating damage as revocation.
                Err(_) if phase == "resend" => Wav::NotNeeded,
                Err(Fault::Missing) => Wav::Missing,
                Err(Fault::Damaged) => Wav::Damaged,
            }
        } else {
            Wav::NotNeeded
        };
        match &wav {
            Wav::Missing => {
                self.factory_release(id, Some(30_000)).await?;
                return Ok(());
            }
            Wav::Damaged => {
                // An unsent child has no in-flight upload. Keep the current
                // round retryable against its parent, whose reuse window and
                // authorization are rechecked by the retry control before a
                // new attempt is made.
                let next = if phase == "pending" && f.get::<Option<&str>, _>("retry_of").is_some() {
                    "rejected"
                } else {
                    "retired"
                };
                self.factory_fail_changed(id, &f, next, CHANGED).await?;
                return Ok(());
            }
            Wav::NotNeeded | Wav::Loaded(_) => {}
        }
        // Re-read the provider target and mounted CA digest after slow local
        // I/O, outside any writer transaction.
        let target_matches = match serde_json::from_str::<serde_json::Value>(f.get("settings_json"))
        {
            Ok(settings) => {
                match Target::read(f.get("base_url"), &self.factory_http_hosts, &settings).await {
                    Ok(target) => {
                        target.origin == f.get::<&str, _>("origin")
                            && target.fingerprint() == f.get::<&str, _>("ca_sha256")
                    }
                    Err(_) => false,
                }
            }
            Err(_) => false,
        };
        if !target_matches {
            self.factory_release(id, Some(60_000)).await?;
            return Ok(());
        }
        #[cfg(test)]
        if let Some(gate) = &self.boundary_gate {
            gate.pause_async().await;
        }
        // Final short transaction immediately before the HTTP request: recheck
        // the database-clock lease, control, frozen attempt and authorization,
        // and commit uncertainty before sending anything.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control") == Some("cancel") {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        let Some(f2) = sqlx::query(EXECUTE_ROW)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(());
        };
        if !Self::same_attempt(&f, &f2) {
            return Ok(());
        }
        if !self.factory_authorized(&mut tx, id).await? {
            fail(&mut tx, id, "retired", CHANGED).await?;
            tx.commit().await?;
            return Ok(());
        }
        if !same_credentials(&f, &f2) {
            // Same target and still authorized, but the administrator rotated
            // the source credential. Do not send with the stale secret or
            // settle this attempt; leave it claimable for the new credential.
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(());
        }
        let paused = job.get::<Option<&str>, _>("effective_control") == Some("pause")
            || job.get::<bool, _>("user_paused");
        if phase == "pending" && paused {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        // Disk I/O may have crossed the local deadline or a pause control may
        // have arrived. Read-only reconciliation still proceeds, never POST.
        let expired = parent_expired(&f2);
        if phase == "pending" && (expired || sends >= MAX_SENDS) {
            fail(
                &mut tx,
                id,
                "rejected",
                if expired { EXPIRED } else { UNAVAILABLE },
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        let upload_now = !paused
            && !expired
            && sends < MAX_SENDS
            && f2.get::<Option<&str>, _>("failure_code").is_none()
            && (phase == "resend" || (phase == "pending" && f2.get::<i64, _>("failures") == 0));
        if upload_now && !matches!(&wav, Wav::Loaded(_)) && phase != "resend" {
            // The controls changed during preparation and now require an
            // upload that was not prepared. Leave the pass to the next claim.
            return Ok(());
        }
        let post = upload_now && matches!(&wav, Wav::Loaded(_));
        let dispatch = f2.get::<i64, _>("dispatch") + 1;
        // Persist uncertainty before POST. A read-only probe after a
        // refusal must remain pending even if this lease is lost.
        sqlx::query(
            "UPDATE tts_factory_attempts SET dispatch=?,expected_sha256=?,
            phase=CASE WHEN ? OR phase='resend' THEN 'uncertain' ELSE phase END WHERE task_id=?",
        )
        .bind(dispatch)
        .bind(&hash)
        .bind(post)
        .bind(f2.get::<&str, _>("task_id"))
        .execute(&mut *tx)
        .await?;
        if post {
            sqlx::query("UPDATE tts_jobs SET attempts=attempts+1 WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;

        let expected = Expected {
            id: uuid,
            request_sha256: Some(confirmed.unwrap_or(&hash)),
        };
        let upload = match (&wav, post) {
            (Wav::Loaded(bytes), true) => Some(bytes.as_slice()),
            _ => None,
        };
        let reply = client.dispatch_task(expected, &section, upload).await;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if job.get::<Option<&str>, _>("effective_control") == Some("cancel") {
            self.boundary_in(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(());
        }
        let current:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_factory_attempts
            WHERE job_id=? AND current=1 AND task_id=? AND dispatch=? AND phase IN ('pending','uncertain','poll'))")
            .bind(id).bind(f.get::<&str,_>("task_id")).bind(dispatch).fetch_one(&mut *tx).await?;
        if !current {
            return Ok(());
        }
        let authorized: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=?)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if !authorized {
            sqlx::query("DELETE FROM tts_factory_live WHERE job_id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(());
        }
        let credentials: Option<(i64, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT f.provider_version,p.secret_envelope FROM tts_factory_jobs f
             JOIN tts_providers p ON p.id=f.provider_id WHERE f.job_id=?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((provider_version, secret)) = credentials else {
            return Ok(());
        };
        if provider_version != f.get::<i64, _>("provider_version")
            || secret != f.get::<Option<Vec<u8>>, _>("secret_envelope")
        {
            // The reply was produced under the previous credential. Its task
            // identity stays recorded or uncertain; let the new credential
            // reconcile the same task before writing any verdict.
            release(&mut tx, id, None).await?;
            tx.commit().await?;
            return Ok(());
        }
        match reply {
            Ok(Some(task)) => record(&mut tx, id, &task).await?,
            Ok(None) => fail(&mut tx, id, "conflict", CONFLICT).await?,
            Err(e) => recover_reply(&mut tx, id, &f, post, expired, e).await?,
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn record(c: &mut SqliteConnection, id: &str, task: &Task) -> Result<()> {
    let percent = i64::from(task.progress().percent);
    let mut phase = "poll";
    let mut resource = None;
    let mut until = None;
    let mut preview = None;
    let mut oversize = false;
    match task.state() {
        State::Succeeded(success) => {
            phase = "ready";
            resource = Some(success.resource_id().to_string());
            oversize = success.exceeds_local_limit();
        }
        State::Failed(failure) => {
            preview = Some(failure.preview());
            // Even a deadline already in our past may be live at the source.
            until = failure.reuse_until_ms;
            phase = if until.is_some() {
                "reusable"
            } else {
                "retired"
            };
        }
        State::Queued | State::Running => {}
    }
    // Even an immediately terminal first GET confirms the child. Retire
    // its parent only in this transaction with the validated request hash.
    // Confirm a terminal failure before fail() retires it, so even a
    // pending probe that finds the task goes through the cleanup trigger.
    sqlx::query("UPDATE tts_factory_attempts SET phase=?,percent=?,request_sha256=?,resource_id=?,reuse_until_ms=?,reclaim_after_ms=?,failures=0,failure_code=NULL,remote_phase=?,failure_preview=?
        WHERE job_id=? AND current=1")
        .bind(if phase == "retired" { "poll" } else { phase }).bind(percent).bind(task.request_sha256()).bind(resource).bind(until)
        .bind(until.map(|_| now_ms() + 86_400_000))
        .bind(task.phase.key()).bind(preview).bind(id).execute(&mut *c).await?;
    sqlx::query(
        "UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=?1 AND phase='reusable'
        AND task_id=(SELECT retry_of FROM tts_factory_attempts WHERE job_id=?1 AND current=1)",
    )
    .bind(id)
    .execute(&mut *c)
    .await?;
    sqlx::query("UPDATE tts_jobs SET chars_done=chars_total*?/100 WHERE id=?")
        .bind(percent)
        .bind(id)
        .execute(&mut *c)
        .await?;
    if let State::Failed(failure) = task.state() {
        let error = match failure.code {
            factory::task::FailureCode::QualityBlocked => ("FACTORY_QUALITY", "整节未通过质检。"),
            factory::task::FailureCode::AudioUnavailable => {
                ("FACTORY_AUDIO", "部分内容没有可用的录音。")
            }
            factory::task::FailureCode::BreezeContextTooLong => (
                "FACTORY_BREEZE_CONTEXT_TOO_LONG",
                "Breeze TTS 2 上下文超限。请换用更短的参考音和对应逐字稿，或拆分过长的读音后重新生成。",
            ),
            _ => UNAVAILABLE,
        };
        fail(c, id, phase, error).await
    } else if oversize {
        // Keep the resource identity for diagnosis and explicit cleanup.
        // The remote generation finished, so it no longer holds the slot.
        fail(c, id, phase, OVERSIZE).await
    } else {
        // NULL wakeup keeps a ready resource durable but unclaimable until
        // the publisher can verify and commit all three parts atomically.
        release(
            c,
            id,
            (phase == "poll").then_some(task.retry_after.as_millis() as i64),
        )
        .await
    }
}

enum Refusal {
    Retry,
    Final,
}

// Factory 0.6 rejects these before inserting this upload. In particular,
// a generic 5xx (including ENOSPC during cleanup) is not admission evidence.
fn refusal(e: &Error, child: bool) -> Option<Refusal> {
    match e {
        Error::Http {
            problem: Some(Problem::Unauthorized | Problem::QueueFull),
            ..
        } => Some(Refusal::Retry),
        Error::Http {
            problem: Some(Problem::RetryUnavailable),
            ..
        } if child => Some(Refusal::Final),
        Error::InvalidInput
        | Error::Http {
            problem:
                Some(Problem::InvalidUpload | Problem::InvalidSection | Problem::ModelNotInstalled),
            ..
        } => Some(Refusal::Final),
        _ => None,
    }
}

async fn recover_reply(
    c: &mut SqliteConnection,
    id: &str,
    f: &SqliteRow,
    post: bool,
    expired: bool,
    e: Error,
) -> Result<()> {
    let before: &str = f.get("phase");
    let sends = f.get::<i64, _>("attempts") + i64::from(post);
    let failures: i64 = f.get("failures");
    let minimum = match &e {
        Error::Http { retry_after, .. } => retry_after.as_millis() as i64,
        _ => 0,
    };
    let mut next = if post || before == "resend" {
        "uncertain"
    } else {
        before
    };
    let mut next_failures = failures + 1;
    let mut failure_code: Option<&str> = f.get("failure_code");
    match e {
        Error::Http {
            problem: Some(Problem::Gone),
            ..
        } => return fail(c, id, "conflict", EXPIRED).await,
        Error::Http {
            problem: Some(Problem::IdConflict),
            ..
        } => {
            return fail(c, id, "conflict", CONFLICT).await;
        }
        // Any other 409 on a lookup (including an empty or unparsable body) is
        // no evidence about the task and is retried like a transport error.
        Error::Http {
            problem: Some(Problem::NotFound),
            ..
        } if !post => {
            if before == "poll" {
                // A confirmed task cannot be resubmitted.
                return fail(c, id, "conflict", EXPIRED).await;
            }
            if before == "pending" {
                // Only explicit refusals so far. The probe is complete.
                next_failures = 0;
            } else if expired {
                // The Factory's clock may still admit the upload that was
                // already sent, and only its final parent check is binding.
                // The parent's tombstone makes that check fail from then on,
                // so a lookup that started after the acknowledged DELETE can
                // end the uncertainty. Schedule deletion only after a full
                // reuse window has elapsed locally too. Keep the slot until
                // we have both the acknowledgement and a fresh lookup.
                if f.get::<bool, _>("parent_fenced") {
                    return fail(c, id, "conflict", EXPIRED).await;
                }
                sqlx::query(
                    "UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=?1 AND phase='reusable'
                     AND reclaim_after_ms<=?2 AND task_id=(SELECT retry_of FROM tts_factory_attempts WHERE job_id=?1 AND current=1)",
                )
                .bind(id)
                .bind(now_ms())
                .execute(&mut *c)
                .await?;
            } else if sends < MAX_SENDS && failure_code.is_none() {
                next = "resend";
            }
            // A negative GET never clears uncertainty for an ordinary job.
            // After the send limit keep querying, including through pauses.
        }
        Error::Connect if post && before == "pending" => {
            // Count the attempt even while offline. A resend still has an
            // earlier unresolved upload and must go back to same-key GETs.
            if sends >= MAX_SENDS {
                return fail(c, id, "rejected", UNAVAILABLE).await;
            }
            next = "pending";
            next_failures = 0;
        }
        _ if post => {
            let invalid_section = matches!(
                &e,
                Error::Http {
                    problem: Some(Problem::InvalidSection),
                    ..
                }
            );
            let refusal_reason = if invalid_section {
                INVALID_SECTION
            } else {
                UNAVAILABLE
            };
            match refusal(&e, f.get::<Option<&str>, _>("retry_of").is_some()) {
                Some(Refusal::Retry) if before == "pending" && sends < MAX_SENDS => {
                    next = "pending";
                }
                Some(_) if before == "pending" => {
                    return fail(c, id, "rejected", refusal_reason).await;
                }
                Some(Refusal::Final) => {
                    // Only this resend was refused. Even retry_unavailable
                    // can race the earlier submission's commit. Stop POSTs
                    // but retain the slot and reconcile that original key.
                    failure_code = Some(refusal_reason.0);
                }
                _ => {}
            }
        }
        _ => {}
    }
    sqlx::query("UPDATE tts_factory_attempts SET phase=?,failures=?,failure_code=? WHERE job_id=? AND current=1")
        .bind(next).bind(next_failures).bind(failure_code).bind(id).execute(&mut *c).await?;
    release(c, id, Some(backoff(failures.max(sends - 1), minimum))).await
}
