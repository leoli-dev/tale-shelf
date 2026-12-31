use fs2::FileExt;
use sha2::Digest;
use sqlx::{Row, SqlitePool};
use std::{
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
pub struct Files {
    root: PathBuf,
    stage: PathBuf,
    _lease: std::fs::File,
}
pub(crate) struct Stage {
    pub path: PathBuf,
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
/// 已校验的下载媒体私有副本。创建时一边复制到新文件节点，一边计算摘要。原始下载句柄可写，
/// 不直接发布。丢弃尚未发布的副本时删除其临时目录项。
pub(crate) struct PrivateFile {
    path: PathBuf,
    dev: u64,
    ino: u64,
    len: u64,
}
impl PrivateFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn matches(&self, metadata: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        metadata.is_file()
            && metadata.dev() == self.dev
            && metadata.ino() == self.ino
            && metadata.len() == self.len
    }
}
impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
#[derive(Debug, Default)]
pub struct DrainReport {
    pub removed: usize,
    pub failed: usize,
}
impl Files {
    /// 在对已存媒体执行阻塞读取前拒绝特殊文件。
    pub(crate) fn media_input(&self, path: &str, max_bytes: u64) -> io::Result<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        let input = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.resolve(path)?)?;
        let metadata = input.metadata()?;
        if !metadata.is_file() || metadata.len() > max_bytes {
            return Err(io::Error::other("invalid source"));
        }
        Ok(input)
    }
    pub(crate) fn backup_worker_guard(&self) -> io::Result<Option<std::fs::File>> {
        let lock = std::fs::File::open(&self.root)?;
        match lock.try_lock_exclusive() {
            Ok(()) => Ok(Some(lock)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn deletion_lock(&self) -> io::Result<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.root.join(".backup-media.lock"))
    }
    #[cfg(test)]
    pub(crate) fn backup_guard(&self) -> io::Result<std::fs::File> {
        let lock = self.deletion_lock()?;
        FileExt::lock_shared(&lock)?;
        Ok(lock)
    }
    // Acquire before the SQLite read snapshot. Readers and backup may coexist;
    // artifact publishers, recovery and physical deletion require exclusivity.
    pub(crate) async fn snapshot_guard(&self) -> io::Result<std::fs::File> {
        self.snapshot_guard_until(&crate::worker_ops::Shutdown::never())
            .await?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Interrupted,
                    crate::worker_ops::ShutdownInterrupted,
                )
            })
    }
    pub(crate) async fn snapshot_guard_until(
        &self,
        shutdown: &crate::worker_ops::Shutdown,
    ) -> io::Result<Option<std::fs::File>> {
        if shutdown.is_triggered() {
            return Ok(None);
        }
        let lock = self.deletion_lock()?;
        loop {
            match FileExt::try_lock_shared(&lock) {
                Ok(()) => return Ok(Some(lock)),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if shutdown.sleep(std::time::Duration::from_millis(5)).await {
                        return Ok(None);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
    pub(crate) fn deletion_guard(&self) -> io::Result<Option<std::fs::File>> {
        let lock = self.deletion_lock()?;
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => Ok(Some(lock)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
    async fn drain_guard_until(
        &self,
        shutdown: &crate::worker_ops::Shutdown,
    ) -> io::Result<Option<std::fs::File>> {
        if shutdown.is_triggered() {
            return Ok(None);
        }
        use std::os::unix::fs::OpenOptionsExt;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.root.join(".deletion-drain.lock"))?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::other("invalid deletion drain lock"));
        }
        loop {
            match lock.try_lock_exclusive() {
                Ok(()) => return Ok(Some(lock)),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if shutdown.sleep(std::time::Duration::from_millis(5)).await {
                        return Ok(None);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
    pub(crate) fn stage_file(&self) -> io::Result<(Stage, std::fs::File)> {
        let path = self.stage.join(uuid::Uuid::new_v4().to_string());
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)?;
        Ok((Stage { path }, file))
    }
    pub(crate) fn stage_dir(&self) -> &Path {
        &self.stage
    }
    /// 把下载暂存文件复制到新的私有文件节点，
    /// 计算实际复制字节的摘要并与语音工厂提供的摘要核对。只发布该副本，
    /// 使原始句柄后续写入不影响成品。
    pub(crate) fn private_copy(
        &self,
        source: &Path,
        expected_bytes: u64,
        expected_sha256: &str,
    ) -> io::Result<PrivateFile> {
        self.private_copy_with(source, expected_bytes, expected_sha256, |_| {})
    }
    pub(crate) fn private_copy_with<F: FnMut(u64)>(
        &self,
        source: &Path,
        expected_bytes: u64,
        expected_sha256: &str,
        mut progress: F,
    ) -> io::Result<PrivateFile> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        let mut input = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(source)?;
        let metadata = input.metadata()?;
        if !metadata.is_file() || metadata.len() != expected_bytes {
            return Err(io::Error::other("invalid staged media"));
        }
        let path = self.stage.join(uuid::Uuid::new_v4().to_string());
        let result = (|| {
            let mut output = std::fs::OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .mode(0o600)
                .open(&path)?;
            output.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            let created = output.metadata()?;
            if !created.is_file() {
                return Err(io::Error::other("invalid private media"));
            }
            let mut hash = <sha2::Sha256 as sha2::Digest>::new();
            let mut buffer = [0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                total = total
                    .checked_add(n as u64)
                    .ok_or_else(|| io::Error::other("staged media overflow"))?;
                if total > expected_bytes {
                    return Err(io::Error::other("staged media overflow"));
                }
                hash.update(&buffer[..n]);
                output.write_all(&buffer[..n])?;
                progress(total);
            }
            if total != expected_bytes
                || format!("{:x}", sha2::Digest::finalize(hash)) != expected_sha256
            {
                return Err(io::Error::other("staged media digest mismatch"));
            }
            output.sync_all()?;
            drop(output);
            let after = std::fs::symlink_metadata(&path)?;
            if !after.is_file()
                || after.dev() != created.dev()
                || after.ino() != created.ino()
                || after.len() != expected_bytes
            {
                return Err(io::Error::other("private media changed"));
            }
            Ok(PrivateFile {
                path: path.clone(),
                dev: created.dev(),
                ino: created.ino(),
                len: expected_bytes,
            })
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        result
    }
    /// 将已校验的私有副本发布为不可变媒体。调用方须持有媒体快照锁和 SQLite 写事务，
    /// 防止清理或其他发布操作与重命名交错。
    pub(crate) fn publish_private(&self, private: &PrivateFile, rel: &str) -> io::Result<()> {
        let source = std::fs::symlink_metadata(&private.path)?;
        if !private.matches(&source) {
            return Err(io::Error::other("private media changed"));
        }
        let path = self.resolve(rel)?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("missing media parent"))?;
        std::fs::create_dir_all(parent)?;
        self.resolve(rel)?;
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(io::Error::other("media destination exists")),
        }
        std::fs::rename(&private.path, &path)?;
        let published = std::fs::symlink_metadata(&path)?;
        if !private.matches(&published) {
            return Err(io::Error::other("published media replaced"));
        }
        let mut dir = path.parent();
        while let Some(current) = dir {
            std::fs::File::open(current)?.sync_all()?;
            if current == self.root {
                break;
            }
            dir = current.parent();
        }
        Ok(())
    }
    pub(crate) fn publish(&self, stage: &Stage, rel: &str) -> io::Result<()> {
        let path = self.resolve(rel)?;
        std::fs::File::open(&stage.path)?.sync_all()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        self.resolve(rel)?;
        std::fs::rename(&stage.path, &path)?;
        let mut parent = path.parent();
        while let Some(dir) = parent {
            std::fs::File::open(dir)?.sync_all()?;
            if dir == self.root {
                break;
            }
            parent = dir.parent();
        }
        Ok(())
    }
    pub fn open(root: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(root)?;
        let root = std::fs::canonicalize(root)?;
        let tmp = root.join("tmp");
        let control = root.join(".tmp-init.lock");
        require_type(&tmp, true)?;
        require_type(&control, false)?;
        let guard = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&control)?;
        guard.lock_exclusive()?;
        require_type(&tmp, true)?;
        std::fs::create_dir_all(&tmp)?;
        // Validate the entire control layout before reclaiming anything. Unknown
        // entries belong to callers, not this staging protocol, and stay intact.
        let mut owned = Vec::new();
        for entry in std::fs::read_dir(&tmp)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(io::Error::other("staging symlink rejected"));
            }
            if !kind.is_dir() {
                continue;
            }
            let path = entry.path();
            let owner = path.join(".owner");
            require_type(&owner, false)?;
            if uuid::Uuid::parse_str(&entry.file_name().to_string_lossy())
                .is_ok_and(|id| id.to_string() == entry.file_name().to_string_lossy())
                && std::fs::read(&owner).is_ok_and(|bytes| bytes == b"taleshelf-stage-v1\n")
            {
                owned.push(path);
            }
        }
        for path in owned {
            let lease = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path.join(".owner"))?;
            match lease.try_lock_exclusive() {
                Ok(()) => std::fs::remove_dir_all(path)?,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        use std::os::unix::fs::DirBuilderExt;
        let stage = tmp.join(uuid::Uuid::new_v4().to_string());
        std::fs::DirBuilder::new().mode(0o700).create(&stage)?;
        let mut lease = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(stage.join(".owner"))?;
        lease.write_all(b"taleshelf-stage-v1\n")?;
        lease.sync_all()?;
        lease.lock_exclusive()?;
        FileExt::unlock(&guard)?;
        Ok(Self {
            root,
            stage,
            _lease: lease,
        })
    }
    pub(crate) fn root_path(&self) -> &Path {
        &self.root
    }
    pub fn resolve(&self, rel: &str) -> io::Result<PathBuf> {
        Self::resolve_in(&self.root, rel)
    }
    pub(crate) fn resolve_in(root: &Path, rel: &str) -> io::Result<PathBuf> {
        let path = Path::new(rel);
        if rel.is_empty()
            || rel.contains('\\')
            || rel.contains("..")
            || path.is_absolute()
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(io::Error::other("invalid media path"));
        }
        let mut current = root.to_path_buf();
        for component in path.components() {
            current.push(component);
            if current
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                return Err(io::Error::other("media symlink rejected"));
            }
        }
        Ok(current)
    }
    pub fn write_atomic(&self, rel: &str, bytes: &[u8]) -> io::Result<()> {
        self.write_atomic_with_sync(rel, bytes, |path| std::fs::File::open(path)?.sync_all())
    }
    pub(crate) fn write_atomic_with_sync(
        &self,
        rel: &str,
        bytes: &[u8],
        mut sync: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let destination = self.resolve(rel)?;
        let temp = self.stage.join(uuid::Uuid::new_v4().to_string());
        let result = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            std::fs::create_dir_all(destination.parent().unwrap())?;
            self.resolve(rel)?;
            std::fs::rename(&temp, &destination)?;
            // Persist newly created directory entries through the media root,
            // in addition to the file and its immediate destination directory.
            let mut parent = destination.parent();
            while let Some(path) = parent {
                sync(path)?;
                if path == self.root {
                    break;
                }
                parent = path.parent();
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temp);
        }
        result
    }
    pub async fn drain_deletions(
        &self,
        pool: &SqlitePool,
    ) -> Result<DrainReport, Box<dyn std::error::Error + Send + Sync>> {
        self.drain_deletions_until(pool, &crate::worker_ops::Shutdown::never())
            .await
    }
    pub(crate) async fn drain_deletions_until(
        &self,
        pool: &SqlitePool,
        shutdown: &crate::worker_ops::Shutdown,
    ) -> Result<DrainReport, Box<dyn std::error::Error + Send + Sync>> {
        self.drain_with_sync_until(pool, |path| std::fs::File::open(path)?.sync_all(), shutdown)
            .await
    }
    pub(crate) async fn drain_with_sync<F>(
        &self,
        pool: &SqlitePool,
        sync: F,
    ) -> Result<DrainReport, Box<dyn std::error::Error + Send + Sync>>
    where
        F: Fn(&Path) -> io::Result<()>,
    {
        self.drain_with_sync_until(pool, sync, &crate::worker_ops::Shutdown::never())
            .await
    }
    pub(crate) async fn drain_with_sync_until<F>(
        &self,
        pool: &SqlitePool,
        sync: F,
        shutdown: &crate::worker_ops::Shutdown,
    ) -> Result<DrainReport, Box<dyn std::error::Error + Send + Sync>>
    where
        F: Fn(&Path) -> io::Result<()>,
    {
        // Serialize drains before trying media exclusivity. Another drain must
        // retry retained failures; an owner/backup snapshot still defers us
        // immediately. Lock order: drain lease, media writer, SQLite writer.
        let Some(_drain) = self.drain_guard_until(shutdown).await? else {
            return Ok(DrainReport::default());
        };
        if shutdown.is_triggered() {
            return Ok(DrainReport::default());
        }
        // Hold the SQLite writer transaction through selection, unlink and ack.
        let Some(_guard) = self.deletion_guard()? else {
            return Ok(DrainReport::default());
        };
        // Queue IDs cannot be reused or replaced by another writer in between.
        let mut report = DrainReport::default();
        let mut after: Option<i64> = None;
        loop {
            let Some(mut tx) =
                crate::worker_ops::begin_immediate_cancellable(pool, shutdown).await?
            else {
                break;
            };
            let rows=sqlx::query("SELECT id,rel_path,removal_id FROM file_deletions WHERE retry_at_ms<=CAST(unixepoch('subsec')*1000 AS INTEGER) AND (? IS NULL OR id>?) ORDER BY id LIMIT 100").bind(after).bind(after).fetch_all(&mut *tx).await?;
            let count = rows.len();
            for row in rows {
                after = Some(row.try_get("id")?);
                let rel: &str = row.get("rel_path");
                if (rel.starts_with("audio/tmp-jobs/") || rel.starts_with("audio/quality/"))
                    && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM tts_job_chunks WHERE file_path=?1 UNION ALL SELECT 1 FROM
             tts_quality WHERE preview_path=?1 UNION ALL SELECT 1 FROM tts_auto_calls WHERE file_path=?1 UNION ALL SELECT 1 FROM audio_renditions WHERE
             file_path=?1 UNION ALL SELECT 1 FROM reference_voices WHERE file_path=?1)").bind(rel).fetch_one(&mut *tx).await? {
                    report.failed += 1;
                    continue;
                }
                // A filesystem failure belongs to this queue item. Retain it,
                // advance the cursor and allow independent rows to proceed.
                let deleted = (|| -> io::Result<()> {
                    let path = self.resolve(rel)?;
                    if let Some(audio) =
                        row.get::<&str, _>("rel_path").strip_suffix(".timings.json")
                    {
                        crate::audio::alignment::artifacts::delete_with_sync(self, audio, &sync)
                            .map_err(|_| io::Error::other("artifact transaction cleanup failed"))?;
                        return Ok(());
                    }
                    match std::fs::remove_file(&path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                    if let Some(parent) = path.parent() {
                        match sync(parent) {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error),
                        }
                    }
                    let rel: &str = row.get("rel_path");
                    let parts: Vec<_> = rel.split('/').collect();
                    if parts.len() == 4
                        && parts[0] == "tmp"
                        && parts[1] == "imports"
                        && uuid::Uuid::parse_str(parts[2])
                            .is_ok_and(|id| id.to_string() == parts[2])
                        && parts[3].parse::<u64>().is_ok()
                    {
                        match std::fs::remove_dir(path.parent().unwrap()) {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {
                                return Ok(())
                            }
                            Err(error) => return Err(error),
                        }
                        // Also retry this sync when a prior attempt removed the
                        // directory but failed to persist its parent entry.
                        let mut parent = path.parent().unwrap().parent().unwrap();
                        loop {
                            match sync(parent) {
                                Ok(()) => break,
                                Err(error)
                                    if error.kind() == io::ErrorKind::NotFound
                                        && parent != self.root =>
                                {
                                    // No raw upload may ever have created imports.
                                    // Persist the nearest existing owned ancestor.
                                    parent = parent.parent().ok_or(error)?;
                                }
                                Err(error) => return Err(error),
                            }
                        }
                    }
                    Ok(())
                })();
                if deleted.is_err() {
                    if row.get::<Option<&str>, _>("removal_id").is_some()
                        || rel.starts_with("audio/tmp-jobs/")
                        || rel.starts_with("audio/quality/")
                    {
                        sqlx::query(
                            "UPDATE file_deletions SET attempts=attempts+1,
                             retry_at_ms=?+min(600000,30000 << min(attempts,5)) WHERE id=?",
                        )
                        .bind(crate::auth::now_ms())
                        .bind(row.get::<i64, _>("id"))
                        .execute(&mut *tx)
                        .await?;
                    }
                    report.failed += 1;
                    continue;
                }
                sqlx::query("DELETE FROM file_deletions WHERE id=?")
                    .bind(row.try_get::<i64, _>("id")?)
                    .execute(&mut *tx)
                    .await?;
                report.removed += 1;
            }
            tx.commit().await?;
            // Advance past retained failures so a full failed batch cannot starve
            // independent later requests; release the writer lock between batches.
            if count < 100 {
                break;
            }
        }
        Ok(report)
    }
}

