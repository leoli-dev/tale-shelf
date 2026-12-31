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
use crate::{
    files::Files,
    worker_ops::{is_shutdown_error, log_error, log_shutdown_count, log_task_exit, Shutdown},
};
use sqlx::{Row, SqlitePool};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
const DEFAULT_SHUTDOWN_GRACE: Duration = Duration::from_secs(10);
const DEFAULT_SHUTDOWN_ABORT_DRAIN: Duration = Duration::from_secs(3);
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type ExtraTask = (
    &'static str,
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RunOutcome {
    pub(crate) clean: bool,
    pub(crate) abnormal_exit: bool,
}
impl RunOutcome {
    pub(crate) fn exit_success(self) -> bool {
        self.clean && !self.abnormal_exit
    }
}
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
    pub claim_before_write_gate: Option<Arc<TestGate>>,
    #[cfg(test)]
    pub claim_before_commit_gate: Option<Arc<TestGate>>,
    #[cfg(test)]
    pub available_override: Option<Arc<std::sync::atomic::AtomicU64>>,
    #[cfg(test)]
    pub shutdown_grace: Duration,
    #[cfg(test)]
    pub shutdown_abort_drain: Duration,
    #[cfg(test)]
    pub backup_root: Option<PathBuf>,
    #[cfg(test)]
    pub heartbeat_path: Option<PathBuf>,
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
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while !*done {
                let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                else {
                    break;
                };
                let (guard, timeout) = self.cv.wait_timeout(done, remaining).unwrap();
                done = guard;
                if timeout.timed_out() {
                    break;
                }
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
            claim_before_write_gate: None,
            #[cfg(test)]
            claim_before_commit_gate: None,
            #[cfg(test)]
            available_override: None,
            #[cfg(test)]
            shutdown_grace: DEFAULT_SHUTDOWN_GRACE,
            #[cfg(test)]
            shutdown_abort_drain: DEFAULT_SHUTDOWN_ABORT_DRAIN,
            #[cfg(test)]
            backup_root: None,
            #[cfg(test)]
            heartbeat_path: None,
        }
    }
    pub async fn execute(&self, id: &str) -> Result<()> {
        self.execute_until(id, &Shutdown::never()).await
    }
    pub(crate) async fn execute_until(&self, id: &str, shutdown: &Shutdown) -> Result<()> {
        #[cfg(test)]
        let heartbeat_interval = self.heartbeat_interval;
        #[cfg(not(test))]
        let heartbeat_interval = Duration::from_secs(15);
        let heartbeat = async {
            loop {
                if shutdown.sleep(heartbeat_interval).await {
                    // Stop extending the 60s lease during shutdown without
                    // prematurely cancelling in-flight wind-down work.
                    std::future::pending::<()>().await;
                }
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
        let _ = self.run_until(slots, Shutdown::never()).await;
    }
    pub(crate) async fn run_until(self, slots: usize, shutdown: Shutdown) -> RunOutcome {
        self.run_with_extra(slots, shutdown, None).await
    }
    #[cfg(test)]
    pub(crate) async fn run_until_with_test_task<F>(
        self,
        slots: usize,
        shutdown: Shutdown,
        name: &'static str,
        task: F,
    ) -> RunOutcome
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.run_with_extra(slots, shutdown, Some((name, Box::pin(task))))
            .await
    }
    async fn run_with_extra(
        self,
        slots: usize,
        shutdown: Shutdown,
        extra: Option<ExtraTask>,
    ) -> RunOutcome {
        #[cfg(test)]
        let (shutdown_grace, shutdown_abort_drain, backup_root, heartbeat_path) = (
            self.shutdown_grace,
            self.shutdown_abort_drain,
            self.backup_root.clone().unwrap_or_else(crate::backup::root),
            self.heartbeat_path
                .clone()
                .unwrap_or_else(|| PathBuf::from(crate::worker_ops::WORKER_HEARTBEAT_PATH)),
        );
        #[cfg(not(test))]
        let (shutdown_grace, shutdown_abort_drain, backup_root, heartbeat_path) = (
            DEFAULT_SHUTDOWN_GRACE,
            DEFAULT_SHUTDOWN_ABORT_DRAIN,
            crate::backup::root(),
            PathBuf::from(crate::worker_ops::WORKER_HEARTBEAT_PATH),
        );

        let (stop_controller, effective_shutdown) = Shutdown::channel();
        let heartbeat_writer = crate::worker_ops::HeartbeatWriter::new();
        let mut tasks = tokio::task::JoinSet::new();
        let mut names: HashMap<tokio::task::Id, (&'static str, Option<usize>)> = HashMap::new();
        if let Some((name, fut)) = extra {
            let handle = tasks.spawn(fut);
            names.insert(handle.id(), (name, None));
        }
        let handle = tasks.spawn(crate::backup::run(
            self.pool.clone(),
            self.files.clone(),
            backup_root,
            effective_shutdown.clone(),
        ));
        names.insert(handle.id(), ("backup", None));
        let handle = tasks.spawn(
            crate::audio::alignment::Worker {
                pool: self.pool.clone(),
                files: self.files.clone(),
                #[cfg(test)]
                fail_marker_sync: false,
            }
            .run_until(effective_shutdown.clone()),
        );
        names.insert(handle.id(), ("alignment", None));
        for slot in 0..slots {
            let mut w = self.clone();
            w.id = format!("{}:{}", self.id, uuid::Uuid::new_v4());
            let slot_shutdown = effective_shutdown.clone();
            let handle = tasks.spawn(async move {
                loop {
                    if slot_shutdown.is_triggered() {
                        break;
                    }
                    match w.claim_with_wait_until(&slot_shutdown).await {
                        Ok((Some(id), _)) => {
                            if slot_shutdown.is_triggered() {
                                break;
                            }
                            if let Err(err) = w.execute_until(&id, &slot_shutdown).await {
                                if !is_shutdown_error(err.as_ref()) {
                                    log_error("tts_execute", Some(&id), err.as_ref());
                                }
                            }
                        }
                        Ok((None, wait)) => {
                            if slot_shutdown.sleep(wait).await {
                                break;
                            }
                        }
                        Err(err) if is_shutdown_error(err.as_ref()) => break,
                        Err(err) => {
                            log_error("tts_claim", None, err.as_ref());
                            if slot_shutdown.sleep(Duration::from_secs(2)).await {
                                break;
                            }
                        }
                    }
                }
            });
            names.insert(handle.id(), ("tts_slot", Some(slot)));
        }
        let w = self.clone();
        let fc_shutdown = effective_shutdown.clone();
        let handle = tasks.spawn(async move {
            loop {
                if fc_shutdown.is_triggered() {
                    break;
                }
                if let Err(err) = w.factory_cleanup().await {
                    if !is_shutdown_error(err.as_ref()) {
                        log_error("factory_cleanup", None, err.as_ref());
                    }
                }
                if fc_shutdown.sleep(Duration::from_secs(3)).await {
                    break;
                }
            }
        });
        names.insert(handle.id(), ("factory_cleanup", None));
        let w = self.clone();
        let recover_shutdown = effective_shutdown.clone();
        let handle = tasks.spawn(async move {
            loop {
                if recover_shutdown.is_triggered() {
                    break;
                }
                if let Err(err) = w.recover_until(&recover_shutdown).await {
                    if !is_shutdown_error(err.as_ref()) {
                        log_error("tts_recover", None, err.as_ref());
                    }
                }
                if recover_shutdown.sleep(Duration::from_secs(15)).await {
                    break;
                }
            }
        });
        names.insert(handle.id(), ("tts_recover", None));
        let hb_path = heartbeat_path.clone();
        let hb_shutdown = effective_shutdown.clone();
        let hb_writer = heartbeat_writer.clone();
        let handle = tasks.spawn(async move {
            loop {
                if hb_shutdown.is_triggered() {
                    break;
                }
                hb_writer.touch(&hb_path);
                if hb_shutdown.sleep(Duration::from_secs(5)).await {
                    break;
                }
            }
        });
        names.insert(handle.id(), ("heartbeat", None));
        let w = self.clone();
        let health_shutdown = effective_shutdown.clone();
        let handle = tasks.spawn(async move {
            loop {
                if health_shutdown.is_triggered() {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = health_shutdown.cancelled() => break,
                    res = w.health() => {
                        if let Err(err) = res {
                            if !is_shutdown_error(err.as_ref()) {
                                log_error("tts_health", None, err.as_ref());
                            }
                        }
                    }
                }
                if health_shutdown.sleep(Duration::from_secs(60)).await {
                    break;
                }
            }
        });
        names.insert(handle.id(), ("tts_health", None));
        let cleanup_shutdown = effective_shutdown.clone();
        let cleanup_hb_path = heartbeat_path.clone();
        let cleanup_hb_writer = heartbeat_writer;
        let handle = tasks.spawn(async move {
            loop {
                if cleanup_shutdown.is_triggered() {
                    break;
                }
                if let Err(err) = self.cleanup_until(&cleanup_shutdown).await {
                    if !is_shutdown_error(err.as_ref()) {
                        log_error("tts_cleanup", None, err.as_ref());
                    }
                }
                if cleanup_shutdown.is_triggered() {
                    break;
                }
                cleanup_hb_writer.touch(&cleanup_hb_path);
                if cleanup_shutdown.sleep(Duration::from_secs(30)).await {
                    break;
                }
            }
        });
        names.insert(handle.id(), ("tts_cleanup", None));

        let mut abnormal_exit = false;
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => {
                stop_controller.trigger();
            }
            joined = tasks.join_next_with_id() => {
                match joined {
                    Some(res) => {
                        // 正常停机信号尚未触发前，所有后台子任务均为常驻循环；
                        // 任一子任务提前退出或 panic 均视为致命异常，立即停止新领取、
                        // 停写并移除心跳，进入受控排空并返回非零退出状态。
                        record_task_exit(&mut names, res, false);
                        abnormal_exit = true;
                        stop_controller.trigger();
                        crate::worker_ops::remove_own_heartbeat(&heartbeat_path);
                    }
                    None => {
                        return RunOutcome {
                            clean: true,
                            abnormal_exit,
                        };
                    }
                }
            }
        }

        let deadline = tokio::time::Instant::now() + shutdown_grace;
        let mut clean = true;
        while !tasks.is_empty() {
            match tokio::time::timeout_at(deadline, tasks.join_next_with_id()).await {
                Ok(Some(res)) => {
                    if matches!(&res, Err(err) if err.is_panic()) {
                        abnormal_exit = true;
                    }
                    record_task_exit(&mut names, res, true);
                }
                Ok(None) => break,
                Err(_) => {
                    log_shutdown_count("worker_shutdown_grace_elapsed", tasks.len());
                    tasks.abort_all();
                    let abort_deadline = tokio::time::Instant::now() + shutdown_abort_drain;
                    while !tasks.is_empty() {
                        match tokio::time::timeout_at(abort_deadline, tasks.join_next_with_id())
                            .await
                        {
                            Ok(Some(res)) => {
                                if matches!(&res, Err(err) if err.is_panic()) {
                                    abnormal_exit = true;
                                }
                                record_task_exit(&mut names, res, true);
                            }
                            Ok(None) => break,
                            Err(_) => {
                                clean = false;
                                break;
                            }
                        }
                    }
                    break;
                }
            }
        }
        crate::worker_ops::remove_own_heartbeat(&heartbeat_path);
        log_shutdown_count("worker_shutdown_complete", tasks.len());
        crate::worker_ops::flush_worker_logs();
        RunOutcome {
            clean,
            abnormal_exit,
        }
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

fn record_task_exit(
    names: &mut HashMap<tokio::task::Id, (&'static str, Option<usize>)>,
    res: std::result::Result<(tokio::task::Id, ()), tokio::task::JoinError>,
    shutting_down: bool,
) {
    match res {
        Ok((id, ())) => {
            let (task, slot) = names.remove(&id).unwrap_or(("unknown", None));
            let reason = if shutting_down {
                "shutdown"
            } else {
                "unexpected_exit"
            };
            log_task_exit(task, slot, reason);
        }
        Err(join_err) => {
            let (task, slot) = names.remove(&join_err.id()).unwrap_or(("unknown", None));
            let reason = if join_err.is_panic() {
                "panic"
            } else if join_err.is_cancelled() {
                "cancelled"
            } else {
                "join_error"
            };
            log_task_exit(task, slot, reason);
        }
    }
}
