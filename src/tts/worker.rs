//! 任务间互斥只依靠数据库租约，各进程有独立的工作槽。
pub(in crate::tts) mod automatic;
mod execute;
mod factory_jobs;
mod factory_publish;
mod local;
mod maintenance;
mod media;
mod pipeline;
mod publication;
pub(crate) mod quality;
mod qwen;
mod recovery;
pub(crate) mod reference;
use super::*;
use crate::files::Files;
use sqlx::{Row, SqlitePool};
use std::{sync::Arc, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
// Linux ENOSPC/EDQUOT and SQLite SQLITE_FULL. A failed write can
// follow a paid send. Keep the ledger intact for explicit recovery.
fn storage_full(err: &(dyn std::error::Error + 'static)) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|e| matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)))
        || matches!(err.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::Database(db)) if db.code().as_deref()==Some("13"))
}

#[derive(Clone)]
pub struct Worker {
    pub pool: SqlitePool,
    pub files: Arc<Files>,
    pub id: String,
    pub fake_enabled: bool,
    pub(in crate::tts) factory_keyring: Option<std::path::PathBuf>,
    pub(in crate::tts) factory_http_hosts: String,
    pipeline: pipeline::Pipeline,
    #[cfg(test)]
    pub publication_checkpoints: Option<Arc<PublicationCheckpoints>>,
    #[cfg(test)]
    pub heartbeat_interval: Duration,
    #[cfg(test)]
    pub boundary_gate: Option<Arc<TestGate>>,
    #[cfg(test)]
    pub copy_gate: Option<Arc<TestGate>>,
    #[cfg(test)]
    pub verify_gate: Option<Arc<TestGate>>,
    #[cfg(test)]
    pub stage_gate: Option<Arc<TestGate>>,
    #[cfg(test)]
    pub available_override: Option<Arc<std::sync::atomic::AtomicU64>>,
}
#[cfg(test)]
#[derive(Default)]
pub struct PublicationCheckpoints {
    pub before: tokio::sync::Notify,
    pub enter: tokio::sync::Notify,
    pub locked: tokio::sync::Notify,
    pub apply: tokio::sync::Notify,
}
#[cfg(test)]
#[derive(Default)]
pub struct TestGate {
    armed: std::sync::atomic::AtomicBool,
    entered: tokio::sync::Notify,
    released: std::sync::Mutex<bool>,
    cv: std::sync::Condvar,
    async_release: tokio::sync::Notify,
}
#[cfg(test)]
impl TestGate {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn arm(&self) {
        self.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub async fn entered(&self) {
        self.entered.notified().await;
    }
    pub async fn pause_async(&self) {
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.entered.notify_one();
            self.async_release.notified().await;
        }
    }
    pub fn pause_blocking(&self) {
        if self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.entered.notify_one();
            let mut done = self.released.lock().unwrap();
            while !*done {
                done = self.cv.wait(done).unwrap();
            }
        }
    }
    pub fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.cv.notify_all();
        self.async_release.notify_waiters();
        self.async_release.notify_one();
    }
}
impl Worker {
    pub fn new(pool: SqlitePool, files: Arc<Files>) -> Self {
        Self {
            pool,
            pipeline: pipeline::Pipeline::from_env(),
            files,
            id: uuid::Uuid::new_v4().to_string(),
            fake_enabled: std::env::var("TALESHELF_ENABLE_FAKE_TTS").as_deref() == Ok("1"),
            factory_keyring: std::env::var_os("TALESHELF_MASTER_KEYRING_PATH").map(Into::into),
            factory_http_hosts: std::env::var("TALESHELF_TTS_ALLOW_HTTP_HOSTS").unwrap_or_default(),
            #[cfg(test)]
            publication_checkpoints: None,
            #[cfg(test)]
            heartbeat_interval: Duration::from_secs(15),
            #[cfg(test)]
            boundary_gate: None,
            #[cfg(test)]
            copy_gate: None,
            #[cfg(test)]
            verify_gate: None,
            #[cfg(test)]
            stage_gate: None,
            #[cfg(test)]
            available_override: None,
        }
    }
    pub async fn claim(&self) -> Result<Option<String>> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let now = crate::auth::now_ms();
        // The remote slot outlives an individual HTTP request (and a pause).
        // A ready resource owns no GPU slot and awaits the publisher.
        let id:Option<String>=sqlx::query_scalar("SELECT j.id FROM tts_slots j
            LEFT JOIN tts_providers p ON p.id=j.slot LEFT JOIN user_queue_state u ON u.user_id=j.owner_id
            WHERE NOT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=j.id AND (batch_hold OR inflight IS NOT NULL OR j.error_code='QUALITY_UNCERTAIN'))
            AND (j.batch_id IS NULL OR NOT EXISTS(SELECT 1 FROM tts_batches b WHERE b.id=j.batch_id AND b.pending_control IN ('cancel','pause')))
            AND ((p.enabled=1 AND p.health_status IN ('ok','unknown')) OR j.slot IS NULL)
            AND (
                (
                    coalesce(p.kind,'')!='factory'
                    AND (j.status='queued' OR (j.status='retry_wait' AND j.next_attempt_at_ms<=?))
                    AND (j.kind='demo' OR coalesce(u.paused,0)=0)
                    AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms<=?)
                    AND (SELECT count(*) FROM tts_slots r WHERE r.slot IS j.slot AND r.status='running')<coalesce(p.max_concurrency,1)
                )
                OR (
                    p.kind='factory'
                    AND (
                        (
                            EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=j.id AND a.current=1
                                AND a.phase='ready' AND a.failure_code IS NULL
                                AND a.resource_id IS NOT NULL AND a.request_sha256 IS NOT NULL)
                            AND j.status IN ('queued','retry_wait') AND j.control IS NULL
                            AND coalesce(u.paused,0)=0
                            AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms<=?)
                        )
                        OR (
                            -- Only work that may occupy a remote Factory slot is
                            -- fenced by its outstanding cleanup. A ready local
                            -- publication owns no GPU slot.
                            NOT EXISTS(SELECT 1 FROM tts_factory_deletions d WHERE d.provider_id=p.id AND d.holds_slot)
                            AND EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=j.id AND a.current=1
                                AND a.phase IN ('pending','uncertain','resend','poll'))
                            AND (
                                (j.status IN ('queued','retry_wait','paused')
                                    AND EXISTS(SELECT 1 FROM tts_factory_live a WHERE a.job_id=j.id
                                        AND a.phase IN ('uncertain','resend','poll'))
                                    AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms<=?))
                                OR (j.status IN ('queued','retry_wait') AND coalesce(u.paused,0)=0
                                    AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms<=?))
                            )
                            AND NOT EXISTS(SELECT 1 FROM tts_factory_live f WHERE f.provider_id=p.id AND f.job_id!=j.id
                                AND f.phase IN ('uncertain','resend','poll'))
                            AND (SELECT count(*) FROM tts_jobs r
                                 LEFT JOIN tts_factory_attempts ra ON ra.job_id=r.id AND ra.current=1
                                 WHERE r.provider_id=p.id AND r.status='running'
                                   AND coalesce(ra.phase,'')!='ready')<coalesce(p.max_concurrency,1)
                        )
                    )
                )
            )
            ORDER BY j.priority DESC,
                (CASE WHEN EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=j.id AND a.current=1
                    AND a.phase='ready' AND a.failure_code IS NULL AND a.resource_id IS NOT NULL
                    AND a.request_sha256 IS NOT NULL) THEN 1 ELSE 0 END),
                (SELECT count(*) FROM tts_jobs r2 WHERE r2.owner_id=j.owner_id AND r2.status='running'),
                j.queue_rank,j.created_at_ms,j.id LIMIT 1").bind(now).bind(now).bind(now).bind(now).bind(now).fetch_optional(&mut *tx).await?;
        if let Some(id) = &id {
            // Keep pause intent through a read-only lease, including crash recovery.
            sqlx::query("UPDATE tts_jobs SET status='running',control=CASE WHEN status='paused' THEN 'pause' END,
                lease_owner=?,lease_expires_at_ms=?,started_at_ms=coalesce(started_at_ms,?),updated_at_ms=?
                WHERE id=? AND status IN ('queued','retry_wait','paused')").bind(&self.id).bind(now+60_000).bind(now).bind(now).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(id)
    }
    pub async fn execute(&self, id: &str) -> Result<()> {
        #[cfg(test)]
        let heartbeat_interval = self.heartbeat_interval;
        #[cfg(not(test))]
        let heartbeat_interval = Duration::from_secs(15);
        let heartbeat = async {
            loop {
                tokio::time::sleep(heartbeat_interval).await;
                let now = crate::auth::now_ms();
                let n=sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=?,updated_at_ms=? WHERE id=? AND status='running' AND lease_owner=? AND lease_expires_at_ms>CAST(unixepoch('subsec')*1000 AS INTEGER)").bind(now+60_000).bind(now).bind(id).bind(&self.id).execute(&self.pool).await?;
                if n.rows_affected() == 0 {
                    return Ok::<(), sqlx::Error>(());
                }
            }
        };
        tokio::pin!(heartbeat);
        // Keep the whole synthesis/quality state machine out of the caller's
        // stack frame, including when this worker is itself inside a select.
        let work = Box::pin(self.execute_inner(id));
        let result = tokio::select! {r=work=>r,r=&mut heartbeat=>{r?;Ok(())}};
        match result {
            Err(err) if storage_full(err.as_ref()) => self.hold_media(id).await,
            other => other,
        }
    }
    pub async fn run(self, slots: usize) {
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(crate::backup::run(self.pool.clone(), self.files.clone()));
        tasks.spawn(
            crate::audio::alignment::Worker {
                pool: self.pool.clone(),
                files: self.files.clone(),
                #[cfg(test)]
                fail_marker_sync: false,
            }
            .run(),
        );
        for _ in 0..slots {
            let mut w = self.clone();
            w.id = format!("{}:{}", self.id, uuid::Uuid::new_v4());
            tasks.spawn(async move {
                loop {
                    match w.claim().await {
                        Ok(Some(id)) => {
                            if w.execute(&id).await.is_err() {
                                eprintln!("TTS execution interrupted; lease recovery pending");
                            }
                        }
                        Ok(None) => tokio::time::sleep(Duration::from_secs(2)).await,
                        Err(_) => {
                            eprintln!("TTS claim failed");
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
            });
        }
        let w = self.clone();
        tasks.spawn(async move {
            loop {
                if w.factory_cleanup().await.is_err() {
                    eprintln!("Factory cleanup deferred");
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        let w = self.clone();
        tasks.spawn(async move {
            loop {
                if w.recover().await.is_err() {
                    eprintln!("TTS recovery failed");
                }
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        });
        tasks.spawn(async {
            loop {
                let _ = std::fs::write(
                    "/tmp/taleshelf-worker-heartbeat",
                    std::process::id().to_string(),
                );
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        let w = self.clone();
        tasks.spawn(async move {
            loop {
                if w.health().await.is_err() {
                    eprintln!("TTS health check failed");
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
        tasks.spawn(async move {
            loop {
                if self.cleanup().await.is_err() {
                    eprintln!("TTS cleanup failed");
                }
                let _ = std::fs::write(
                    "/tmp/taleshelf-worker-heartbeat",
                    std::process::id().to_string(),
                );
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
        while tasks.join_next().await.is_some() {}
    }
    // Called inside the same writer transaction as every publication or chunk mutation.
    async fn owned(
        &self,
        c: &mut sqlx::SqliteConnection,
        id: &str,
    ) -> Result<Option<sqlx::sqlite::SqliteRow>> {
        // A control can commit its first page after this lease was claimed.
        // Every dispatch, response and publication observes that intent in
        // its own transaction, even before the cursor reaches this job.
        Ok(sqlx::query(
            "SELECT j.*,coalesce(u.paused,0) AS user_paused,
                    CASE WHEN j.control='cancel' OR b.pending_control='cancel' THEN 'cancel'
                         WHEN b.pending_control='pause' THEN 'pause'
                         ELSE j.control END AS effective_control
             FROM tts_jobs j LEFT JOIN user_queue_state u ON u.user_id=j.owner_id
             LEFT JOIN tts_batches b ON b.id=j.batch_id
             WHERE j.id=? AND j.status='running' AND j.lease_owner=?
               AND j.lease_expires_at_ms>CAST(unixepoch('subsec')*1000 AS INTEGER)",
        )
        .bind(id)
        .bind(&self.id)
        .fetch_optional(c)
        .await?)
    }
    async fn boundary(&self, id: &str) -> Result<bool> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let proceed = self.boundary_in(&mut tx, id).await?;
        tx.commit().await?;
        Ok(proceed)
    }
    // A caller publishing a final rendition must keep this writer transaction
    // through publication; a resume cannot clear a pause between check/apply.
    async fn boundary_in(&self, c: &mut sqlx::SqliteConnection, id: &str) -> Result<bool> {
        let Some(j) = self.owned(c, id).await? else {
            return Ok(false);
        };
        let control = j.get::<Option<&str>, _>("effective_control");
        let status = match control {
            Some("cancel") => Some("canceled"),
            Some("pause") => Some("paused"),
            _ if j.get::<bool, _>("user_paused") && j.get::<&str, _>("kind") != "demo" => {
                Some("queued")
            }
            _ => None,
        };
        if let Some(status) = status {
            sqlx::query("UPDATE tts_jobs SET status=?,control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,finished_at_ms=CASE WHEN ?='canceled' THEN ? ELSE NULL END,updated_at_ms=? WHERE id=?").bind(status).bind(status).bind(crate::auth::now_ms()).bind(crate::auth::now_ms()).bind(id).execute(&mut *c).await?;
            if status == "canceled" {
                sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?")
                    .bind(id)
                    .execute(&mut *c)
                    .await?;
                sqlx::query("UPDATE tts_jobs SET chunks_total=0,chunks_done=0,chars_total=0,chars_done=0 WHERE id=?").bind(id).execute(&mut *c).await?;
            }
        }
        Ok(status.is_none())
    }
}
