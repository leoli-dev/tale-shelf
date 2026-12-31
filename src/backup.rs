//! 可移植快照。API 和后台任务跨进程共享媒体文件锁。创建快照时独占，执行物理清理时共享。
mod routes;
#[cfg(test)]
mod tests;
use crate::worker_ops::{
    begin_immediate_cancellable, is_shutdown_error, is_transient_sqlite_lock, log_error, log_event,
    shutdown_io_error, Shutdown, ShutdownInterrupted, WorkerOpError,
};
use fs2::FileExt;
pub(crate) use routes::routes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const FORMAT: &str = "taleshelf-backup-v2";
const MANIFEST_LIMIT: usize = 16 * 1024 * 1024;
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    rel_path: String,
    byte_size: u64,
    sha256: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    created_at_ms: i64,
    app_version: String,
    schema_version: i64,
    counts: BTreeMap<String, i64>,
    files: Vec<Entry>,
}
pub(crate) fn root() -> PathBuf {
    std::env::var_os("TALESHELF_BACKUP_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/data/backups".into())
}
fn safe(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', '\0'])
        && !path
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}
fn media_path(path: &str) -> bool {
    safe(path)
        && !path.contains("..")
        && (path.starts_with("covers/")
            || path.starts_with("reference_voices/")
            || (path.starts_with("audio/") && !path.starts_with("audio/tmp-jobs/")))
}
fn regular(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(WorkerOpError::ExpectedRegularFile.into());
    }
    Ok(f)
}
struct CancelReader<'a, R> {
    inner: R,
    shutdown: &'a Shutdown,
    #[cfg(test)]
    after_read_gate: Option<&'a Arc<crate::tts::worker::TestGate>>,
    #[cfg(test)]
    reads_after_shutdown: Option<&'a Arc<std::sync::atomic::AtomicUsize>>,
}
impl<'a, R> CancelReader<'a, R> {
    fn new(inner: R, shutdown: &'a Shutdown) -> Self {
        Self {
            inner,
            shutdown,
            #[cfg(test)]
            after_read_gate: None,
            #[cfg(test)]
            reads_after_shutdown: None,
        }
    }
    #[cfg(test)]
    fn with_hooks(
        inner: R,
        shutdown: &'a Shutdown,
        after_read_gate: Option<&'a Arc<crate::tts::worker::TestGate>>,
        reads_after_shutdown: Option<&'a Arc<std::sync::atomic::AtomicUsize>>,
    ) -> Self {
        Self {
            inner,
            shutdown,
            after_read_gate,
            reads_after_shutdown,
        }
    }
}
impl<R: Read> Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.shutdown.is_triggered() {
            #[cfg(test)]
            if let Some(counter) = self.reads_after_shutdown {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            return Err(shutdown_io_error());
        }
        let n = self.inner.read(buf)?;
        #[cfg(test)]
        if n > 0 {
            if let Some(gate) = self.after_read_gate {
                gate.pause_blocking();
            }
        }
        Ok(n)
    }
}
fn check_shutdown(shutdown: &Shutdown) -> Result<()> {
    if shutdown.is_triggered() {
        return Err(ShutdownInterrupted.into());
    }
    Ok(())
}
fn copy_cancellable(
    input: &mut impl Read,
    output: &mut impl Write,
    shutdown: &Shutdown,
    #[cfg(test)] during_copy: Option<&Arc<crate::tts::worker::TestGate>>,
) -> Result<()> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        check_shutdown(shutdown)?;
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        #[cfg(test)]
        if let Some(gate) = during_copy {
            gate.pause_blocking();
        }
        check_shutdown(shutdown)?;
        output.write_all(&buf[..n])?;
    }
    Ok(())
}
fn digest(mut file: impl Read) -> Result<(u64, String)> {
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buf = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, format!("{:x}", hash.finalize())))
}
async fn counts(pool: &SqlitePool) -> Result<BTreeMap<String, i64>> {
    let mut result = BTreeMap::new();
    for (key, table) in [
        ("users", "users"),
        ("books", "books"),
        ("chapters", "chapters"),
        ("sections", "sections"),
        ("revisions", "section_revisions"),
        ("renditions", "audio_renditions"),
    ] {
        result.insert(
            key.into(),
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(pool)
                .await?,
        );
    }
    // Old archives predate the reference voice table; only count it when the
    // snapshot database actually has it so old manifests stay comparable.
    let has_reference_voices: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reference_voices')",
    )
    .fetch_one(pool)
    .await?;
    if has_reference_voices {
        result.insert(
            "reference_voices".into(),
            sqlx::query_scalar("SELECT count(*) FROM reference_voices")
                .fetch_one(pool)
                .await?,
        );
    }
    let has_factory_reports: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='tts_factory_reports')",
    )
    .fetch_one(pool)
    .await?;
    if has_factory_reports {
        result.insert(
            "factory_reports".into(),
            sqlx::query_scalar("SELECT count(*) FROM tts_factory_reports")
                .fetch_one(pool)
                .await?,
        );
    }
    Ok(result)
}
async fn references(pool: &SqlitePool) -> Result<BTreeSet<String>> {
    let mut refs: Vec<String> = sqlx::query_scalar("SELECT cover_path FROM books WHERE cover_path IS NOT NULL UNION SELECT file_path FROM audio_renditions").fetch_all(pool).await?;
    // Old backups are validated before migration and do not have this table.
    let has_reference_voices: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reference_voices')",
    )
    .fetch_one(pool)
    .await?;
    if has_reference_voices {
        let paths: Vec<String> = sqlx::query_scalar("SELECT file_path FROM reference_voices")
            .fetch_all(pool)
            .await?;
        refs.extend(paths);
    }
    for p in &refs {
        if !media_path(p) {
            return Err(WorkerOpError::InvalidSnapshotMediaPath.into());
        }
    }
    let mut refs: BTreeSet<_> = refs.into_iter().collect();
    // Old backups are validated before migration and do not have this table.
    let has_alignments: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='rendition_alignments')").fetch_one(pool).await?;
    if has_alignments {
        let paths:Vec<String>=sqlx::query_scalar("SELECT a.file_path FROM audio_renditions a JOIN rendition_alignments r ON r.rendition_id=a.id WHERE r.artifacts_ready=1").fetch_all(pool).await?;
        for path in paths {
            for suffix in crate::audio::alignment::SUFFIXES {
                let artifact = format!("{path}{suffix}");
                if !media_path(&artifact) {
                    return Err(WorkerOpError::InvalidSnapshotArtifactPath.into());
                }
                refs.insert(artifact);
            }
        }
    }
    Ok(refs)
}
async fn ready_artifacts(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='rendition_alignments')",
    )
    .fetch_one(pool)
    .await?;
    if !exists {
        return Ok(vec![]);
    }
    Ok(sqlx::query_as("SELECT a.file_path,t.text FROM audio_renditions a JOIN rendition_alignments r ON r.rendition_id=a.id JOIN section_revisions t ON t.id=a.section_revision_id WHERE r.artifacts_ready=1").fetch_all(pool).await?)
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Scratch {
    fn create(path: PathBuf) -> Result<Self> {
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
fn sync_tree(path: &Path) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        }
    }
    sync_dir(path)
}
fn archive_name(id: &str, now: i64) -> String {
    let utc = chrono::DateTime::from_timestamp_millis(now)
        .expect("valid UTC timestamp")
        .format("%Y%m%dT%H%M%S%3fZ");
    format!("taleshelf-{utc}-{}.tar", &id[..8])
}
fn owned_name(name: &str) -> bool {
    safe(name)
        && !name.contains('/')
        && name.starts_with("taleshelf-")
        && name.ends_with(".tar")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}
