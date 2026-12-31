//! 任务间互斥只依靠数据库租约，各进程有独立的工作槽。
pub(in crate::tts) mod automatic;
pub(crate) mod claim;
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
    pub claim_gate: Option<Arc<TestGate>>,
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
        // 每次 arm 只拦住一个调用，避免额外的唤醒许可让下一轮直接通过。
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
            claim_gate: None,
            #[cfg(test)]
            available_override: None,
        }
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
                    match w.claim_with_wait().await {
                        Ok((Some(id), _)) => {
                            if w.execute(&id).await.is_err() {
                                eprintln!("TTS execution interrupted; lease recovery pending");
                            }
                        }
                        Ok((None, wait)) => tokio::time::sleep(wait).await,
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