// symlink_metadata deliberately inspects the entry instead of its target.
fn require_type(path: &Path, directory: bool) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta)
            if if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            } =>
        {
            Ok(())
        }
        Ok(_) => Err(io::Error::other("unexpected staging control type")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 仅供测试使用，尽力排空待删除文件队列。
#[cfg(test)]
pub(crate) mod test_support {
    use super::{DrainReport, Files};
    use sqlx::SqlitePool;
    use std::time::Duration;

    // Drain is best-effort: `drain_with_sync` makes exactly one non-blocking
    // `try_lock_exclusive` attempt on `.backup-media.lock` and quietly returns
    // an empty report while the lock is held. A test thread that forks
    // (ffmpeg/ffprobe) can leave a child that inherits the flock fd, so the
    // lock can still be held briefly after the last Rust-side guard is dropped
    // and the forked child exits. Production simply retries every 30 s, so a
    // test that asserts "the file is gone" right after its own guard is
    // released has to retry too instead of racing that window.
    pub(crate) const ATTEMPTS: usize = 20;
    pub(crate) const RETRY_DELAY: Duration = Duration::from_millis(50);

    /// 返回累计统计和队列是否真正清空。
    #[derive(Debug)]
    pub(crate) struct DrainOutcome {
        pub report: DrainReport,
        pub drained: bool,
        pub attempts: usize,
    }

    /// 反复处理 `file_deletions`，直到队列清空或达到 `ATTEMPTS` 上限。
    /// 始终删除失败的条目留在队列中并计入 `failed`，
    /// 避免重试掩盖 `drained` 与 `failed` 反映的实际问题。
    pub(crate) async fn drain_until_empty(
        files: &Files,
        pool: &SqlitePool,
    ) -> Result<DrainOutcome, Box<dyn std::error::Error + Send + Sync>> {
        let mut total = DrainReport::default();
        for attempt in 1..=ATTEMPTS {
            let report = files.drain_deletions(pool).await?;
            total.removed += report.removed;
            total.failed += report.failed;
            let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM file_deletions")
                .fetch_one(pool)
                .await?;
            if pending == 0 {
                return Ok(DrainOutcome {
                    report: total,
                    drained: true,
                    attempts: attempt,
                });
            }
            if attempt < ATTEMPTS {
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
        Ok(DrainOutcome {
            report: total,
            drained: false,
            attempts: ATTEMPTS,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_copy_is_private_bound_and_reclaimed() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("download.mp3");
        let bytes = b"verified-private-media".repeat(64);
        std::fs::write(&source, &bytes).unwrap();
        let digest = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&bytes));
        let root = dir.path().join("media");
        let files = Files::open(&root).unwrap();
        let stage = files.stage_dir().to_path_buf();
        assert!(files
            .private_copy(&source, bytes.len() as u64, &"0".repeat(64))
            .is_err());
        assert!(std::fs::read_dir(&stage)
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| e.file_name() == ".owner"));
        let private = files
            .private_copy(&source, bytes.len() as u64, &digest)
            .unwrap();
        assert_eq!(
            std::fs::metadata(private.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        // A writable handle to the original download cannot alter the private copy.
        let mut old = std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap();
        old.write_all(b"altered").unwrap();
        drop(old);
        let rel = "audio/00000000-0000-4000-8000-000000000011/00000000-0000-4000-8000-000000000012/00000000-0000-4000-8000-000000000013.mp3";
        files.publish_private(&private, rel).unwrap();
        assert_eq!(std::fs::read(files.resolve(rel).unwrap()).unwrap(), bytes);
        std::fs::write(&source, &bytes).unwrap();
        let second = files
            .private_copy(&source, bytes.len() as u64, &digest)
            .unwrap();
        assert!(files.publish_private(&second, rel).is_err());
        // Simulate a crash after verifying the copy but before promotion.
        std::mem::forget(second);
        drop(files);
        let reopened = Files::open(&root).unwrap();
        assert!(!stage.exists());
        assert_eq!(
            std::fs::read(reopened.resolve(rel).unwrap()).unwrap(),
            bytes
        );
    }

    #[tokio::test]
    async fn cleanup_failure_keeps_deletion_pending_until_sync_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("state.sqlite");
        crate::db::migrate(&db_path).await.unwrap();
        let pool = crate::db::open_checked(&db_path).await.unwrap();
        let files = Files::open(&dir.path().join("media")).unwrap();
        let rel = "audio/00000000-0000-4000-8000-000000000021/00000000-0000-4000-8000-000000000022/00000000-0000-4000-8000-000000000023.mp3";
        files.write_atomic(rel, b"media").unwrap();
        sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(?,1)")
            .bind(rel)
            .execute(&pool)
            .await
            .unwrap();
        let failed = files
            .drain_with_sync(&pool, |_| {
                Err(std::io::Error::other("synthetic sync failure"))
            })
            .await
            .unwrap();
        assert_eq!(failed.failed, 1);
        assert_eq!(failed.removed, 0);
        let pending: i64 =
            sqlx::query_scalar("SELECT count(*) FROM file_deletions WHERE rel_path=?")
                .bind(rel)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(pending, 1);
        assert!(!files.resolve(rel).unwrap().exists());
        let retried = files.drain_with_sync(&pool, |_| Ok(())).await.unwrap();
        assert_eq!(retried.removed, 1);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions")
                .fetch_one(&pool)
                .await
                .unwrap(),
            0
        );
        pool.close().await;
    }
}