pub(crate) fn archive_path(root: &Path, name: &str) -> Result<PathBuf> {
    if !owned_name(name) {
        return Err(WorkerOpError::InvalidBackupName.into());
    }
    Ok(root.join(name))
}
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct BackupHooks {
    pub before_media_lock: Option<Arc<tokio::sync::Notify>>,
    pub before_sqlite_lock: Option<Arc<tokio::sync::Notify>>,
    pub before_claim: Option<Arc<crate::tts::worker::TestGate>>,
    pub before_claim_commit: Option<Arc<crate::tts::worker::TestGate>>,
    pub after_claim: Option<Arc<crate::tts::worker::TestGate>>,
    pub during_copy: Option<Arc<crate::tts::worker::TestGate>>,
    pub during_tar: Option<Arc<crate::tts::worker::TestGate>>,
    pub tar_reads_after_shutdown: Option<Arc<std::sync::atomic::AtomicUsize>>,
    pub before_rename: Option<Arc<crate::tts::worker::TestGate>>,
}
#[allow(clippy::too_many_arguments)]
async fn build(
    pool: &SqlitePool,
    media: &crate::files::Files,
    root: &Path,
    id: &str,
    lease: &Arc<File>,
    guard: &Arc<File>,
    shutdown: &Shutdown,
    #[cfg(test)] hooks: &BackupHooks,
) -> Result<()> {
    check_shutdown(shutdown)?;
    let now = crate::auth::now_ms();
    let name = archive_name(id, now);
    // Persist ownership before any archive publication. Recovery never needs
    // to sweep unknown archives, including those preserved across restore.
    sqlx::query("UPDATE backups SET file_name=? WHERE id=? AND status='running'")
        .bind(&name)
        .bind(id)
        .execute(pool)
        .await?;
    check_shutdown(shutdown)?;
    let scratch_path = root.join("tmp").join(id);
    let create_path = scratch_path.clone();
    let lease_for_mkdir = Arc::clone(lease);
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let _lease = lease_for_mkdir;
        fs::create_dir_all(&create_path)
    })
    .await??;
    let scratch = Scratch(scratch_path);
    check_shutdown(shutdown)?;
    let snapshot = scratch.0.join("app.sqlite");
    sqlx::query("VACUUM INTO ?")
        .bind(
            snapshot
                .to_str()
                .ok_or(WorkerOpError::InvalidSnapshotPath)?,
        )
        .execute(pool)
        .await?;
    check_shutdown(shutdown)?;
    let snap = crate::db::open_checked(&snapshot).await?;
    let refs = references(&snap).await?;
    let mut validation = snap.begin().await?;
    for (path, text) in ready_artifacts(&snap).await? {
        check_shutdown(shutdown)?;
        let rendition: String =
            sqlx::query_scalar("SELECT id FROM audio_renditions WHERE file_path=?")
                .bind(&path)
                .fetch_one(&mut *validation)
                .await?;
        crate::audio::alignment::load_in(&mut validation, media, &rendition, &path, &text)
            .await
            .map_err(|err| {
                WorkerOpError::snapshot_missing(
                    format!(
                        "snapshot file missing or unsafe: {path} (inconsistent alignment generation)"
                    ),
                    "alignment_inconsistent",
                    err.as_ref(),
                )
            })?;
    }
    validation.commit().await?;
    let mut sizes: BTreeMap<String, i64> =
        sqlx::query_as("SELECT file_path,byte_size FROM audio_renditions")
            .fetch_all(&snap)
            .await?
            .into_iter()
            .collect();
    // The snapshot is always migrated at build time, so the table exists here.
    sizes.extend(
        sqlx::query_as("SELECT file_path,byte_size FROM reference_voices")
            .fetch_all(&snap)
            .await?,
    );
    let manifest = Manifest {
        format: FORMAT.into(),
        created_at_ms: now,
        app_version: env!("CARGO_PKG_VERSION").into(),
        schema_version: sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
            .fetch_one(&snap)
            .await?,
        counts: counts(&snap).await?,
        files: Vec::new(),
    };
    snap.close().await;
    check_shutdown(shutdown)?;
    // Move heavy file copy, hashing, tar assembly, sidecar and atomic rename
    // onto a pure blocking thread that never touches the Tokio runtime, while
    // keeping both the exclusive backup lease and media snapshot lock alive.
    let media_root = media.root_path().to_path_buf();
    let root_owned = root.to_path_buf();
    let name_for_block = name.clone();
    let lease_for_block = Arc::clone(lease);
    let guard_for_block = Arc::clone(guard);
    let shutdown_for_block = shutdown.clone();
    #[cfg(test)]
    let during_copy = hooks.during_copy.clone();
    #[cfg(test)]
    let during_tar = hooks.during_tar.clone();
    #[cfg(test)]
    let tar_reads_after_shutdown = hooks.tar_reads_after_shutdown.clone();
    #[cfg(test)]
    let before_rename = hooks.before_rename.clone();
    let (size, sha) = tokio::task::spawn_blocking(move || -> Result<(u64, String)> {
        let _lease = lease_for_block;
        let _guard = guard_for_block;
        let scratch = scratch;
        let mut manifest = manifest;
        // Hash the same copied bytes that enter the archive. Immutable publication
        // paths and the deletion guard preserve files referenced by the snapshot.
        for rel in std::iter::once("app.sqlite".to_string())
            .chain(refs.iter().map(|s| format!("media/{s}")))
        {
            check_shutdown(&shutdown_for_block)?;
            let source = if rel == "app.sqlite" {
                snapshot.clone()
            } else {
                crate::files::Files::resolve_in(&media_root, rel.strip_prefix("media/").unwrap())?
            };
            let target = scratch.0.join("payload").join(&rel);
            fs::create_dir_all(target.parent().unwrap())?;
            let mut input = regular(&source).map_err(|err| {
                WorkerOpError::snapshot_missing(
                    format!("snapshot file missing or unsafe: {rel}"),
                    "file_unavailable",
                    err.as_ref(),
                )
            })?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?;
            copy_cancellable(
                &mut input,
                &mut output,
                &shutdown_for_block,
                #[cfg(test)]
                during_copy.as_ref(),
            )?;
            output.sync_all()?;
            let (byte_size, sha256) =
                digest(CancelReader::new(regular(&target)?, &shutdown_for_block))?;
            if let Some(expected) = rel.strip_prefix("media/").and_then(|p| sizes.get(p)) {
                if byte_size != *expected as u64 {
                    return Err(WorkerOpError::SnapshotMissing {
                        user_message: format!(
                            "snapshot file missing or unsafe: {rel} (size mismatch)"
                        ),
                        detail: "size_mismatch",
                        io_kind: None,
                        errno: None,
                    }
                    .into());
                }
            }
            manifest.files.push(Entry {
                rel_path: rel,
                byte_size,
                sha256,
            });
        }
        check_shutdown(&shutdown_for_block)?;
        let temp = scratch.0.join("archive.tar");
        let mut tar = tar::Builder::new(File::create(&temp)?);
        let bytes = serde_json::to_vec(&manifest)?;
        if bytes.len() > MANIFEST_LIMIT {
            return Err(WorkerOpError::ManifestTooLarge.into());
        }
        let mut h = tar::Header::new_gnu();
        h.set_size(bytes.len() as u64);
        h.set_mode(0o600);
        h.set_cksum();
        tar.append_data(&mut h, "manifest.json", bytes.as_slice())?;
        for entry in &manifest.files {
            check_shutdown(&shutdown_for_block)?;
            let payload_path = scratch.0.join("payload").join(&entry.rel_path);
            let file = regular(&payload_path)?;
            let mut h = tar::Header::new_gnu();
            h.set_size(entry.byte_size);
            h.set_mode(0o600);
            h.set_cksum();
            #[cfg(test)]
            let reader = CancelReader::with_hooks(
                file,
                &shutdown_for_block,
                during_tar.as_ref(),
                tar_reads_after_shutdown.as_ref(),
            );
            #[cfg(not(test))]
            let reader = CancelReader::new(file, &shutdown_for_block);
            tar.append_data(&mut h, &entry.rel_path, reader)?;
        }
        let output = tar.into_inner()?;
        output.sync_all()?;
        drop(output);
        let (size, sha) = digest(CancelReader::new(regular(&temp)?, &shutdown_for_block))?;
        let sha_temp = scratch.0.join("archive.sha256");
        let mut sidecar = File::create(&sha_temp)?;
        writeln!(sidecar, "{sha}  {name_for_block}")?;
        sidecar.sync_all()?;
        #[cfg(test)]
        if let Some(gate) = &before_rename {
            gate.pause_blocking();
        }
        check_shutdown(&shutdown_for_block)?;
        fs::rename(&temp, root_owned.join(&name_for_block))?;
        fs::rename(
            sha_temp,
            root_owned.join(format!("{name_for_block}.sha256")),
        )?;
        sync_dir(&root_owned)?;
        Ok((size, sha))
    })
    .await??;
    sqlx::query("UPDATE backups SET status='ready',file_name=?,byte_size=?,sha256=?,finished_at_ms=?,error_message=NULL WHERE id=? AND status='running'").bind(name).bind(size as i64).bind(sha).bind(crate::auth::now_ms()).bind(id).execute(pool).await?;
    Ok(())
}
/// 文件系统租约不按时间过期，防止暂停的进程在租约转交后继续写入。崩溃会释放租约，
/// 恢复时将中断记录标为失败，只删除已知的临时目录。
#[cfg(test)]
pub(crate) async fn tick(
    pool: &SqlitePool,
    media: &crate::files::Files,
    root: &Path,
) -> Result<()> {
    tick_with_shutdown(pool, media, root, &Shutdown::never()).await
}
pub(crate) async fn tick_with_shutdown(
    pool: &SqlitePool,
    media: &crate::files::Files,
    root: &Path,
    shutdown: &Shutdown,
) -> Result<()> {
    #[cfg(test)]
    {
        tick_with_hooks(pool, media, root, shutdown, &BackupHooks::default()).await
    }
    #[cfg(not(test))]
    {
        tick_impl(pool, media, root, shutdown).await
    }
}
#[cfg(test)]
pub(crate) async fn tick_with_hooks(
    pool: &SqlitePool,
    media: &crate::files::Files,
    root: &Path,
    shutdown: &Shutdown,
    hooks: &BackupHooks,
) -> Result<()> {
    tick_impl(pool, media, root, shutdown, hooks).await
}
async fn tick_impl(
    pool: &SqlitePool,
    media: &crate::files::Files,
    root: &Path,
    shutdown: &Shutdown,
    #[cfg(test)] hooks: &BackupHooks,
) -> Result<()> {
    if shutdown.is_triggered() {
        return Ok(());
    }
    // The stable media directory lease is independent of archive setup. A
    // broken archive volume must not strand requests, or fence a live builder.
    let lease = match media.backup_worker_guard() {
        Ok(Some(lock)) => Arc::new(lock),
        Ok(None) => return Ok(()),
        Err(e) => {
            if let Err(fail_err) = fail_active(pool, false).await {
                log_error("backup_fail_active", None, fail_err.as_ref());
            }
            return Err(e.into());
        }
    };
    let result = tick_owned(
        pool,
        media,
        root,
        &lease,
        shutdown,
        #[cfg(test)]
        hooks,
    )
    .await;
    if let Err(err) = result {
        if is_shutdown_error(err.as_ref()) {
            return Ok(());
        }
        // Transient SQLITE_BUSY / SQLITE_LOCKED / pool contention must defer
        // rather than failing queued backups that never started.
        if !is_transient_sqlite_lock(err.as_ref()) {
            if let Err(fail_err) = fail_active(pool, true).await {
                log_error("backup_fail_active", None, fail_err.as_ref());
            }
        }
        return Err(err);
    }
    Ok(())
}
async fn fail_active(pool: &SqlitePool, owns_lease: bool) -> Result<()> {
    sqlx::query("UPDATE backups SET status='failed',error_message='备份初始化失败，请检查磁盘权限、空间与服务日志后重试',finished_at_ms=? WHERE status='queued' OR (status='running' AND ?)")
        .bind(crate::auth::now_ms()).bind(owns_lease).execute(pool).await?;
    Ok(())
}
async fn tick_owned(
    pool: &SqlitePool,
    media: &crate::files::Files,
    root: &Path,
    lease: &Arc<File>,
    shutdown: &Shutdown,
    #[cfg(test)] hooks: &BackupHooks,
) -> Result<()> {
    check_shutdown(shutdown)?;
    let root_create = root.to_path_buf();
    let lease_for_dir = Arc::clone(lease);
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let _lease = lease_for_dir;
        fs::create_dir_all(&root_create)
    })
    .await??;
    #[cfg(test)]
    if let Some(notify) = &hooks.before_media_lock {
        notify.notify_one();
    }
    let Some(guard) = media.snapshot_guard_until(shutdown).await? else {
        return Ok(());
    };
    let guard = Arc::new(guard);
    #[cfg(test)]
    if let Some(notify) = &hooks.before_sqlite_lock {
        notify.notify_one();
    }
    let Some(mut tx) = begin_immediate_cancellable(pool, shutdown).await? else {
        return Ok(());
    };
    // Upgrade old histories once. Acknowledged ownership must not be recreated
    // by retained rows on every tick. Include ready rows interrupted after publish.
    let backfill = sqlx::query("INSERT INTO system_settings VALUES('backup_scratch_ownership_v1','true') ON CONFLICT(key) DO NOTHING").execute(&mut *tx).await?.rows_affected() != 0;
    let interrupted: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM backups WHERE status='running' OR (? AND status IN ('failed','ready')) ORDER BY created_at_ms,id",
    )
    .bind(backfill)
    .fetch_all(&mut *tx)
    .await?;
    for id in interrupted {
        enqueue_scratch_delete(&mut tx, &id).await?;
    }
    sqlx::query("UPDATE backups SET status='failed',error_message='备份中断，请重新备份',finished_at_ms=? WHERE status='running'").bind(crate::auth::now_ms()).execute(&mut *tx).await?;
    #[cfg(test)]
    if let Some(gate) = &hooks.before_claim {
        gate.pause_async().await;
    }
    let next: Option<String> = if shutdown.is_triggered() {
        None
    } else {
        sqlx::query_scalar("UPDATE backups SET status='running' WHERE id=(SELECT id FROM backups WHERE status='queued' ORDER BY created_at_ms,id LIMIT 1) RETURNING id").fetch_optional(&mut *tx).await?
    };
    if let Some(id) = &next {
        // Commit ownership with the claim, before build can create tmp/<id>.
        enqueue_scratch_delete(&mut tx, id).await?;
    }
    #[cfg(test)]
    if next.is_some() {
        if let Some(gate) = &hooks.before_claim_commit {
            gate.pause_async().await;
        }
    }
    if shutdown.is_triggered() {
        tx.rollback().await?;
        return Ok(());
    }
    tx.commit().await?;
    #[cfg(test)]
    if next.is_some() {
        if let Some(gate) = &hooks.after_claim {
            gate.pause_async().await;
        }
    }
    drain_scratch_deletions(pool, root, lease, shutdown).await?;
    if let Some(id) = next {
        if let Err(e) = build(
            pool,
            media,
            root,
            &id,
            lease,
            &guard,
            shutdown,
            #[cfg(test)]
            hooks,
        )
        .await
        {
            if is_shutdown_error(e.as_ref()) {
                log_event("backup_build", Some(&id), "shutdown");
                return Ok(());
            }
            log_error("backup_build", Some(&id), e.as_ref());
            // Store actionable paths for missing media, never database contents.
            let message = match e.downcast_ref::<WorkerOpError>() {
                Some(WorkerOpError::SnapshotMissing { user_message, .. }) => user_message.clone(),
                _ => "备份失败，请检查磁盘空间与服务日志后重试".into(),
            };
            sqlx::query(
                "UPDATE backups SET status='failed',error_message=?,finished_at_ms=? WHERE id=?",
            )
            .bind(message)
            .bind(crate::auth::now_ms())
            .bind(id)
            .execute(pool)
            .await?;
        }
    }
    drop(guard);
    if shutdown.is_triggered() {
        return Ok(());
    }
    retain(pool, root, Some(lease), shutdown).await?;
    let Some(mut tx) = begin_immediate_cancellable(pool, shutdown).await? else {
        return Ok(());
    };
    let failed: Vec<String> = sqlx::query_scalar(
        "SELECT file_name FROM backups WHERE status='failed' AND file_name IS NOT NULL AND NOT EXISTS (SELECT 1 FROM system_settings,json_each(value_json) WHERE system_settings.key='backup_delete_queue' AND value=backups.file_name) ORDER BY created_at_ms,id LIMIT 100",
    )
    .fetch_all(&mut *tx)
    .await?;
    for name in failed {
        enqueue_delete(&mut tx, &name).await?;
    }
    tx.commit().await?;
    drain_archive_deletions(pool, root, Some(lease), shutdown).await?;
    Ok(())
}
pub(crate) async fn enqueue_delete(tx: &mut sqlx::SqliteConnection, name: &str) -> Result<()> {
    if !owned_name(name) {
        return Err(WorkerOpError::InvalidBackupName.into());
    }
    sqlx::query("UPDATE system_settings SET value_json=json_insert(value_json,'$[#]',?) WHERE key='backup_delete_queue' AND NOT EXISTS(SELECT 1 FROM json_each(value_json) WHERE value=?)").bind(name).bind(name).execute(tx).await?;
    Ok(())
}
fn scratch_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
}
pub(crate) async fn enqueue_scratch_delete(
    tx: &mut sqlx::SqliteConnection,
    id: &str,
) -> Result<()> {
    if !scratch_id(id) {
        return Err(WorkerOpError::InvalidScratchId.into());
    }
    // Additive runtime setting: old databases need no schema/history change.
    // Ownership is independent of history rows and survives their deletion.
    sqlx::query("INSERT INTO system_settings(key,value_json) VALUES('backup_scratch_delete_queue','[]') ON CONFLICT(key) DO NOTHING").execute(&mut *tx).await?;
    sqlx::query("UPDATE system_settings SET value_json=json_insert(value_json,'$[#]',?) WHERE key='backup_scratch_delete_queue' AND NOT EXISTS(SELECT 1 FROM json_each(value_json) WHERE value=?)").bind(id).bind(id).execute(tx).await?;
    Ok(())
}
async fn drain_scratch_deletions(
    pool: &SqlitePool,
    root: &Path,
    lease: &Arc<File>,
    shutdown: &Shutdown,
) -> Result<()> {
    // Caller holds the exclusive worker lease. Never sweep unknown UUIDs.
    let Some(mut tx) = begin_immediate_cancellable(pool, shutdown).await? else {
        return Ok(());
    };
    let ids = cleanup_batch(&mut tx, "backup_scratch_delete_queue").await?;
    for id in ids {
        if shutdown.is_triggered() {
            break;
        }
        if !scratch_id(&id) {
            return Err(WorkerOpError::InvalidScratchId.into());
        }
        let root_owned = root.to_path_buf();
        let id_owned = id.clone();
        let lease_for_rm = Arc::clone(lease);
        let cleanup: Result<()> = tokio::task::spawn_blocking(move || -> Result<()> {
            let _lease = lease_for_rm;
            let tmp = root_owned.join("tmp");
            match fs::remove_dir_all(tmp.join(&id_owned)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            // A missing tmp directory also needs no recreation for cleanup.
            sync_dir(if tmp.exists() { &tmp } else { &root_owned })
        })
        .await?;
        let retry = cleanup.is_err();
        if let Err(e) = cleanup {
            log_error("backup_scratch_cleanup", Some(&id), e.as_ref());
        }
        finish_cleanup_attempt(&mut tx, "backup_scratch_delete_queue", &id, retry).await?;
    }
    tx.commit().await?;
    Ok(())
}
// FIFO bounded attempts: move errors behind waiting work, rather than letting
// a full batch of permanent errors monopolize every pass. Never drain a live
// builder's scratch ownership. Both callers hold the exclusive worker lease.
async fn cleanup_batch(tx: &mut sqlx::SqliteConnection, key: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT value FROM system_settings,json_each(value_json) WHERE system_settings.key=? AND (?!='backup_scratch_delete_queue' OR NOT EXISTS(SELECT 1 FROM backups WHERE id=value AND status='running')) ORDER BY CAST(json_each.key AS INTEGER) LIMIT 100")
        .bind(key).bind(key).fetch_all(tx).await?)
}
async fn finish_cleanup_attempt(
    tx: &mut sqlx::SqliteConnection,
    key: &str,
    value: &str,
    retry: bool,
) -> Result<()> {
    sqlx::query("UPDATE system_settings SET value_json=json_remove(value_json,(SELECT fullkey FROM json_each(value_json) WHERE value=?)) WHERE key=?")
        .bind(value).bind(key).execute(&mut *tx).await?;
    if retry {
        sqlx::query(
            "UPDATE system_settings SET value_json=json_insert(value_json,'$[#]',?) WHERE key=?",
        )
        .bind(value)
        .bind(key)
        .execute(tx)
        .await?;
    }
    Ok(())
}
async fn drain_archive_deletions(
    pool: &SqlitePool,
    root: &Path,
    lease: Option<&Arc<File>>,
    shutdown: &Shutdown,
) -> Result<()> {
    // Durable tombstones survive a crash between logical deletion and unlink.
    // Bound each pass and acknowledge only after both names and the directory
    // entry are durable. Preserve unknown archives on a reused backup volume.
    let Some(mut tx) = begin_immediate_cancellable(pool, shutdown).await? else {
        return Ok(());
    };
    let names = cleanup_batch(&mut tx, "backup_delete_queue").await?;
    for name in names {
        if shutdown.is_triggered() {
            break;
        }
        let root_owned = root.to_path_buf();
        let name_owned = name.clone();
        let lease_for_rm = lease.map(Arc::clone);
        let cleanup: Result<()> = tokio::task::spawn_blocking(move || -> Result<()> {
            let _lease = lease_for_rm;
            remove_files(&root_owned, &name_owned)
        })
        .await?;
        let retry = cleanup.is_err();
        finish_cleanup_attempt(&mut tx, "backup_delete_queue", &name, retry).await?;
        if let Err(e) = cleanup {
            log_error("backup_archive_cleanup", None, e.as_ref());
            continue;
        }
        sqlx::query("UPDATE backups SET file_name=NULL,byte_size=NULL,sha256=NULL WHERE status='failed' AND file_name=?").bind(name).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
async fn retain(
    pool: &SqlitePool,
    root: &Path,
    lease: Option<&Arc<File>>,
    shutdown: &Shutdown,
) -> Result<()> {
    let Some(mut tx) = begin_immediate_cancellable(pool, shutdown).await? else {
        return Ok(());
    };
    let keep: i64 = sqlx::query_scalar(
        "SELECT CAST(value_json AS INTEGER) FROM system_settings WHERE key='backup_keep_count'",
    )
    .fetch_one(&mut *tx)
    .await?;
    let rows = sqlx::query("SELECT id,file_name FROM backups WHERE status='ready' ORDER BY created_at_ms DESC,id DESC LIMIT -1 OFFSET ?").bind(keep.clamp(1,30)).fetch_all(&mut *tx).await?;
    for row in &rows {
        enqueue_delete(&mut tx, row.get("file_name")).await?;
        sqlx::query("DELETE FROM backups WHERE id=?")
            .bind(row.get::<&str, _>("id"))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    // Publish logical deletion before unlink. A crash or failed unlink leaves
    // an unreachable orphan that the next pass retries, never a ready record
    // whose archive was removed by an uncommitted transaction.
    drain_archive_deletions(pool, root, lease, shutdown).await?;
    Ok(())
}
pub(crate) fn remove_files(root: &Path, name: &str) -> Result<()> {
    let path = archive_path(root, name)?;
    for p in [path, root.join(format!("{name}.sha256"))] {
        match fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    sync_dir(root)
}
pub(crate) async fn run(
    pool: SqlitePool,
    media: Arc<crate::files::Files>,
    backup_root: PathBuf,
    shutdown: Shutdown,
) {
    #[cfg(test)]
    {
        run_with_hooks(
            pool,
            media,
            backup_root,
            shutdown,
            BackupHooks::default(),
            None,
        )
        .await;
    }
    #[cfg(not(test))]
    {
        run_impl(pool, media, backup_root, shutdown).await;
    }
}
#[cfg(test)]
pub(crate) async fn run_with_hooks(
    pool: SqlitePool,
    media: Arc<crate::files::Files>,
    backup_root: PathBuf,
    shutdown: Shutdown,
    hooks: BackupHooks,
    on_tick_done: Option<Arc<tokio::sync::Notify>>,
) {
    run_impl(pool, media, backup_root, shutdown, &hooks, on_tick_done).await;
}
async fn run_impl(
    pool: SqlitePool,
    media: Arc<crate::files::Files>,
    backup_root: PathBuf,
    shutdown: Shutdown,
    #[cfg(test)] hooks: &BackupHooks,
    #[cfg(test)] on_tick_done: Option<Arc<tokio::sync::Notify>>,
) {
    loop {
        if shutdown.is_triggered() {
            break;
        }
        #[cfg(test)]
        let tick_result = tick_with_hooks(&pool, &media, &backup_root, &shutdown, hooks).await;
        #[cfg(not(test))]
        let tick_result = tick_with_shutdown(&pool, &media, &backup_root, &shutdown).await;
        if let Err(err) = tick_result {
            if !is_shutdown_error(err.as_ref()) {
                log_error("backup_maintenance", None, err.as_ref());
            }
        }
        #[cfg(test)]
        if let Some(notify) = &on_tick_done {
            notify.notify_one();
        }
        if shutdown.sleep(std::time::Duration::from_secs(2)).await {
            break;
        }
    }
}
fn empty(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path)?.file_type().is_symlink()
        || !path.is_dir()
        || fs::read_dir(path)?.next().is_some()
    {
        return Err("restore target must be an existing empty directory".into());
    }
    Ok(())
}
fn restore_target(path: &Path) -> Result<PathBuf> {
    // Strip trailing separators and `.` before checking the terminal entry.
    let normalized: PathBuf = path.components().collect();
    if fs::symlink_metadata(&normalized)?.file_type().is_symlink() {
        return Err("restore symlink target rejected".into());
    }
    Ok(fs::canonicalize(normalized)?)
}
fn publish_new(source: &Path, target: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    // Linux is the supported server runtime. Never fall back to replacing
    // rename on filesystems without RENAME_NOREPLACE support.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[derive(Default)]
struct Publication {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}
impl Publication {
    fn media(&mut self, source: &Path, target: &Path) -> Result<()> {
        // Create each directory exclusively and remember only successful
        // creations. Rollback unlinks our files and rmdirs our empty directories.
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let dest = target.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                fs::create_dir(&dest)?;
                self.dirs.push(dest.clone());
                self.media(&entry.path(), &dest)?;
            } else {
                publish_new(&entry.path(), &dest)?;
                self.files.push(dest);
            }
        }
        sync_dir(target)
    }
    fn rollback(&self) {
        for path in self.files.iter().rev() {
            if let Err(e) = fs::remove_file(path) {
                eprintln!("restore rollback deferred for {}: {e}", path.display());
            }
        }
        for path in self.dirs.iter().rev() {
            if let Err(e) = fs::remove_dir(path) {
                eprintln!("restore rollback deferred for {}: {e}", path.display());
            }
        }
    }
}
pub(crate) async fn restore(archive: &Path, state: &Path, media: &Path) -> Result<()> {
    restore_with_finalizer(archive, state, media, |state, counts| {
        sync_dir(state)?;
        writeln!(
            std::io::stdout().lock(),
            "{}",
            serde_json::to_string(counts)?
        )?;
        Ok(())
    })
    .await
}
/// Offline restore CLI keeps its historical fixed messages for these validation
/// failures; worker diagnostics continue to use typed summaries.
pub(crate) fn restore_cli_error(
    err: Box<dyn std::error::Error + Send + Sync>,
) -> Box<dyn std::error::Error> {
    fn fixed_message(err: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
        let mut current = Some(err);
        while let Some(e) = current {
            match e.downcast_ref::<WorkerOpError>() {
                Some(WorkerOpError::ExpectedRegularFile) => return Some("expected a regular file"),
                Some(WorkerOpError::InvalidSnapshotMediaPath) => {
                    return Some("invalid snapshot media path")
                }
                Some(WorkerOpError::InvalidSnapshotArtifactPath) => {
                    return Some("invalid snapshot artifact path")
                }
                _ => {}
            }
            current = e.source();
        }
        None
    }
    match fixed_message(err.as_ref()) {
        Some(message) => message.into(),
        None => err,
    }
}
async fn restore_with_finalizer(
    archive: &Path,
    state: &Path,
    media: &Path,
    finalize: impl FnOnce(&Path, &BTreeMap<String, i64>) -> Result<()>,
) -> Result<()> {
    let state = restore_target(state)?;
    let media = restore_target(media)?;
    if state == media || state.starts_with(&media) || media.starts_with(&state) {
        return Err("restore targets must be separate directories".into());
    }
    // Directory flock leaves no lock-file entries in either target. Claims
    // follow canonical identities, including aliases through parent paths.
    let mut targets = [&state, &media];
    targets.sort();
    let mut claims = Vec::new();
    for target in targets {
        let claim = File::open(target)?;
        claim
            .try_lock_exclusive()
            .map_err(|e| format!("restore target already owned or unavailable: {e}"))?;
        claims.push(claim);
    }
    empty(&state)?;
    empty(&media)?;
    let sidecar = fs::read_to_string(archive.with_file_name(
        format!("{}.sha256",archive.file_name().ok_or("archive name missing")?.to_string_lossy()),
    ))?;
    let expected = sidecar
        .split_whitespace()
        .next()
        .ok_or("archive SHA-256 missing")?;
    let mut source = regular(archive)?;
    if digest(&mut source)?.1 != expected {
        return Err("archive SHA-256 mismatch".into());
    }
    source.rewind()?;
    // Stage on the target filesystem. Never ask tar to unpack paths, links,
    // devices or permissions supplied by the archive.
    let stage_name = format!(".restore-{}", uuid::Uuid::new_v4());
    let scratch = Scratch::create(state.join(&stage_name))?;
    let media_scratch = Scratch::create(media.join(&stage_name))?;
    let mut published = Publication::default();
    let mut database_published = false;
    let staged = |rel: &str| match rel.strip_prefix("media/") {
        Some(path) => media_scratch.0.join(path),
        None => scratch.0.join(rel),
    };
    let result:Result<()> = async {
        let mut tar=tar::Archive::new(source); let mut seen=BTreeSet::new(); let mut manifest=None;
        for item in tar.entries()? {
            let mut item=item?;
            if !item.header().entry_type().is_file() { return Err("archive contains non-regular entry".into()); }
            let raw=item.path_bytes(); let path=std::str::from_utf8(&raw)?.to_owned();
            if !safe(&path) || !(path=="manifest.json" || path=="app.sqlite" || path.strip_prefix("media/").is_some_and(media_path)) || !seen.insert(path.clone()) { return Err("unsafe or duplicate archive path".into()); }
            if path=="manifest.json" {
                if item.size()>MANIFEST_LIMIT as u64 { return Err("manifest too large".into()); }
                let mut bytes=Vec::new(); item.read_to_end(&mut bytes)?; manifest=Some(serde_json::from_slice::<Manifest>(&bytes)?);
            } else {
                let target=staged(&path); fs::create_dir_all(target.parent().unwrap())?;
                let mut out=OpenOptions::new().write(true).create_new(true).open(target)?; std::io::copy(&mut item,&mut out)?; out.sync_all()?;
            }
        }
        let m=manifest.ok_or("manifest missing")?;
        if m.format!=FORMAT { return Err("unsupported backup format".into()); }
        let mut listed=BTreeSet::from(["manifest.json".to_string()]);
        for entry in &m.files {
            if !safe(&entry.rel_path) || !seen.contains(&entry.rel_path) || !listed.insert(entry.rel_path.clone()) { return Err("invalid manifest paths".into()); }
            let (size,hash)=digest(regular(&staged(&entry.rel_path))?)?;
            if size!=entry.byte_size || hash!=entry.sha256 { return Err("manifest file hash mismatch".into()); }
        }
        if seen!=listed || !seen.contains("app.sqlite") { return Err("archive file set mismatch".into()); }
        let db=scratch.0.join("app.sqlite");
        // Check integrity, references and counts before any migration or target
        // publication. Newer or altered migration histories are rejected.
        let pool=sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&db).foreign_keys(true)).await?;
        let integrity:String=sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&pool).await?;
        if integrity!="ok" || counts(&pool).await?!=m.counts || sqlx::query_scalar::<_,i64>("SELECT max(version) FROM _sqlx_migrations").fetch_one(&pool).await?!=m.schema_version { return Err("snapshot integrity or counts mismatch".into()); }
        let refs=references(&pool).await?;
        for (path,text) in ready_artifacts(&pool).await? {
            let mut bytes: [Vec<u8>;3]=std::array::from_fn(|_|Vec::new());
            for (i,suffix) in crate::audio::alignment::SUFFIXES.iter().enumerate() {
                let mut input=regular(&staged(&format!("media/{path}{suffix}")))?.take(64*1024*1024+1);
                input.read_to_end(&mut bytes[i])?;
                if bytes[i].len()>64*1024*1024 {return Err("snapshot alignment artifact too large".into());}
            }
            crate::audio::alignment::artifacts::validate_bytes(&text,&bytes)?;
        }
        let sizes:Vec<(String,i64)>=sqlx::query_as("SELECT file_path,byte_size FROM audio_renditions").fetch_all(&pool).await?;
        for (rel,size) in sizes { if !m.files.iter().any(|e|e.rel_path==format!("media/{rel}") && e.byte_size==size as u64) { return Err("snapshot audio size mismatch".into()); } }
        let has_reference_voices: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reference_voices')").fetch_one(&pool).await?;
        if has_reference_voices {
            let sizes:Vec<(String,i64)>=sqlx::query_as("SELECT file_path,byte_size FROM reference_voices").fetch_all(&pool).await?;
            for (rel,size) in sizes { if !m.files.iter().any(|e|e.rel_path==format!("media/{rel}") && e.byte_size==size as u64) { return Err("snapshot reference voice size mismatch".into()); } }
        }
        let archived:BTreeSet<_>=m.files.iter().filter_map(|e|e.rel_path.strip_prefix("media/").map(str::to_string)).collect();
        if refs!=archived { return Err("snapshot media set mismatch".into()); }
        pool.close().await;
        crate::db::migrate(&db).await.map_err(|e|e.to_string())?;
        let pool=crate::db::open_checked(&db).await.map_err(|e|e.to_string())?;
        let mut tx=pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM auth_sessions").execute(&mut *tx).await?;
        sqlx::query("UPDATE rendition_alignments SET status='queued',generation=generation+1,attempts=max(0,attempts-1),last_error=NULL,next_attempt_at_ms=0,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=? WHERE status='running'").bind(crate::auth::now_ms()).execute(&mut *tx).await?;
        sqlx::query("UPDATE users SET auth_version=auth_version+1").execute(&mut *tx).await?;
        // Temporary chunks, demos and raw uploads are deliberately excluded.
        // Do not resume potentially paid requests after an offline restore.
        // Quarantine before cancellation triggers run. Remote identities
        // (including unpublished successes) still belong to the original site.
        sqlx::query("UPDATE tts_factory_attempts SET phase='restored'").execute(&mut *tx).await?;
        sqlx::query("DELETE FROM tts_factory_deletions").execute(&mut *tx).await?;
        sqlx::query("UPDATE tts_batches SET admission_state=CASE WHEN admission_state='admitting' THEN 'canceled' ELSE admission_state END,control_intent=NULL,idempotency_key=NULL,reserved_rank_end=NULL,frozen_plan_json=NULL,pending_control=NULL,pending_control_ord=-1,pending_control_job_id='',updated_at_ms=? WHERE admission_state='admitting' OR pending_control IS NOT NULL").bind(crate::auth::now_ms()).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM idempotency_keys WHERE response_status=0").execute(&mut *tx).await?;
        sqlx::query("UPDATE tts_jobs SET status='canceled',control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,error_message='恢复后请重新生成',finished_at_ms=?,updated_at_ms=? WHERE status IN ('queued','running','paused','retry_wait')").bind(crate::auth::now_ms()).bind(crate::auth::now_ms()).execute(&mut *tx).await?;
        for statement in ["DELETE FROM tts_job_chunks","DELETE FROM tts_demo_clips","DELETE FROM imports WHERE status='uploading'","DELETE FROM file_deletions","DELETE FROM backups","UPDATE system_settings SET value_json='[]' WHERE key IN ('backup_delete_queue','backup_scratch_delete_queue')"] { sqlx::query(statement).execute(&mut *tx).await?; }
        tx.commit().await?; sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&pool).await?; pool.close().await;
        regular(&db)?.sync_all()?;sync_tree(&media_scratch.0)?;
        published.media(&media_scratch.0, &media)?;
        // All media bytes and their destination directories are durable before
        // the database becomes bootable. Database publication never replaces.
        publish_new(&db,&state.join("app.sqlite"))?;
        // Publication is irreversible here: the bootable database may be
        // observed. Later sync/reporting failures must preserve all media.
        database_published = true;
        finalize(&state, &m.counts)
    }.await;
    if database_published {
        return result.map_err(|e| format!("restore database published; completion/durability uncertain; database and synced media preserved; discard both new target volumes and retry offline into fresh empty volumes: {e}").into());
    }
    if result.is_err() {
        published.rollback();
        // Best effort after storage failure; never hide the original error.
        let _ = sync_dir(&state);
        let _ = sync_dir(&media);
    }
    result
}
