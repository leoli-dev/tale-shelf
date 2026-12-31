//! 后台进程停机协调与脱敏结构化日志。
//! 所有错误日志只输出白名单类别、规范 UUID、SQLite 数字码和 I/O kind/errno，
//! 不输出原始 Display/Debug、路径、凭据、响应正文、用户内容或 panic 载荷。
use std::{
    collections::VecDeque,
    error::Error as StdError,
    fmt,
    io::{self, Read},
    path::Path,
    sync::{Arc, Condvar, LazyLock, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const LOG_QUEUE_MAX_LINES: usize = 256;
const LOG_LINE_MAX_BYTES: usize = 1024;
const LOG_POLL_TIMEOUT_MS: i32 = 50;
const LOG_BLOCKED_COOLDOWN: Duration = Duration::from_millis(200);
const LOG_FLUSH_TIMEOUT: Duration = Duration::from_millis(250);
pub(crate) const WORKER_HEARTBEAT_PATH: &str = "/tmp/taleshelf-worker-heartbeat";
const HEARTBEAT_MAX_BYTES: u64 = 32;
const HEARTBEAT_ERROR_LOG_COOLDOWN: Duration = Duration::from_secs(60);

/// 停机控制器。触发或释放时广播停机信号。
pub(crate) struct ShutdownController {
    tx: watch::Sender<bool>,
}

impl ShutdownController {
    pub(crate) fn trigger(&self) {
        self.tx.send_replace(true);
    }
}

impl Drop for ShutdownController {
    fn drop(&mut self) {
        self.tx.send_replace(true);
    }
}

/// 可在异步任务与阻塞线程间共享的停机信号。
#[derive(Clone)]
pub(crate) struct Shutdown {
    rx: watch::Receiver<bool>,
}

static NEVER_SHUTDOWN: LazyLock<(watch::Sender<bool>, watch::Receiver<bool>)> =
    LazyLock::new(|| watch::channel(false));

impl Shutdown {
    pub(crate) fn channel() -> (ShutdownController, Self) {
        let (tx, rx) = watch::channel(false);
        (ShutdownController { tx }, Self { rx })
    }

    pub(crate) fn never() -> Self {
        Self {
            rx: NEVER_SHUTDOWN.1.clone(),
        }
    }

    pub(crate) fn is_triggered(&self) -> bool {
        *self.rx.borrow()
    }

    pub(crate) async fn cancelled(&self) {
        let mut rx = self.rx.clone();
        if *rx.borrow_and_update() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                return;
            }
        }
    }

    /// 休眠指定时长；若期间收到停机信号则提前唤醒并返回 `true`。
    pub(crate) async fn sleep(&self, duration: Duration) -> bool {
        if self.is_triggered() {
            return true;
        }
        tokio::select! {
            biased;
            _ = self.cancelled() => true,
            _ = tokio::time::sleep(duration) => false,
        }
    }
}

/// 停机前可中断的写事务开启。仅在尚未执行任何写操作前调用。
pub(crate) async fn begin_immediate_cancellable(
    pool: &sqlx::SqlitePool,
    shutdown: &Shutdown,
) -> std::result::Result<Option<sqlx::Transaction<'static, sqlx::Sqlite>>, sqlx::Error> {
    if shutdown.is_triggered() {
        return Ok(None);
    }
    tokio::select! {
        biased;
        _ = shutdown.cancelled() => Ok(None),
        res = pool.begin_with("BEGIN IMMEDIATE") => {
            let tx = res?;
            if shutdown.is_triggered() {
                let _ = tx.rollback().await;
                return Ok(None);
            }
            Ok(Some(tx))
        }
    }
}

/// 正常停机导致的操作中断标记，用于区分真实故障与有序退出。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShutdownInterrupted;

impl fmt::Display for ShutdownInterrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("operation interrupted by shutdown")
    }
}

impl StdError for ShutdownInterrupted {}

/// 使用非 `Interrupted` 的 I/O 错误包装停机中断，避免 `std::io::copy` 无限重试导致忙转。
pub(crate) fn shutdown_io_error() -> io::Error {
    io::Error::other(ShutdownInterrupted)
}

/// 仅对实际 `taleshelf worker` 进程初始化有界非阻塞 stderr 日志线程与脱敏 panic hook。
/// 非 worker 命令不调用此入口，保持原有行为不变。
pub(crate) fn init_worker_logging() {
    install_worker_panic_hook();
    init_worker_stderr();
}

/// 仅对实际 `taleshelf worker` 进程安装固定安全摘要的 panic hook，
/// 在 Tokio 捕获前阻止默认 hook 将源码位置与任意 panic 载荷写入 stderr。
pub(crate) fn install_worker_panic_hook() {
    std::panic::set_hook(Box::new(|_| {
        emit_worker_line("worker_event op=worker_panic reason=panic");
        flush_worker_logs_timeout(Duration::from_millis(50));
    }));
}

fn ensure_single_link_regular(meta: &std::fs::Metadata) -> io::Result<()> {
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            WorkerOpError::ExpectedRegularFile,
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                WorkerOpError::ExpectedRegularFile,
            ));
        }
    }
    Ok(())
}

/// 非阻塞打开并校验心跳路径为单链接普通文件且大小受限，拒绝符号链接、硬链接、FIFO 及其他特殊文件。
pub(crate) fn read_heartbeat_regular(path: &Path) -> io::Result<(std::fs::Metadata, Vec<u8>)> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?
    };
    #[cfg(not(unix))]
    let file = {
        let meta = std::fs::symlink_metadata(path)?;
        ensure_single_link_regular(&meta)?;
        std::fs::File::open(path)?
    };
    let meta = file.metadata()?;
    ensure_single_link_regular(&meta)?;
    if meta.len() > HEARTBEAT_MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "worker heartbeat too large",
        ));
    }
    let mut buf = Vec::with_capacity(HEARTBEAT_MAX_BYTES as usize);
    file.take(HEARTBEAT_MAX_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() > HEARTBEAT_MAX_BYTES as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "worker heartbeat too large",
        ));
    }
    Ok((meta, buf))
}

/// 非阻塞写入当前进程 PID 到单链接普通心跳文件：先以不截断、不跟随符号链接、非阻塞方式打开并验证
/// 文件类型与单链接属性，再覆盖内容并修剪尾长，避免阻塞在无读者 FIFO 或破坏符号链接/硬链接目标。
pub(crate) fn write_own_heartbeat(path: &Path) -> io::Result<()> {
    let own_pid = std::process::id().to_string();
    write_heartbeat_regular(path, own_pid.as_bytes())
}

fn write_heartbeat_regular(path: &Path, payload: &[u8]) -> io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?
    };
    #[cfg(not(unix))]
    let mut file = {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            ensure_single_link_regular(&meta)?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?
    };
    let meta = file.metadata()?;
    ensure_single_link_regular(&meta)?;
    file.write_all(payload)?;
    file.set_len(payload.len() as u64)?;
    Ok(())
}

/// 带脱敏错误去重与限频的心跳写入器，避免心跳路径不可用时每次轮询无节制刷屏。
#[derive(Clone, Default)]
pub(crate) struct HeartbeatWriter {
    last_error: Arc<Mutex<Option<(ErrorSummary, Instant)>>>,
}

impl HeartbeatWriter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn touch(&self, path: &Path) {
        let _ = self.touch_with_cooldown(path, HEARTBEAT_ERROR_LOG_COOLDOWN);
    }

    fn touch_with_cooldown(&self, path: &Path, cooldown: Duration) -> Option<String> {
        match write_own_heartbeat(path) {
            Ok(()) => {
                let mut guard = self.last_error.lock().unwrap_or_else(|e| e.into_inner());
                *guard = None;
                None
            }
            Err(err) => {
                let summary = classify_error(&err);
                let should_log = {
                    let mut guard = self.last_error.lock().unwrap_or_else(|e| e.into_inner());
                    let now = Instant::now();
                    let emit_now = match guard.as_ref() {
                        None => true,
                        Some((prev, at)) => prev != &summary || now.duration_since(*at) >= cooldown,
                    };
                    if emit_now {
                        *guard = Some((summary, now));
                    }
                    emit_now
                };
                if should_log {
                    let line = format_error_line("worker_heartbeat", None, &err);
                    emit(&line);
                    Some(line)
                } else {
                    None
                }
            }
        }
    }
}

/// 仅在心跳路径为单链接普通文件、内容与当前进程 PID 完全一致且删除前身份匹配时移除，
/// 拒绝跟随符号链接、拒绝硬链接、避免阻塞在特殊文件上，且不误删其他进程的心跳。
pub(crate) fn remove_own_heartbeat(path: &Path) {
    let Ok((meta, buf)) = read_heartbeat_regular(path) else {
        return;
    };
    let own_pid = std::process::id().to_string();
    if buf != own_pid.as_bytes() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(current) = std::fs::symlink_metadata(path) else {
            return;
        };
        if ensure_single_link_regular(&current).is_err()
            || current.dev() != meta.dev()
            || current.ino() != meta.ino()
        {
            return;
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    let _ = std::fs::remove_file(path);
}

struct LogQueue {
    lines: VecDeque<String>,
    dropped: u64,
    writing: bool,
}

struct WorkerLogger {
    queue: Mutex<LogQueue>,
    has_work: Condvar,
    drained: Condvar,
}

static WORKER_LOGGER: OnceLock<Option<Arc<WorkerLogger>>> = OnceLock::new();

fn init_worker_stderr() {
    let _ = WORKER_LOGGER.get_or_init(|| {
        let state = Arc::new(WorkerLogger {
            queue: Mutex::new(LogQueue {
                lines: VecDeque::with_capacity(64),
                dropped: 0,
                writing: false,
            }),
            has_work: Condvar::new(),
            drained: Condvar::new(),
        });
        let worker_state = Arc::clone(&state);
        match std::thread::Builder::new()
            .name("worker-stderr".into())
            .spawn(move || run_stderr_writer(worker_state))
        {
            Ok(_) => Some(state),
            Err(_) => None,
        }
    });
}

fn format_bounded_line(line: &str) -> String {
    let max_payload = LOG_LINE_MAX_BYTES - 1;
    let payload = if line.len() <= max_payload {
        line
    } else {
        let mut end = max_payload;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        &line[..end]
    };
    let mut out = String::with_capacity(payload.len() + 1);
    out.push_str(payload);
    out.push('\n');
    out
}

enum WriteStatus {
    Ok,
    Blocked,
    Error,
}

#[cfg(unix)]
fn write_stderr_bounded(mut bytes: &[u8], timeout_ms: i32) -> WriteStatus {
    let deadline =
        (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms as u64));
    let mut zero_timeout_eintr = 0usize;
    while !bytes.is_empty() {
        let wait_ms = match deadline {
            Some(dl) => dl
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32,
            None => 0,
        };
        let mut pfd = libc::pollfd {
            fd: libc::STDERR_FILENO,
            events: libc::POLLOUT,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if rc == 0 {
            return WriteStatus::Blocked;
        }
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                if deadline.is_some_and(|dl| Instant::now() >= dl) {
                    return WriteStatus::Blocked;
                }
                if deadline.is_none() {
                    zero_timeout_eintr += 1;
                    if zero_timeout_eintr >= 4 {
                        return WriteStatus::Blocked;
                    }
                }
                continue;
            }
            return WriteStatus::Error;
        }
        if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            return WriteStatus::Error;
        }
        if (pfd.revents & libc::POLLOUT) == 0 {
            return WriteStatus::Blocked;
        }
        // 单次写入严格小于 Linux PIPE_BUF (4096)，且不改动继承/共享 FD 的 O_NONBLOCK 标志。
        let chunk = &bytes[..bytes.len().min(LOG_LINE_MAX_BYTES)];
        let written = unsafe {
            libc::write(
                libc::STDERR_FILENO,
                chunk.as_ptr().cast::<libc::c_void>(),
                chunk.len(),
            )
        };
        if written > 0 {
            bytes = &bytes[written as usize..];
            continue;
        }
        if written == 0 {
            return WriteStatus::Error;
        }
        match io::Error::last_os_error().kind() {
            io::ErrorKind::Interrupted => {
                if deadline.is_some_and(|dl| Instant::now() >= dl) {
                    return WriteStatus::Blocked;
                }
                if deadline.is_none() {
                    zero_timeout_eintr += 1;
                    if zero_timeout_eintr >= 4 {
                        return WriteStatus::Blocked;
                    }
                }
            }
            io::ErrorKind::WouldBlock => return WriteStatus::Blocked,
            _ => return WriteStatus::Error,
        }
    }
    WriteStatus::Ok
}

#[cfg(not(unix))]
fn write_stderr_bounded(bytes: &[u8], _timeout_ms: i32) -> WriteStatus {
    match io::Write::write_all(&mut io::stderr(), bytes) {
        Ok(()) => WriteStatus::Ok,
        Err(_) => WriteStatus::Error,
    }
}

fn run_stderr_writer(state: Arc<WorkerLogger>) {
    let mut blocked_until: Option<Instant> = None;
    loop {
        let (line, pending_dropped) = {
            let mut q = state.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(line) = q.lines.pop_front() {
                    q.writing = true;
                    let dropped = if blocked_until.is_none_or(|until| Instant::now() >= until) {
                        std::mem::take(&mut q.dropped)
                    } else {
                        0
                    };
                    break (line, dropped);
                }
                if q.writing {
                    q.writing = false;
                    state.drained.notify_all();
                }
                q = state.has_work.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };

        let timeout_ms = if blocked_until.is_some_and(|until| Instant::now() < until) {
            0
        } else {
            LOG_POLL_TIMEOUT_MS
        };

        let mut blocked = false;
        let mut restored_dropped = 0u64;
        if pending_dropped > 0 {
            let notice = format!("worker_event op=worker_log_dropped dropped={pending_dropped}\n");
            match write_stderr_bounded(notice.as_bytes(), timeout_ms) {
                WriteStatus::Ok => {}
                WriteStatus::Blocked => {
                    blocked = true;
                    restored_dropped = pending_dropped;
                }
                WriteStatus::Error => {}
            }
        }
        if !blocked
            && matches!(
                write_stderr_bounded(line.as_bytes(), timeout_ms),
                WriteStatus::Blocked
            )
        {
            blocked = true;
        }

        if blocked {
            blocked_until = Some(Instant::now() + LOG_BLOCKED_COOLDOWN);
            let mut q = state.queue.lock().unwrap_or_else(|e| e.into_inner());
            let backlog = q.lines.len() as u64;
            q.lines.clear();
            q.dropped = q
                .dropped
                .saturating_add(restored_dropped)
                .saturating_add(1)
                .saturating_add(backlog);
            q.writing = false;
            state.drained.notify_all();
        } else {
            blocked_until = None;
            let mut q = state.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.lines.is_empty() {
                q.writing = false;
                state.drained.notify_all();
            }
        }
    }
}

fn emit_worker_line(line: &str) {
    let formatted = format_bounded_line(line);
    if let Some(logger) = WORKER_LOGGER.get().and_then(Option::as_ref) {
        let mut q = logger.queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.lines.len() >= LOG_QUEUE_MAX_LINES {
            q.lines.pop_front();
            q.dropped = q.dropped.saturating_add(1);
        }
        q.lines.push_back(formatted);
        logger.has_work.notify_one();
    } else {
        let _ = write_stderr_bounded(formatted.as_bytes(), LOG_POLL_TIMEOUT_MS);
    }
}

pub(crate) fn flush_worker_logs() {
    flush_worker_logs_timeout(LOG_FLUSH_TIMEOUT);
}

pub(crate) fn flush_worker_logs_timeout(timeout: Duration) {
    let Some(logger) = WORKER_LOGGER.get().and_then(Option::as_ref) else {
        return;
    };
    let deadline = Instant::now() + timeout;
    let mut q = logger.queue.lock().unwrap_or_else(|e| e.into_inner());
    while !q.lines.is_empty() || q.writing {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let (guard, waited) = logger
            .drained
            .wait_timeout(q, remaining)
            .unwrap_or_else(|e| e.into_inner());
        q = guard;
        if waited.timed_out() {
            break;
        }
    }
}

/// 供 worker 可达的既有诊断输出复用，保证不抛错、不阻塞停机且有界。
pub(crate) fn log_raw(line: &str) {
    emit_worker_line(line);
}

/// 供维护、备份与清理路径使用的结构化内部错误，避免过早字符串化丢失类别。
#[derive(Debug)]
pub(crate) enum WorkerOpError {
    InvalidWorkerSlots,
    InvalidDatabasePath,
    InvalidMediaRoot,
    BatchControl {
        code: &'static str,
    },
    KeyringUnavailable,
    InvalidAudioEntry,
    SnapshotMissing {
        user_message: String,
        detail: &'static str,
        io_kind: Option<io::ErrorKind>,
        errno: Option<i32>,
    },
    ManifestTooLarge,
    InvalidBackupName,
    InvalidScratchId,
    InvalidSnapshotPath,
    InvalidSnapshotMediaPath,
    InvalidSnapshotArtifactPath,
    ExpectedRegularFile,
}

impl WorkerOpError {
    pub(crate) fn snapshot_missing(
        user_message: String,
        detail: &'static str,
        cause: &(dyn StdError + 'static),
    ) -> Self {
        let (io_kind, errno) = extract_io_info(cause);
        Self::SnapshotMissing {
            user_message,
            detail,
            io_kind,
            errno,
        }
    }
}

impl fmt::Display for WorkerOpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkerSlots => f.write_str("worker slots must be between 1 and 64"),
            Self::InvalidDatabasePath => f.write_str("database path must be valid UTF-8"),
            Self::InvalidMediaRoot => f.write_str("media root must be valid UTF-8"),
            Self::BatchControl { code } => write!(f, "batch control recovery failed: {code}"),
            Self::KeyringUnavailable => f.write_str("keyring unavailable"),
            Self::InvalidAudioEntry => f.write_str("invalid audio entry"),
            Self::SnapshotMissing { user_message, .. } => f.write_str(user_message),
            Self::ManifestTooLarge => f.write_str("backup manifest exceeds 16 MiB"),
            Self::InvalidBackupName => f.write_str("invalid backup filename"),
            Self::InvalidScratchId => f.write_str("invalid backup scratch identity"),
            Self::InvalidSnapshotPath => f.write_str("invalid snapshot path"),
            Self::InvalidSnapshotMediaPath => f.write_str("invalid snapshot media path"),
            Self::InvalidSnapshotArtifactPath => f.write_str("invalid snapshot artifact path"),
            Self::ExpectedRegularFile => f.write_str("expected a regular file"),
        }
    }
}

impl StdError for WorkerOpError {}

pub(crate) fn is_shutdown_error(err: &(dyn StdError + 'static)) -> bool {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = current {
        if e.downcast_ref::<ShutdownInterrupted>().is_some() {
            return true;
        }
        if let Some(io_err) = e.downcast_ref::<io::Error>() {
            if let Some(inner) = io_err.get_ref() {
                if is_shutdown_error(inner) {
                    return true;
                }
            }
        }
        current = e.source();
    }
    false
}

/// 区分暂时的 SQLite 锁争用（SQLITE_BUSY / SQLITE_LOCKED / 连接池忙）与真实初始化故障。
pub(crate) fn is_transient_sqlite_lock(err: &(dyn StdError + 'static)) -> bool {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = current {
        if let Some(sqlx_err) = e.downcast_ref::<sqlx::Error>() {
            match sqlx_err {
                sqlx::Error::Database(db) => {
                    if db
                        .code()
                        .and_then(|c| c.parse::<i32>().ok())
                        .is_some_and(|code| matches!(code & 0xff, 5 | 6))
                    {
                        return true;
                    }
                }
                sqlx::Error::PoolTimedOut => return true,
                _ => {}
            }
        }
        current = e.source();
    }
    false
}

/// 仅接受标准小写连字符 UUID，拒绝任何非规范标识符。
pub(crate) fn canonical_uuid(raw: &str) -> Option<&str> {
    uuid::Uuid::parse_str(raw)
        .ok()
        .filter(|parsed| parsed.to_string() == raw)
        .map(|_| raw)
}

/// 全部字段均为编译期静态字符串或整数，结构上杜绝输出任意运行时错误文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ErrorSummary {
    pub kind: &'static str,
    pub detail: Option<&'static str>,
    pub sqlite_code: Option<i32>,
    pub io_kind: Option<&'static str>,
    pub errno: Option<i32>,
}

impl ErrorSummary {
    const fn simple(kind: &'static str, detail: Option<&'static str>) -> Self {
        Self {
            kind,
            detail,
            sqlite_code: None,
            io_kind: None,
            errno: None,
        }
    }
}

fn io_kind_name(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::NotFound => "not_found",
        io::ErrorKind::PermissionDenied => "permission_denied",
        io::ErrorKind::ConnectionRefused => "connection_refused",
        io::ErrorKind::ConnectionReset => "connection_reset",
        io::ErrorKind::ConnectionAborted => "connection_aborted",
        io::ErrorKind::NotConnected => "not_connected",
        io::ErrorKind::AddrInUse => "addr_in_use",
        io::ErrorKind::AddrNotAvailable => "addr_not_available",
        io::ErrorKind::BrokenPipe => "broken_pipe",
        io::ErrorKind::AlreadyExists => "already_exists",
        io::ErrorKind::WouldBlock => "would_block",
        io::ErrorKind::NotADirectory => "not_a_directory",
        io::ErrorKind::IsADirectory => "is_a_directory",
        io::ErrorKind::DirectoryNotEmpty => "directory_not_empty",
        io::ErrorKind::ReadOnlyFilesystem => "read_only_filesystem",
        io::ErrorKind::InvalidInput => "invalid_input",
        io::ErrorKind::InvalidData => "invalid_data",
        io::ErrorKind::TimedOut => "timed_out",
        io::ErrorKind::WriteZero => "write_zero",
        io::ErrorKind::StorageFull => "storage_full",
        io::ErrorKind::ResourceBusy => "resource_busy",
        io::ErrorKind::Deadlock => "deadlock",
        io::ErrorKind::CrossesDevices => "crosses_devices",
        io::ErrorKind::TooManyLinks => "too_many_links",
        io::ErrorKind::InvalidFilename => "invalid_filename",
        io::ErrorKind::FileTooLarge => "file_too_large",
        io::ErrorKind::Interrupted => "interrupted",
        io::ErrorKind::Unsupported => "unsupported",
        io::ErrorKind::UnexpectedEof => "unexpected_eof",
        io::ErrorKind::OutOfMemory => "out_of_memory",
        _ => "other",
    }
}

fn extract_io_info(err: &(dyn StdError + 'static)) -> (Option<io::ErrorKind>, Option<i32>) {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = current {
        if let Some(io_err) = e.downcast_ref::<io::Error>() {
            return (Some(io_err.kind()), io_err.raw_os_error());
        }
        if let Some(sqlx::Error::Io(io_err)) = e.downcast_ref::<sqlx::Error>() {
            return (Some(io_err.kind()), io_err.raw_os_error());
        }
        current = e.source();
    }
    (None, None)
}

pub(crate) fn classify_error(err: &(dyn StdError + 'static)) -> ErrorSummary {
    if is_shutdown_error(err) {
        return ErrorSummary::simple("shutdown", None);
    }
    let mut current: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = current {
        if let Some(op_err) = e.downcast_ref::<WorkerOpError>() {
            return match op_err {
                WorkerOpError::InvalidWorkerSlots => {
                    ErrorSummary::simple("invalid_config", Some("worker_slots"))
                }
                WorkerOpError::InvalidDatabasePath => {
                    ErrorSummary::simple("invalid_config", Some("database_path"))
                }
                WorkerOpError::InvalidMediaRoot => {
                    ErrorSummary::simple("invalid_config", Some("media_root"))
                }
                WorkerOpError::BatchControl { code } => {
                    ErrorSummary::simple("batch_control", Some(code))
                }
                WorkerOpError::KeyringUnavailable => {
                    ErrorSummary::simple("keyring_unavailable", None)
                }
                WorkerOpError::InvalidAudioEntry => {
                    ErrorSummary::simple("invalid_audio_entry", None)
                }
                WorkerOpError::SnapshotMissing {
                    detail,
                    io_kind,
                    errno,
                    ..
                } => ErrorSummary {
                    kind: "snapshot_missing",
                    detail: Some(detail),
                    sqlite_code: None,
                    io_kind: io_kind.map(io_kind_name),
                    errno: *errno,
                },
                WorkerOpError::ManifestTooLarge => ErrorSummary::simple("manifest_too_large", None),
                WorkerOpError::InvalidBackupName => {
                    ErrorSummary::simple("invalid_backup_name", None)
                }
                WorkerOpError::InvalidScratchId => ErrorSummary::simple("invalid_scratch_id", None),
                WorkerOpError::InvalidSnapshotPath
                | WorkerOpError::InvalidSnapshotMediaPath
                | WorkerOpError::InvalidSnapshotArtifactPath => {
                    ErrorSummary::simple("invalid_snapshot_path", None)
                }
                WorkerOpError::ExpectedRegularFile => {
                    ErrorSummary::simple("expected_regular_file", None)
                }
            };
        }
        if let Some(sqlx_err) = e.downcast_ref::<sqlx::Error>() {
            return classify_sqlx(sqlx_err);
        }
        if let Some(io_err) = e.downcast_ref::<io::Error>() {
            if let Some(inner) = io_err.get_ref() {
                if inner.downcast_ref::<WorkerOpError>().is_some() {
                    return classify_error(inner);
                }
            }
            return ErrorSummary {
                kind: "io",
                detail: None,
                sqlite_code: None,
                io_kind: Some(io_kind_name(io_err.kind())),
                errno: io_err.raw_os_error(),
            };
        }
        if let Some(join_err) = e.downcast_ref::<tokio::task::JoinError>() {
            let detail = if join_err.is_panic() {
                Some("panic")
            } else if join_err.is_cancelled() {
                Some("cancelled")
            } else {
                None
            };
            return ErrorSummary::simple("task_join", detail);
        }
        if e.downcast_ref::<tokio::time::error::Elapsed>().is_some() {
            return ErrorSummary::simple("timeout", None);
        }
        if let Some(req_err) = e.downcast_ref::<reqwest::Error>() {
            let detail = if req_err.is_timeout() {
                Some("timeout")
            } else if req_err.is_connect() {
                Some("connect")
            } else if req_err.is_status() {
                Some("status")
            } else if req_err.is_body() || req_err.is_decode() {
                Some("response")
            } else if req_err.is_request() {
                Some("request")
            } else {
                None
            };
            return ErrorSummary::simple("http", detail);
        }
        if e.downcast_ref::<serde_json::Error>().is_some() {
            return ErrorSummary::simple("json", None);
        }
        if e.downcast_ref::<uuid::Error>().is_some() {
            return ErrorSummary::simple("invalid_uuid", None);
        }
        if let Some(factory_err) = e.downcast_ref::<crate::tts::factory::Error>() {
            let detail = match factory_err {
                crate::tts::factory::Error::Connect => "connect",
                crate::tts::factory::Error::Timeout => "timeout",
                crate::tts::factory::Error::Transport => "transport",
                crate::tts::factory::Error::Http { .. } => "http",
                crate::tts::factory::Error::Protocol => "protocol",
                crate::tts::factory::Error::Integrity => "integrity",
                crate::tts::factory::Error::TooLarge => "too_large",
                crate::tts::factory::Error::Storage => "storage",
                crate::tts::factory::Error::InsufficientSpace => "storage_full",
                crate::tts::factory::Error::Configuration => "config",
                crate::tts::factory::Error::InvalidInput => "invalid_input",
            };
            return ErrorSummary::simple("factory", Some(detail));
        }
        if e.downcast_ref::<crate::audio::alignment::AudioIncomplete>()
            .is_some()
        {
            return ErrorSummary::simple("alignment_incomplete", None);
        }
        current = e.source();
    }
    ErrorSummary::simple("internal", None)
}

fn classify_sqlx(err: &sqlx::Error) -> ErrorSummary {
    match err {
        sqlx::Error::Database(db) => {
            let sqlite_code = db.code().and_then(|c| c.parse::<i32>().ok());
            let detail = match sqlite_code.map(|c| c & 0xff) {
                Some(5) => Some("busy"),
                Some(6) => Some("locked"),
                Some(13) => Some("storage_full"),
                Some(11) => Some("corrupt"),
                Some(10) => Some("ioerr"),
                Some(14) => Some("cantopen"),
                Some(8) => Some("readonly"),
                _ => match db.kind() {
                    sqlx::error::ErrorKind::UniqueViolation => Some("unique_violation"),
                    sqlx::error::ErrorKind::ForeignKeyViolation => Some("foreign_key_violation"),
                    sqlx::error::ErrorKind::NotNullViolation => Some("not_null_violation"),
                    sqlx::error::ErrorKind::CheckViolation => Some("check_violation"),
                    _ => None,
                },
            };
            ErrorSummary {
                kind: "sqlite",
                detail,
                sqlite_code,
                io_kind: None,
                errno: None,
            }
        }
        sqlx::Error::Io(io_err) => ErrorSummary {
            kind: "sqlite_io",
            detail: None,
            sqlite_code: None,
            io_kind: Some(io_kind_name(io_err.kind())),
            errno: io_err.raw_os_error(),
        },
        sqlx::Error::PoolTimedOut => ErrorSummary::simple("sqlite_pool", Some("pool_timed_out")),
        sqlx::Error::PoolClosed => ErrorSummary::simple("sqlite_pool", Some("pool_closed")),
        sqlx::Error::WorkerCrashed => ErrorSummary::simple("sqlite_worker", Some("worker_crashed")),
        sqlx::Error::RowNotFound => ErrorSummary::simple("sqlite", Some("row_not_found")),
        sqlx::Error::Decode(_)
        | sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnIndexOutOfBounds { .. } => ErrorSummary::simple("sqlite_decode", None),
        sqlx::Error::Protocol(_) => ErrorSummary::simple("sqlite_protocol", None),
        sqlx::Error::Configuration(_) => ErrorSummary::simple("sqlite_config", None),
        sqlx::Error::Migrate(_) => ErrorSummary::simple("sqlite_migrate", None),
        _ => ErrorSummary::simple("sqlite_other", None),
    }
}

pub(crate) fn format_error_line(
    op: &'static str,
    id: Option<&str>,
    err: &(dyn StdError + 'static),
) -> String {
    let summary = classify_error(err);
    let mut line = format!("worker_error op={op}");
    if let Some(valid_id) = id.and_then(canonical_uuid) {
        line.push_str(" id=");
        line.push_str(valid_id);
    }
    line.push_str(" err_kind=");
    line.push_str(summary.kind);
    if let Some(detail) = summary.detail {
        line.push_str(" detail=");
        line.push_str(detail);
    }
    if let Some(code) = summary.sqlite_code {
        use std::fmt::Write;
        let _ = write!(line, " sqlite_code={code}");
    }
    if let Some(io_kind) = summary.io_kind {
        line.push_str(" io_kind=");
        line.push_str(io_kind);
    }
    if let Some(errno) = summary.errno {
        use std::fmt::Write;
        let _ = write!(line, " errno={errno}");
    }
    line
}

pub(crate) fn format_task_exit_line(
    task: &'static str,
    slot: Option<usize>,
    reason: &'static str,
) -> String {
    use std::fmt::Write;
    let mut line = format!("worker_event op=worker_task_exit task={task}");
    if let Some(index) = slot {
        let _ = write!(line, " slot={index}");
    }
    line.push_str(" reason=");
    line.push_str(reason);
    line
}

pub(crate) fn format_event_line(
    op: &'static str,
    id: Option<&str>,
    reason: &'static str,
) -> String {
    let mut line = format!("worker_event op={op}");
    if let Some(valid_id) = id.and_then(canonical_uuid) {
        line.push_str(" id=");
        line.push_str(valid_id);
    }
    line.push_str(" reason=");
    line.push_str(reason);
    line
}

pub(crate) fn log_error(op: &'static str, id: Option<&str>, err: &(dyn StdError + 'static)) {
    emit(&format_error_line(op, id, err));
}

pub(crate) fn log_task_exit(task: &'static str, slot: Option<usize>, reason: &'static str) {
    emit(&format_task_exit_line(task, slot, reason));
}

pub(crate) fn log_event(op: &'static str, id: Option<&str>, reason: &'static str) {
    emit(&format_event_line(op, id, reason));
}

pub(crate) fn log_shutdown_signal(signal: &'static str) {
    emit(&format!("worker_event op=worker_shutdown signal={signal}"));
}

pub(crate) fn log_shutdown_count(op: &'static str, remaining: usize) {
    emit(&format!("worker_event op={op} remaining={remaining}"));
}

fn emit(line: &str) {
    emit_worker_line(line);
    #[cfg(test)]
    test_capture::record(line);
}

#[cfg(test)]
pub(crate) mod test_capture {
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    };

    type LogSink = (u64, Arc<Mutex<Vec<String>>>);
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    static LISTENERS: LazyLock<Mutex<Vec<LogSink>>> = LazyLock::new(|| Mutex::new(Vec::new()));

    pub(crate) fn record(line: &str) {
        if let Ok(guard) = LISTENERS.lock() {
            for (_, sink) in guard.iter() {
                if let Ok(mut buf) = sink.lock() {
                    buf.push(line.to_owned());
                }
            }
        }
    }

    pub(crate) struct LogCapture {
        id: u64,
        lines: Arc<Mutex<Vec<String>>>,
    }

    impl LogCapture {
        pub(crate) fn start() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let lines = Arc::new(Mutex::new(Vec::new()));
            LISTENERS.lock().unwrap().push((id, Arc::clone(&lines)));
            Self { id, lines }
        }

        pub(crate) fn snapshot(&self) -> Vec<String> {
            self.lines.lock().unwrap().clone()
        }
    }

    impl Drop for LogCapture {
        fn drop(&mut self) {
            if let Ok(mut guard) = LISTENERS.lock() {
                guard.retain(|(id, _)| *id != self.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Row;
    use std::sync::Arc;

    #[test]
    fn io_wrapped_and_non_canonical_id_logs_never_leak_sentinels() {
        let valid_id = "0f1e2d3c-4b5a-4968-8712-3456789abcde".to_string();
        let io_sentinel = "SENTINEL_IO_SECRET_PATH=/srv/private/token.key";
        let io_err = io::Error::new(io::ErrorKind::PermissionDenied, io_sentinel);
        let line = format_error_line("backup_scratch_cleanup", Some(&valid_id), &io_err);
        assert!(line.contains("op=backup_scratch_cleanup"), "{line}");
        assert!(line.contains(&format!("id={valid_id}")), "{line}");
        assert!(line.contains("err_kind=io"), "{line}");
        assert!(line.contains("io_kind=permission_denied"), "{line}");
        assert!(!line.contains("SENTINEL_IO_SECRET_PATH"), "{line}");
        assert!(!line.contains("token.key"), "{line}");

        let enospc = io::Error::from_raw_os_error(libc::ENOSPC);
        let line = format_error_line("tts_execute", Some("NON-CANONICAL-SECRET-ID"), &enospc);
        assert!(line.contains("op=tts_execute"), "{line}");
        assert!(
            !line.contains("id="),
            "non-canonical id must be omitted: {line}"
        );
        assert!(!line.contains("NON-CANONICAL"), "{line}");
        assert!(line.contains("err_kind=io"), "{line}");
        assert!(line.contains(&format!("errno={}", libc::ENOSPC)), "{line}");

        let upper_uuid = valid_id.to_uppercase();
        assert_eq!(canonical_uuid(&upper_uuid), None);
        assert_eq!(canonical_uuid(&valid_id), Some(valid_id.as_str()));

        let missing_sentinel = "SENTINEL_MEDIA_PATH/secret.mp3";
        let missing = WorkerOpError::snapshot_missing(
            format!("snapshot file missing or unsafe: {missing_sentinel}"),
            "file_unavailable",
            &io::Error::from_raw_os_error(libc::ENOENT),
        );
        // User-facing Display preserves missing media path; stderr log strips it.
        assert!(missing.to_string().contains(missing_sentinel));
        let log_line = format_error_line("backup_build", Some(&valid_id), &missing);
        assert!(log_line.contains("err_kind=snapshot_missing"), "{log_line}");
        assert!(log_line.contains("detail=file_unavailable"), "{log_line}");
        assert!(log_line.contains("io_kind=not_found"), "{log_line}");
        assert!(
            log_line.contains(&format!("errno={}", libc::ENOENT)),
            "{log_line}"
        );
        assert!(!log_line.contains(missing_sentinel), "{log_line}");

        let factory_err = crate::tts::factory::Error::InsufficientSpace;
        let line = format_error_line("factory_cleanup", None, &factory_err);
        assert!(line.contains("err_kind=factory"), "{line}");
        assert!(line.contains("detail=storage_full"), "{line}");

        let raw_sentinel_err: Box<dyn StdError + Send + Sync> =
            "https://secret.internal/api?token=SENTINEL_KEY".into();
        let line = format_error_line("tts_health", None, raw_sentinel_err.as_ref());
        assert!(line.contains("err_kind=internal"), "{line}");
        assert!(!line.contains("secret.internal"), "{line}");
        assert!(!line.contains("SENTINEL_KEY"), "{line}");

        let db_cfg = format_error_line("worker_startup", None, &WorkerOpError::InvalidDatabasePath);
        assert_eq!(
            db_cfg,
            "worker_error op=worker_startup err_kind=invalid_config detail=database_path"
        );
        let media_cfg = format_error_line("worker_startup", None, &WorkerOpError::InvalidMediaRoot);
        assert_eq!(
            media_cfg,
            "worker_error op=worker_startup err_kind=invalid_config detail=media_root"
        );
    }

    #[tokio::test]
    async fn sqlite_busy_and_extended_code_1811_are_classified_and_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();

        let short_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&db)
                    .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                    .busy_timeout(Duration::from_millis(80)),
            )
            .await
            .unwrap();
        let lock_tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let busy_err = short_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .expect_err("expected SQLITE_BUSY");
        assert!(is_transient_sqlite_lock(&busy_err));
        let busy_line = format_error_line("tts_claim", None, &busy_err);
        assert!(busy_line.contains("err_kind=sqlite"), "{busy_line}");
        assert!(busy_line.contains("detail=busy"), "{busy_line}");
        assert!(busy_line.contains("sqlite_code=5"), "{busy_line}");
        lock_tx.rollback().await.unwrap();
        short_pool.close().await;

        let sentinel = format!("SENTINEL_TRIGGER_USER_TEXT_{}", uuid::Uuid::new_v4());
        sqlx::query(&format!(
            "CREATE TRIGGER reject_setting BEFORE INSERT ON system_settings \
             WHEN NEW.key='sentinel_test' \
             BEGIN SELECT RAISE(ABORT, '{sentinel}'); END"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let trigger_err =
            sqlx::query("INSERT INTO system_settings(key,value_json) VALUES('sentinel_test','1')")
                .execute(&pool)
                .await
                .expect_err("expected SQLITE_CONSTRAINT_TRIGGER");
        assert!(!is_transient_sqlite_lock(&trigger_err));
        let id = uuid::Uuid::new_v4().to_string();
        let line = format_error_line("tts_recover", Some(&id), &trigger_err);
        assert!(line.contains("err_kind=sqlite"), "{line}");
        assert!(line.contains("sqlite_code=1811"), "{line}");
        assert!(line.contains(&format!("id={id}")), "{line}");
        assert!(!line.contains(&sentinel), "sentinel leaked: {line}");
    }

    struct ReleaseGateOnDrop(Arc<crate::tts::worker::TestGate>);
    impl Drop for ReleaseGateOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    async fn seed_tts_job(pool: &sqlx::SqlitePool, job_id: &str) {
        let user_id = uuid::Uuid::new_v4().to_string();
        let book_id = uuid::Uuid::new_v4().to_string();
        let chapter_id = uuid::Uuid::new_v4().to_string();
        let section_id = uuid::Uuid::new_v4().to_string();
        let rev_id = uuid::Uuid::new_v4().to_string();
        let provider_id = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES(?,'u1','u1','U1','x','admin',1,1)")
            .bind(&user_id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,?,'Book',1,1)")
            .bind(&book_id).bind(&user_id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,'Ch',0,1,1)")
            .bind(&chapter_id).bind(&book_id).execute(pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,?,'Sec',0,?,1,1)")
            .bind(&section_id).bind(&chapter_id).bind(&rev_id).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES(?,?,1,'合成测试文本',6,?,'paste',?,1)")
            .bind(&rev_id).bind(&section_id).bind("a".repeat(64)).bind(&user_id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','Fake','internal:',1,100,60,1,1)")
            .bind(&provider_id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,created_at_ms,updated_at_ms) VALUES(?,?,'fake','Fake','{\"max_input_chars\":100,\"count_rule\":\"chars\",\"timestamps\":\"none\",\"languages\":[\"zh\"]}','[]',1,1)")
            .bind(uuid::Uuid::new_v4().to_string()).bind(&provider_id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) VALUES(?,?,'section',?,?,?,?,'fake','fake','{}','queued',0,1,1)")
            .bind(job_id).bind(&user_id).bind(&book_id).bind(&section_id).bind(&rev_id).bind(&provider_id).execute(pool).await.unwrap();
    }

    async fn seed_alignment_job(
        pool: &sqlx::SqlitePool,
        media: &crate::files::Files,
        enable_stt: bool,
    ) -> String {
        let user_id = uuid::Uuid::new_v4().to_string();
        let book_id = uuid::Uuid::new_v4().to_string();
        let chapter_id = uuid::Uuid::new_v4().to_string();
        let section_id = uuid::Uuid::new_v4().to_string();
        let rev_id = uuid::Uuid::new_v4().to_string();
        let rend_id = uuid::Uuid::new_v4().to_string();
        let audio_rel = format!("audio/{book_id}/{section_id}/{rend_id}.mp3");
        media.write_atomic(&audio_rel, b"synthetic-audio").unwrap();

        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES(?,'u1','u1','U1','x','admin',1,1)")
            .bind(&user_id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,?,'Book',1,1)")
            .bind(&book_id).bind(&user_id).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,'Ch',0,1,1)")
            .bind(&chapter_id).bind(&book_id).execute(pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,?,'Sec',0,?,1,1)")
            .bind(&section_id).bind(&chapter_id).bind(&rev_id).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES(?,?,1,'合成正文',4,?,'paste',?,1)")
            .bind(&rev_id).bind(&section_id).bind("a".repeat(64)).bind(&user_id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) VALUES(?,?,?,?,'fake','Fake','fake','Fake','fake','Fake','{}',?,15,1000,'[{\"start_char\":0,\"end_char\":4,\"start_ms\":0,\"end_ms\":1000}]',?,1)")
            .bind(&rend_id).bind(&book_id).bind(&section_id).bind(&rev_id).bind(&audio_rel).bind(&user_id).execute(pool).await.unwrap();
        sqlx::query("UPDATE rendition_alignments SET status='queued',next_attempt_at_ms=0 WHERE rendition_id=?")
            .bind(&rend_id).execute(pool).await.unwrap();
        if enable_stt {
            sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://127.0.0.1:9999',health_status='ok' WHERE singleton=1")
                .execute(pool)
                .await
                .unwrap();
        }
        rend_id
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn worker_normal_shutdown_exits_cleanly_with_success_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());

        let mut worker = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker.backup_root = Some(dir.path().join("backups"));
        worker.heartbeat_path = Some(dir.path().join("heartbeat"));
        worker.shutdown_grace = Duration::from_secs(2);

        let (controller, shutdown) = Shutdown::channel();
        let handle = tokio::spawn(worker.run_until(2, shutdown));

        let started = std::time::Instant::now();
        controller.trigger();
        let outcome = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("worker shutdown timed out")
            .unwrap();
        assert!(outcome.clean, "all worker tasks should drain cleanly");
        assert!(
            outcome.exit_success(),
            "normal shutdown must succeed with exit code 0"
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn worker_panic_hook_and_subtask_panic_real_stderr_and_abnormal_exit() {
        let sentinel = format!("SENTINEL_PANIC_PAYLOAD_{}", uuid::Uuid::new_v4());
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worker_ops::tests::worker_panic_hook_subprocess_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("TALESHELF_TEST_PANIC_SENTINEL", &sentinel)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "subprocess helper failed: stdout={stdout}\nstderr={stderr}"
        );
        assert!(
            stderr.contains("worker_event op=worker_panic reason=panic"),
            "missing worker_panic summary on real stderr: {stderr}"
        );
        assert!(
            stderr.contains("op=worker_task_exit task=injected_panic_task reason=panic"),
            "missing task panic exit event on real stderr: {stderr}"
        );
        assert!(
            stderr.contains("op=worker_shutdown_complete remaining=0"),
            "missing shutdown complete event on real stderr: {stderr}"
        );
        assert!(
            !stderr.contains(&sentinel),
            "panic payload leaked to real stderr: {stderr}"
        );
        assert!(
            !stderr.contains("panicked at"),
            "default Rust panic hook output leaked to real stderr: {stderr}"
        );
    }

    #[ignore]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn worker_panic_hook_subprocess_helper() {
        let sentinel = std::env::var("TALESHELF_TEST_PANIC_SENTINEL")
            .unwrap_or_else(|_| "SENTINEL_PANIC_PAYLOAD_DEFAULT".into());
        install_worker_panic_hook();

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let heartbeat_path = dir.path().join("heartbeat");
        std::fs::write(&heartbeat_path, std::process::id().to_string()).unwrap();

        let mut worker = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker.backup_root = Some(dir.path().join("backups"));
        worker.heartbeat_path = Some(heartbeat_path.clone());
        worker.shutdown_grace = Duration::from_secs(2);

        let (_controller, shutdown) = Shutdown::channel();
        let panic_msg = sentinel.clone();
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            worker.run_until_with_test_task(2, shutdown, "injected_panic_task", async move {
                panic!("{panic_msg}");
            }),
        )
        .await
        .expect("worker should drain automatically after critical task panic");

        assert!(outcome.clean, "remaining tasks should drain cleanly");
        assert!(
            outcome.abnormal_exit && !outcome.exit_success(),
            "critical subtask panic must produce non-zero exit outcome"
        );
        assert!(
            !heartbeat_path.exists(),
            "heartbeat file must not remain healthy after fatal subtask panic"
        );
        pool.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn worker_unexpected_subtask_exit_stops_claims_and_clears_heartbeat() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let heartbeat_path = dir.path().join("heartbeat");
        std::fs::write(&heartbeat_path, std::process::id().to_string()).unwrap();

        let mut worker = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker.backup_root = Some(dir.path().join("backups"));
        worker.heartbeat_path = Some(heartbeat_path.clone());
        worker.shutdown_grace = Duration::from_secs(2);

        let (_controller, shutdown) = Shutdown::channel();
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            worker.run_until_with_test_task(1, shutdown, "injected_unexpected_exit", async {}),
        )
        .await
        .expect("worker should drain after unexpected subtask exit");

        assert!(outcome.clean);
        assert!(outcome.abnormal_exit && !outcome.exit_success());
        assert!(
            !heartbeat_path.exists(),
            "heartbeat must be removed on unexpected subtask exit"
        );
        assert!(crate::health::worker(&heartbeat_path).is_err());
    }

    #[test]
    fn tts_execute_and_pipeline_sanitize_non_canonical_multiline_id_on_real_stderr() {
        let raw_id = "SENTINEL_RAW_JOB_ID\nFORGED_LOG_INJECTION=1";
        let canonical_id = uuid::Uuid::new_v4().to_string();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worker_ops::tests::tts_raw_id_log_subprocess_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("TALESHELF_TTS_TIMINGS", "1")
            .env("TALESHELF_TEST_RAW_JOB_ID", raw_id)
            .env("TALESHELF_TEST_CANONICAL_JOB_ID", &canonical_id)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "subprocess helper failed: stdout={stdout}\nstderr={stderr}"
        );
        assert!(
            !stderr.contains("SENTINEL_RAW_JOB_ID") && !stderr.contains("FORGED_LOG_INJECTION"),
            "non-canonical multiline job ID leaked to real stderr: {stderr}"
        );
        assert!(
            stderr.contains("TTS synthesize: chunk=0"),
            "expected sanitized TTS synthesize line without non-canonical job ID: {stderr}"
        );
        assert!(
            stderr.contains("TTS pipeline done=1 checked=0 sending=true in_flight=2"),
            "expected sanitized TTS pipeline water line without non-canonical job ID: {stderr}"
        );
        assert!(
            stderr.contains("TTS pipeline chunk=0 attempt=0 stage="),
            "expected sanitized TTS pipeline stage line without non-canonical job ID: {stderr}"
        );
        assert!(
            stderr.contains(&format!("TTS synthesize: job={canonical_id} chunk=0")),
            "canonical UUID job ID must remain preserved for monitor checks: {stderr}"
        );
    }

    #[ignore]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tts_raw_id_log_subprocess_helper() {
        let raw_id = std::env::var("TALESHELF_TEST_RAW_JOB_ID").unwrap();
        let canonical_id = std::env::var("TALESHELF_TEST_CANONICAL_JOB_ID").unwrap();

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        seed_tts_job(&pool, &raw_id).await;

        let mut worker = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker.fake_enabled = true;
        worker.test_emit_pipeline_water(&raw_id);
        let claimed = worker.claim().await.unwrap();
        assert_eq!(claimed.as_deref(), Some(raw_id.as_str()));
        worker.execute(&raw_id).await.unwrap();

        // Also verify canonical UUID job emits the original job=<uuid> format.
        let dir2 = tempfile::tempdir().unwrap();
        let db2 = dir2.path().join("app.sqlite");
        crate::db::migrate(&db2).await.unwrap();
        let pool2 = crate::db::open_checked(&db2).await.unwrap();
        let media2 = Arc::new(crate::files::Files::open(&dir2.path().join("media")).unwrap());
        seed_tts_job(&pool2, &canonical_id).await;
        let mut worker2 = crate::tts::worker::Worker::new(pool2.clone(), media2);
        worker2.fake_enabled = true;
        assert_eq!(
            worker2.claim().await.unwrap().as_deref(),
            Some(canonical_id.as_str())
        );
        worker2.execute(&canonical_id).await.unwrap();

        pool.close().await;
        pool2.close().await;
    }

    #[tokio::test]
    async fn shutdown_during_sqlite_busy() -> Result<(), Box<dyn StdError + Send + Sync>> {
        use sqlx::{sqlite::SqliteConnectOptions, Connection as _, SqliteConnection};
        use std::ffi::{c_int, c_void};
        use tokio::sync::Notify;

        static BUSY: Notify = Notify::const_new();
        unsafe extern "C" {
            fn sqlite3_busy_handler(
                db: *mut c_void,
                callback: extern "C" fn(*mut c_void, c_int) -> c_int,
                context: *mut c_void,
            ) -> c_int;
        }
        extern "C" fn busy(_: *mut c_void, retries: c_int) -> c_int {
            // 只唤醒当前等待者，两轮之间不留通知。限速并限制重试，避免失败时阻塞线程。
            BUSY.notify_waiters();
            std::thread::sleep(Duration::from_millis(2));
            i32::from(retries < 5000)
        }

        let dir = tempfile::tempdir()?;
        let db = dir.path().join("busy.sqlite");
        crate::db::migrate(&db).await?;
        let opts = SqliteConnectOptions::new().filename(&db);
        let pool = crate::db::sqlite_pool_options(1)
            .connect_with(opts.clone())
            .await?;
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media"))?);
        let worker = crate::tts::worker::Worker::new(pool.clone(), media);
        seed_tts_job(&pool, "queued-job").await;
        let mut other = SqliteConnection::connect_with(&opts.busy_timeout(Duration::ZERO)).await?;
        sqlx::query("CREATE TABLE probe(n INTEGER)")
            .execute(&mut other)
            .await?;
        {
            let mut conn = pool.acquire().await?;
            sqlx::query("CREATE TEMP TABLE marker AS SELECT 1 AS n")
                .execute(&mut *conn)
                .await?;
            let mut handle = conn.lock_handle().await?;
            // SAFETY: lock_handle 独占此测试连接。回调只用静态通知，不借用上下文，
            // 不重入 SQLite，连接关闭时 SQLite 一并移除回调。
            let rc = unsafe {
                sqlite3_busy_handler(
                    handle.as_raw_handle().as_ptr().cast(),
                    busy,
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(rc, 0);
        }

        for claim in [false, true] {
            let writer = other.begin_with("BEGIN IMMEDIATE").await?;
            let (controller, shutdown) = Shutdown::channel();
            let cancel = async {
                BUSY.notified().await;
                controller.trigger();
            };
            let operation = async {
                if claim {
                    let (id, _) = worker.claim_with_wait_until(&shutdown).await.unwrap();
                    assert_eq!(id, None);
                } else {
                    let tx = begin_immediate_cancellable(&pool, &shutdown).await.unwrap();
                    assert!(tx.is_none());
                }
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(cancel, operation);
                // 取消已返回，SQLite 仍在重试，归还任务必须等到 BEGIN 完成。
                BUSY.notified().await;
                assert_eq!(pool.num_idle(), 0);
            })
            .await
            .expect("shutdown must finish while SQLite is waiting for the writer");
            writer.commit().await?;

            let mut conn = pool.acquire().await?;
            assert!(!conn.is_in_transaction());
            // 外部连接不等待写锁，若上一个 BEGIN 泄漏会立即报 SQLITE_BUSY。
            other
                .begin_with("BEGIN IMMEDIATE")
                .await?
                .rollback()
                .await?;
            let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
            sqlx::query("INSERT INTO probe VALUES (2)")
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            sqlx::query("INSERT INTO probe SELECT n FROM temp.marker")
                .execute(&mut *conn)
                .await
                .expect("the original connection must still support autocommit");
        }
        pool.close().await;
        let writes: Vec<i64> = sqlx::query_scalar("SELECT n FROM probe ORDER BY n")
            .fetch_all(&mut other)
            .await?;
        assert_eq!(writes, [1, 1, 2, 2]);
        let job: (String, Option<String>) =
            sqlx::query_as("SELECT status,lease_owner FROM tts_jobs WHERE id='queued-job'")
                .fetch_one(&mut other)
                .await?;
        assert_eq!(job, ("queued".into(), None));
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sqlite_pool_after_release_discards_cancelled_begin_without_dropping_clean_connections()
    {
        use sqlx::{sqlite::SqliteConnectOptions, Connection as _, SqliteConnection};
        use std::task::{Context, Poll, Waker};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("verify.sqlite");
        let opts = SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_millis(100));
        let pool = crate::db::sqlite_pool_options(1)
            .connect_with(opts.clone())
            .await
            .unwrap();
        sqlx::query("CREATE TABLE sample(i INTEGER)")
            .execute(&pool)
            .await
            .unwrap();
        let mut other = SqliteConnection::connect_with(&opts).await.unwrap();

        // 1. Prove clean connections are reused (not discarded on normal release):
        // SQLite TEMP tables are connection-scoped.
        {
            let mut conn = pool.acquire().await.unwrap();
            sqlx::query("CREATE TEMP TABLE conn_marker(x INTEGER)")
                .execute(&mut *conn)
                .await
                .unwrap();
            sqlx::query("INSERT INTO conn_marker VALUES(42)")
                .execute(&mut *conn)
                .await
                .unwrap();
            let tx = conn.begin_with("BEGIN IMMEDIATE").await.unwrap();
            tx.commit().await.unwrap();
        }
        let mut conn = pool.acquire().await.unwrap();
        let marker: i64 = sqlx::query_scalar("SELECT x FROM temp.conn_marker")
            .fetch_one(&mut *conn)
            .await
            .expect("normal release must reuse the same SQLite connection");
        assert_eq!(marker, 42);
        drop(conn);

        // 1b. Dropping normal read transactions (Transaction::drop queues async Rollback)
        // must wait via ping() before checking is_in_transaction() and reuse the connection
        // with zero rebuilds.
        for _ in 0..100 {
            let mut c = pool.acquire().await.unwrap();
            let marker: i64 = sqlx::query_scalar("SELECT x FROM temp.conn_marker")
                .fetch_one(&mut *c)
                .await
                .expect("normal dropped read transaction must not discard clean connection");
            assert_eq!(marker, 42);
            let mut tx = c.begin().await.unwrap();
            let _: i64 = sqlx::query_scalar("SELECT count(*) FROM sample")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            drop(tx);
            drop(c);
        }

        // Also verify with the real app pool (max_connections - 1 pinned -> 1 available).
        let app_db = dir.path().join("app_pool.sqlite");
        crate::db::migrate(&app_db).await.unwrap();
        let app_pool = crate::db::open_checked(&app_db).await.unwrap();
        let mut pinned = Vec::new();
        for _ in 1..app_pool.options().get_max_connections() {
            pinned.push(app_pool.acquire().await.unwrap());
        }
        let mut rebuilds = 0usize;
        for _ in 0..100 {
            let mut c = app_pool.acquire().await.unwrap();
            let present: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE type='table' AND name='keep_marker')",
            )
            .fetch_one(&mut *c)
            .await
            .unwrap();
            if !present {
                sqlx::query("CREATE TEMP TABLE keep_marker(i INTEGER)")
                    .execute(&mut *c)
                    .await
                    .unwrap();
                rebuilds += 1;
            }
            let mut tx = c.begin().await.unwrap();
            let _: i64 = sqlx::query_scalar("SELECT count(*) FROM system_settings")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            drop(tx);
            drop(c);
        }
        assert_eq!(
            rebuilds, 1,
            "app pool single connection should initialize TEMP marker once and never rebuild on drop(tx)"
        );
        drop(pinned);
        app_pool.close().await;

        let mut conn = pool.acquire().await.unwrap();

        // 2. Reproduce SQLx 0.8.6 cancellation after SQLite worker confirms BEGIN IMMEDIATE
        // while awaiting lock_handle(): conn.is_in_transaction() becomes true without a Transaction.
        struct SignalWaker {
            woken: Mutex<bool>,
            cv: Condvar,
        }
        impl std::task::Wake for SignalWaker {
            fn wake(self: Arc<Self>) {
                self.wake_by_ref();
            }
            fn wake_by_ref(self: &Arc<Self>) {
                *self.woken.lock().unwrap() = true;
                self.cv.notify_all();
            }
        }
        impl SignalWaker {
            fn new() -> Arc<Self> {
                Arc::new(Self {
                    woken: Mutex::new(false),
                    cv: Condvar::new(),
                })
            }
            fn wait_until(&self, deadline: Instant) -> bool {
                let mut woken = self.woken.lock().unwrap();
                while !*woken {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        return false;
                    };
                    let (guard, timeout) = self.cv.wait_timeout(woken, remaining).unwrap();
                    woken = guard;
                    if timeout.timed_out() {
                        return *woken;
                    }
                }
                true
            }
        }

        let signal = SignalWaker::new();
        let waker = Waker::from(signal.clone());
        let mut cx = Context::from_waker(&waker);
        let mut begin = conn.begin_with("BEGIN IMMEDIATE");
        assert!(matches!(begin.as_mut().poll(&mut cx), Poll::Pending));
        assert!(
            signal.wait_until(Instant::now() + Duration::from_secs(5)),
            "timed out waiting for SQLite worker to complete BEGIN IMMEDIATE"
        );
        // Second poll consumes the worker reply and parks in lock_handle() -> Pending.
        assert!(
            matches!(begin.as_mut().poll(&mut cx), Poll::Pending),
            "expected second poll to park in lock_handle() before Transaction creation"
        );
        drop(begin);
        assert!(
            conn.is_in_transaction(),
            "expected cancelled BEGIN IMMEDIATE to leave conn in_transaction=true"
        );
        drop(conn);

        // 3. Re-acquiring from the single-connection pool must yield a clean replacement
        // connection (after_release closed the dirty one), allowing independent writers
        // and persisting subsequent writes after pool close.
        let mut reused = pool.acquire().await.unwrap();
        assert!(
            !reused.is_in_transaction(),
            "reused connection must not inherit an uncommitted transaction"
        );
        assert!(
            sqlx::query("SELECT x FROM temp.conn_marker")
                .fetch_one(&mut *reused)
                .await
                .is_err(),
            "dirty connection must have been closed and replaced"
        );
        sqlx::query("INSERT INTO sample VALUES(1)")
            .execute(&mut *reused)
            .await
            .unwrap();
        sqlx::query("INSERT INTO sample VALUES(2)")
            .execute(&mut other)
            .await
            .expect("independent writer must not hit SQLITE_BUSY");
        drop(reused);
        pool.close().await;

        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sample")
            .fetch_one(&mut other)
            .await
            .unwrap();
        assert_eq!(count, 2, "writes on reused connection must persist");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tts_claim_stops_before_write_and_rolls_back_before_commit() {
        for before_commit in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("app.sqlite");
            crate::db::migrate(&db).await.unwrap();
            let pool = crate::db::open_checked(&db).await.unwrap();
            let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
            let job_id = uuid::Uuid::new_v4().to_string();
            seed_tts_job(&pool, &job_id).await;

            let gate = Arc::new(crate::tts::worker::TestGate::new());
            gate.arm();
            let _release = ReleaseGateOnDrop(gate.clone());
            let mut worker = crate::tts::worker::Worker::new(pool.clone(), media);
            if before_commit {
                worker.claim_before_commit_gate = Some(gate.clone());
            } else {
                worker.claim_before_write_gate = Some(gate.clone());
            }
            let (controller, shutdown) = Shutdown::channel();
            let task = tokio::spawn(async move { worker.claim_with_wait_until(&shutdown).await });

            tokio::time::timeout(Duration::from_secs(5), gate.entered())
                .await
                .expect("TTS claim should reach gate");
            controller.trigger();
            gate.release();

            let (claimed, _) = tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .expect("TTS claim should exit promptly after shutdown")
                .unwrap()
                .unwrap();
            assert_eq!(claimed, None, "must not return claimed job after shutdown");

            let row = sqlx::query("SELECT status,lease_owner FROM tts_jobs WHERE id=?")
                .bind(&job_id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(
                row.get::<&str, _>("status"),
                "queued",
                "before_commit={before_commit}: job must remain queued"
            );
            assert!(row.get::<Option<String>, _>("lease_owner").is_none());
            pool.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn alignment_claim_stops_before_write_and_rolls_back_before_commit() {
        for before_commit in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("app.sqlite");
            crate::db::migrate(&db).await.unwrap();
            let pool = crate::db::open_checked(&db).await.unwrap();
            let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
            let rend_id = seed_alignment_job(&pool, &media, true).await;

            let gate = Arc::new(crate::tts::worker::TestGate::new());
            gate.arm();
            let _release = ReleaseGateOnDrop(gate.clone());
            let align_worker = crate::audio::alignment::Worker {
                pool: pool.clone(),
                files: media.clone(),
                fail_marker_sync: false,
            };
            let (controller, shutdown) = Shutdown::channel();
            let aw = align_worker.clone();
            let g = gate.clone();
            let task = tokio::spawn(async move {
                if before_commit {
                    aw.claim_configured_with_gates(&shutdown, None, Some(&g))
                        .await
                } else {
                    aw.claim_configured_with_gates(&shutdown, Some(&g), None)
                        .await
                }
            });

            tokio::time::timeout(Duration::from_secs(5), gate.entered())
                .await
                .expect("alignment claim should reach gate");
            controller.trigger();
            gate.release();

            let claimed = tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .expect("alignment claim should exit promptly after shutdown")
                .unwrap()
                .unwrap();
            assert!(
                claimed.is_none(),
                "must not return claimed alignment after shutdown"
            );

            let row = sqlx::query(
                "SELECT status,attempts,lease_owner FROM rendition_alignments WHERE rendition_id=?",
            )
            .bind(&rend_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(
                row.get::<&str, _>("status"),
                "queued",
                "before_commit={before_commit}: alignment must remain queued"
            );
            assert_eq!(row.get::<i64, _>("attempts"), 0);
            assert!(row.get::<Option<String>, _>("lease_owner").is_none());

            // Global single alignment slot must remain unblocked for the next worker.
            let next_claim = align_worker.claim_configured().await.unwrap();
            assert_eq!(
                next_claim.as_ref().map(|(c, _)| c.id.as_str()),
                Some(rend_id.as_str())
            );
            pool.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn worker_shutdown_preserves_active_tts_lease_against_early_preemption() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let job_id = uuid::Uuid::new_v4().to_string();
        seed_tts_job(&pool, &job_id).await;

        let gate = Arc::new(crate::tts::worker::TestGate::new());
        gate.arm();
        let _release = ReleaseGateOnDrop(gate.clone());
        let mut worker = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker.fake_enabled = true;
        worker.boundary_gate = Some(gate.clone());
        worker.backup_root = Some(dir.path().join("backups"));
        worker.heartbeat_path = Some(dir.path().join("heartbeat"));
        worker.shutdown_grace = Duration::from_millis(120);
        worker.shutdown_abort_drain = Duration::from_secs(1);

        let (controller, shutdown) = Shutdown::channel();
        let handle = tokio::spawn(worker.run_until(1, shutdown));

        // Wait until slot claimed the job and entered execution under a 60s lease.
        tokio::time::timeout(Duration::from_secs(5), gate.entered())
            .await
            .expect("worker should claim and pause inside execute");

        // Trigger shutdown while execution stays blocked past grace window.
        let started = std::time::Instant::now();
        controller.trigger();
        let outcome = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("worker should abort stuck execution after bounded grace")
            .unwrap();
        assert!(outcome.clean);
        assert!(outcome.exit_success());
        assert!(started.elapsed() < Duration::from_secs(1));

        // Old lease must remain intact and cannot be preempted early.
        let row =
            sqlx::query("SELECT status,lease_owner,lease_expires_at_ms FROM tts_jobs WHERE id=?")
                .bind(&job_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row.get::<&str, _>("status"), "running");
        assert!(row.get::<Option<String>, _>("lease_owner").is_some());
        assert!(row.get::<i64, _>("lease_expires_at_ms") > crate::auth::now_ms());

        let worker2 = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker2.recover().await.unwrap();
        assert_eq!(worker2.claim().await.unwrap(), None);

        // Once the 60s lease expires, the original recovery path restores it to queued.
        sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=? WHERE id=?")
            .bind(crate::auth::now_ms() - 1)
            .bind(&job_id)
            .execute(&pool)
            .await
            .unwrap();
        worker2.recover().await.unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM tts_jobs WHERE id=?")
            .bind(&job_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "queued");
        assert_eq!(
            worker2.claim().await.unwrap().as_deref(),
            Some(job_id.as_str())
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn alignment_shutdown_lock_wait_and_active_lease_safety() {
        use crate::audio::speech::{SpeechResult, SpeechTimestamper};
        use std::{future::Future, pin::Pin};

        struct BlockingStt {
            entered: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }
        impl SpeechTimestamper for BlockingStt {
            fn transcribe<'a>(
                &'a self,
                _: std::fs::File,
                _: &'a str,
            ) -> Pin<Box<dyn Future<Output = SpeechResult> + Send + 'a>> {
                Box::pin(async {
                    self.entered.notify_one();
                    self.release.notified().await;
                    Ok(vec![])
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let rend_id = seed_alignment_job(&pool, &media, false).await;

        let align_worker = crate::audio::alignment::Worker {
            pool: pool.clone(),
            files: media.clone(),
            fail_marker_sync: false,
        };

        // Part A: alignment recovery exits promptly on shutdown while waiting for media lock.
        let shared_lock = media.snapshot_guard().await.unwrap();
        let (controller, shutdown) = Shutdown::channel();
        let before_guard = Arc::new(tokio::sync::Notify::new());
        let aw = align_worker.clone();
        let bg = before_guard.clone();
        let rec_task =
            tokio::spawn(async move { aw.recover_batch_with_hook(0, &shutdown, Some(&bg)).await });
        tokio::time::timeout(Duration::from_secs(3), before_guard.notified())
            .await
            .expect("alignment recovery should reach media lock wait");
        let started = std::time::Instant::now();
        controller.trigger();
        tokio::time::timeout(Duration::from_secs(2), rec_task)
            .await
            .expect("alignment recovery should exit promptly on shutdown during lock wait")
            .unwrap()
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));
        drop(shared_lock);

        // Part B: cancelling an active alignment after grace preserves its 60s lease
        // so it cannot be preempted early, and recovers cleanly once expired.
        let claim = align_worker
            .claim()
            .await
            .unwrap()
            .expect("should claim alignment");
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let engine = Arc::new(BlockingStt {
            entered: entered.clone(),
            release: release.clone(),
        });
        let (controller2, shutdown2) = Shutdown::channel();
        let aw2 = align_worker.clone();
        let claim_clone = claim.clone();
        let engine_clone = engine.clone();
        let exec_task = tokio::spawn(async move {
            aw2.execute_until(&claim_clone, engine_clone.as_ref(), &shutdown2)
                .await
        });
        tokio::time::timeout(Duration::from_secs(3), entered.notified())
            .await
            .expect("alignment should enter transcription");
        controller2.trigger();
        exec_task.abort();
        let _ = exec_task.await;

        let row = sqlx::query(
            "SELECT status,attempts,lease_owner,lease_expires_at_ms FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&rend_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.get::<&str, _>("status"), "running");
        assert_eq!(row.get::<i64, _>("attempts"), 1);
        assert!(row.get::<Option<String>, _>("lease_owner").is_some());
        assert!(row.get::<i64, _>("lease_expires_at_ms") > crate::auth::now_ms());

        // Cannot be preempted while lease is still live.
        assert!(align_worker.claim().await.unwrap().is_none());
        align_worker.recover_batch(0).await.unwrap();
        let still_running: String =
            sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id=?")
                .bind(&rend_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(still_running, "running");

        // After 60s expiry, recovery returns it to queued without consuming an attempt.
        sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=? WHERE rendition_id=?")
            .bind(crate::auth::now_ms() - 1)
            .bind(&rend_id)
            .execute(&pool)
            .await
            .unwrap();
        align_worker.recover_batch(0).await.unwrap();
        let recovered = sqlx::query(
            "SELECT status,attempts,lease_owner FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&rend_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(recovered.get::<&str, _>("status"), "queued");
        assert_eq!(recovered.get::<i64, _>("attempts"), 0);
        assert!(recovered.get::<Option<String>, _>("lease_owner").is_none());
    }

    #[tokio::test]
    async fn worker_cleanup_preserves_sqlite_error_code_without_premature_stringification() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let user_id = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES(?,'u1','u1','U1','x','admin',1,1)")
            .bind(&user_id).execute(&pool).await.unwrap();
        let import_id = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO imports(id,owner_id,book_title,status,file_count,total_bytes,created_at_ms,updated_at_ms) VALUES(?,?,'Book','committed',1,10,1,1)")
            .bind(&import_id).bind(&user_id).execute(&pool).await.unwrap();
        let sentinel = format!("SENTINEL_IMPORT_CLEANUP_{}", uuid::Uuid::new_v4());
        sqlx::query(&format!(
            "CREATE TRIGGER fail_import_expire BEFORE DELETE ON imports \
             BEGIN SELECT RAISE(ABORT, '{sentinel}'); END"
        ))
        .execute(&pool)
        .await
        .unwrap();

        let worker = crate::tts::worker::Worker::new(pool.clone(), media);
        let err = worker
            .cleanup()
            .await
            .expect_err("expected import expire trigger error");
        let line = format_error_line("tts_cleanup", None, err.as_ref());
        assert!(line.contains("op=tts_cleanup"), "{line}");
        assert!(line.contains("err_kind=sqlite"), "{line}");
        assert!(line.contains("sqlite_code=1811"), "{line}");
        assert!(!line.contains(&sentinel), "sentinel leaked: {line}");
    }

    #[test]
    fn remove_own_heartbeat_removes_only_own_pid_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let own_hb = dir.path().join("own_hb");
        std::fs::write(&own_hb, std::process::id().to_string()).unwrap();
        remove_own_heartbeat(&own_hb);
        assert!(!own_hb.exists(), "own PID heartbeat should be removed");

        let other_hb = dir.path().join("other_hb");
        let other_pid = std::process::id().saturating_add(1).to_string();
        std::fs::write(&other_hb, &other_pid).unwrap();
        remove_own_heartbeat(&other_hb);
        assert!(
            other_hb.exists(),
            "heartbeat owned by another PID must never be removed"
        );
        assert_eq!(std::fs::read_to_string(&other_hb).unwrap(), other_pid);

        #[cfg(unix)]
        {
            let target = dir.path().join("target_hb");
            std::fs::write(&target, std::process::id().to_string()).unwrap();
            let link = dir.path().join("link_hb");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            remove_own_heartbeat(&link);
            assert!(
                link.symlink_metadata().is_ok(),
                "symlink must not be removed"
            );
            assert!(target.exists(), "symlink target must not be removed");

            let hard_target = dir.path().join("hard_target_hb");
            let own_pid = std::process::id().to_string();
            std::fs::write(&hard_target, &own_pid).unwrap();
            let hard_link = dir.path().join("hard_link_hb");
            std::fs::hard_link(&hard_target, &hard_link).unwrap();
            remove_own_heartbeat(&hard_link);
            assert!(hard_link.exists(), "hardlink path must be preserved");
            assert!(
                hard_target.exists(),
                "hardlink target path must be preserved"
            );
            assert_eq!(
                std::fs::read_to_string(&hard_target).unwrap(),
                own_pid,
                "hardlink target content must be preserved"
            );

            let fifo = dir.path().join("fifo_hb");
            let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            let started = Instant::now();
            remove_own_heartbeat(&fifo);
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "remove_own_heartbeat must not block on a no-writer FIFO"
            );
            assert!(fifo.exists(), "FIFO must not be removed");
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_heartbeat_and_writer_reject_special_files_without_blocking_or_spam() {
        use std::os::unix::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let own_pid = std::process::id().to_string();

        // 1. Regular file creation and in-place overwrite with shorter content.
        let regular = dir.path().join("regular_hb");
        std::fs::write(&regular, "99999999999999999999").unwrap();
        write_own_heartbeat(&regular).unwrap();
        assert_eq!(std::fs::read_to_string(&regular).unwrap(), own_pid);

        // 2. Symlink rejection leaves symlink and target untouched.
        let sentinel_dir = dir.path().join("SENTINEL_HB_SECRET_DIR");
        std::fs::create_dir(&sentinel_dir).unwrap();
        let target = sentinel_dir.join("witness");
        std::fs::write(&target, "unchanged").unwrap();
        let link = sentinel_dir.join("heartbeat_link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_own_heartbeat(&link).is_err());
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "unchanged");

        // 2b. Hardlink rejection leaves both paths and witness content untouched.
        let hard_target = sentinel_dir.join("hard_witness");
        std::fs::write(&hard_target, "hardlink-unchanged").unwrap();
        let hard_link = sentinel_dir.join("heartbeat_hardlink");
        std::fs::hard_link(&hard_target, &hard_link).unwrap();
        let hard_err = write_own_heartbeat(&hard_link).expect_err("hardlink must be rejected");
        assert_eq!(hard_err.kind(), io::ErrorKind::InvalidInput);
        assert!(hard_link.exists() && hard_target.exists());
        assert_eq!(
            std::fs::read_to_string(&hard_target).unwrap(),
            "hardlink-unchanged"
        );

        // 3. No-reader FIFO is rejected immediately without blocking.
        let fifo = sentinel_dir.join("heartbeat_fifo");
        let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        let started = Instant::now();
        assert!(write_own_heartbeat(&fifo).is_err());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "write_own_heartbeat must not block on no-reader FIFO"
        );

        // 4. FIFO with an active non-blocking reader is also rejected before writing any bytes.
        let mut reader = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)
            .unwrap();
        let err = write_own_heartbeat(&fifo).expect_err("FIFO with reader must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let mut buf = [0u8; 32];
        match reader.read(&mut buf) {
            Ok(0) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            other => panic!("unexpected data written to FIFO: {other:?}"),
        }
        drop(reader);

        // 5. HeartbeatWriter rate-limits identical errors independently of global capture,
        // sanitizes emitted lines, and resets throttle state on recovery.
        let capture = test_capture::LogCapture::start();
        let writer = HeartbeatWriter::new();
        let mut emitted = Vec::new();
        for _ in 0..5 {
            if let Some(line) = writer.touch_with_cooldown(&link, Duration::from_secs(60)) {
                emitted.push(line);
            }
        }
        assert_eq!(
            emitted.len(),
            1,
            "repeated identical heartbeat write failures must be throttled: {emitted:?}"
        );
        assert!(
            emitted[0].contains("worker_error op=worker_heartbeat"),
            "{}",
            emitted[0]
        );
        assert!(
            !emitted[0].contains("SENTINEL_HB_SECRET_DIR")
                && !emitted[0].contains("heartbeat_link"),
            "heartbeat error log leaked path: {}",
            emitted[0]
        );
        let hard_line = writer
            .touch_with_cooldown(&hard_link, Duration::from_secs(60))
            .expect("distinct error summary must emit a new log line");
        assert!(
            hard_line.contains("worker_error op=worker_heartbeat")
                && hard_line.contains("err_kind=expected_regular_file"),
            "{hard_line}"
        );
        assert!(
            !hard_line.contains("SENTINEL_HB_SECRET_DIR")
                && !hard_line.contains("heartbeat_hardlink"),
            "hardlink error log leaked path: {hard_line}"
        );
        assert!(
            writer
                .touch_with_cooldown(&hard_link, Duration::from_secs(60))
                .is_none(),
            "repeated identical hardlink errors must be throttled"
        );
        // Recovery resets throttle state so a subsequent failure logs again.
        assert!(writer
            .touch_with_cooldown(&regular, Duration::from_secs(60))
            .is_none());
        let after_recovery = writer
            .touch_with_cooldown(&link, Duration::from_secs(60))
            .expect("failure after recovery must emit a fresh log line");
        assert_eq!(after_recovery, emitted[0]);

        let captured = capture.snapshot();
        assert!(
            captured.iter().any(|l| l == &emitted[0]) && captured.iter().any(|l| l == &hard_line),
            "emitted heartbeat errors must reach log output: {captured:?}"
        );
        assert!(
            captured
                .iter()
                .all(|l| !l.contains("SENTINEL_HB_SECRET_DIR")),
            "heartbeat error log leaked path to global output: {captured:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn single_thread_worker_with_fifo_or_symlink_heartbeat_shuts_down_promptly() {
        for mode in ["fifo", "symlink", "hardlink"] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("app.sqlite");
            crate::db::migrate(&db).await.unwrap();
            let pool = crate::db::open_checked(&db).await.unwrap();
            let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
            let hb = dir.path().join("heartbeat");
            let witness = dir.path().join("witness");
            if mode == "fifo" {
                let c_fifo = std::ffi::CString::new(hb.to_str().unwrap()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            } else if mode == "symlink" {
                std::fs::write(&witness, "unchanged").unwrap();
                std::os::unix::fs::symlink(&witness, &hb).unwrap();
            } else {
                std::fs::write(&witness, "unchanged").unwrap();
                std::fs::hard_link(&witness, &hb).unwrap();
            }

            let mut worker = crate::tts::worker::Worker::new(pool.clone(), media);
            worker.backup_root = Some(dir.path().join("backups"));
            worker.heartbeat_path = Some(hb.clone());
            worker.shutdown_grace = Duration::from_secs(2);

            let (controller, shutdown) = Shutdown::channel();
            let handle = tokio::spawn(worker.run_until(1, shutdown));
            tokio::time::sleep(Duration::from_millis(80)).await;

            assert!(
                crate::health::worker(&hb).is_err(),
                "{mode}: health check must fail for non-regular heartbeat"
            );

            let started = Instant::now();
            controller.trigger();
            let outcome = tokio::time::timeout(Duration::from_secs(3), handle)
                .await
                .expect("single-thread worker hung on shutdown")
                .unwrap();
            assert!(outcome.clean && outcome.exit_success());
            assert!(started.elapsed() < Duration::from_secs(2));

            if mode == "fifo" {
                assert!(hb.symlink_metadata().is_ok());
            } else if mode == "symlink" {
                assert!(hb.symlink_metadata().unwrap().file_type().is_symlink());
                assert_eq!(std::fs::read_to_string(&witness).unwrap(), "unchanged");
            } else {
                assert!(hb.exists() && witness.exists());
                assert_eq!(std::fs::read_to_string(&witness).unwrap(), "unchanged");
            }
            pool.close().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn worker_unclean_drain_exits_nonzero_and_clears_heartbeat() {
        assert!(!crate::tts::worker::RunOutcome {
            clean: false,
            abnormal_exit: false,
        }
        .exit_success());

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let heartbeat_path = dir.path().join("heartbeat");
        std::fs::write(&heartbeat_path, std::process::id().to_string()).unwrap();

        let mut worker = crate::tts::worker::Worker::new(pool.clone(), media.clone());
        worker.backup_root = Some(dir.path().join("backups"));
        worker.heartbeat_path = Some(heartbeat_path.clone());
        worker.shutdown_grace = Duration::from_millis(50);
        worker.shutdown_abort_drain = Duration::from_millis(80);

        let block_gate = Arc::new(crate::tts::worker::TestGate::new());
        block_gate.arm();
        let _release = ReleaseGateOnDrop(block_gate.clone());
        let task_gate = block_gate.clone();

        let (controller, shutdown) = Shutdown::channel();
        let handle = tokio::spawn(worker.run_until_with_test_task(
            1,
            shutdown,
            "injected_uninterruptible_poll",
            async move {
                // Block synchronously inside poll() so abort_all() cannot reclaim
                // the task before shutdown_abort_drain expires.
                task_gate.pause_blocking();
            },
        ));
        tokio::time::timeout(Duration::from_secs(3), block_gate.entered())
            .await
            .expect("injected task should enter blocking poll");
        controller.trigger();
        let outcome = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("worker should finish after abort drain deadline")
            .unwrap();
        block_gate.release();

        assert!(
            !outcome.clean,
            "timed-out abort drain must mark clean=false"
        );
        assert!(
            !outcome.exit_success(),
            "clean=false must not report exit success"
        );
        assert!(
            !heartbeat_path.exists(),
            "unclean shutdown must still clear own heartbeat"
        );
        pool.close().await;
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worker_timer_drop_during_panic_with_dev_full_stderr_does_not_abort() {
        let dev_full = std::fs::File::options()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worker_ops::tests::worker_timer_drop_dev_full_subprocess_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("TALESHELF_TTS_TIMINGS", "1")
            .stderr(std::process::Stdio::from(dev_full))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "Timer::drop during panic unwind with stderr=/dev/full must not abort: status={:?}",
            output.status
        );
    }

    #[cfg(target_os = "linux")]
    #[ignore]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn worker_timer_drop_dev_full_subprocess_helper() {
        init_worker_logging();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        let worker = crate::tts::worker::Worker::new(pool.clone(), media);
        let id = uuid::Uuid::new_v4().to_string();
        worker.test_timer_drop_during_unwind(&id);
        flush_worker_logs();
        pool.close().await;
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worker_logger_blocked_pipe_drops_bounded_and_reports_recovery() {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        let mut pipe_fds = [0 as libc::c_int; 2];
        assert_eq!(
            unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_CLOEXEC) },
            0
        );
        let read_end = unsafe { OwnedFd::from_raw_fd(pipe_fds[0]) };
        let write_end = unsafe { OwnedFd::from_raw_fd(pipe_fds[1]) };

        let orig_flags = unsafe { libc::fcntl(write_end.as_raw_fd(), libc::F_GETFL) };
        assert!(orig_flags >= 0);
        assert_eq!(
            unsafe {
                libc::fcntl(
                    write_end.as_raw_fd(),
                    libc::F_SETFL,
                    orig_flags | libc::O_NONBLOCK,
                )
            },
            0
        );
        let fill = [b'Z'; 4096];
        loop {
            let n = unsafe {
                libc::write(
                    write_end.as_raw_fd(),
                    fill.as_ptr().cast::<libc::c_void>(),
                    fill.len(),
                )
            };
            if n <= 0 {
                break;
            }
        }
        assert_eq!(
            unsafe {
                libc::fcntl(
                    write_end.as_raw_fd(),
                    libc::F_SETFL,
                    orig_flags & !libc::O_NONBLOCK,
                )
            },
            0
        );

        let dir = tempfile::tempdir().unwrap();
        let ready_file = dir.path().join("burst_done");
        let drained_file = dir.path().join("pipe_drained");
        let child_stderr = write_end.try_clone().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worker_ops::tests::worker_logger_blocked_pipe_subprocess_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("TALESHELF_TEST_BURST_DONE", &ready_file)
            .env("TALESHELF_TEST_PIPE_DRAINED", &drained_file)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::from(child_stderr))
            .spawn()
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready_file.exists() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("logger helper exited early: {status:?}");
            }
            assert!(Instant::now() < deadline, "logger burst blocked");
            std::thread::sleep(Duration::from_millis(15));
        }

        // Drain the prefilled bytes from the pipe while keeping it open, then signal child.
        let mut read_file = std::fs::File::from(read_end);
        let read_flags = unsafe { libc::fcntl(read_file.as_raw_fd(), libc::F_GETFL) };
        assert_eq!(
            unsafe {
                libc::fcntl(
                    read_file.as_raw_fd(),
                    libc::F_SETFL,
                    read_flags | libc::O_NONBLOCK,
                )
            },
            0
        );
        let mut trash = [0u8; 4096];
        loop {
            match read_file.read(&mut trash) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("drain read failed: {e}"),
            }
        }
        assert_eq!(
            unsafe {
                libc::fcntl(
                    read_file.as_raw_fd(),
                    libc::F_SETFL,
                    read_flags & !libc::O_NONBLOCK,
                )
            },
            0
        );
        std::fs::write(&drained_file, b"ok").unwrap();

        let status = child.wait().unwrap();
        assert!(status.success(), "logger helper failed: {status:?}");
        let flags_after = unsafe { libc::fcntl(write_end.as_raw_fd(), libc::F_GETFL) };
        assert_eq!(flags_after & libc::O_NONBLOCK, 0);
        drop(write_end);

        let mut recovered = String::new();
        read_file.read_to_string(&mut recovered).unwrap();
        assert!(
            recovered.contains("worker_event op=worker_log_dropped dropped="),
            "expected drop summary after pipe recovered, got: {recovered}"
        );
        assert!(
            recovered.contains("worker_event op=worker_shutdown_complete remaining=0"),
            "expected post-recovery line, got: {recovered}"
        );
    }

    #[cfg(target_os = "linux")]
    #[ignore]
    #[test]
    fn worker_logger_blocked_pipe_subprocess_helper() {
        init_worker_logging();
        let ready_file = std::env::var("TALESHELF_TEST_BURST_DONE").unwrap();
        let drained_file = std::env::var("TALESHELF_TEST_PIPE_DRAINED").unwrap();

        let started = Instant::now();
        for i in 0..400usize {
            log_shutdown_count("worker_shutdown_grace_elapsed", i);
        }
        // Enqueueing > LOG_QUEUE_MAX_LINES must stay non-blocking and bounded.
        assert!(started.elapsed() < Duration::from_secs(1));
        flush_worker_logs();
        std::fs::write(&ready_file, b"ok").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !Path::new(&drained_file).exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(15));
        }
        // Wait past LOG_BLOCKED_COOLDOWN so writer re-probes and emits dropped summary.
        std::thread::sleep(LOG_BLOCKED_COOLDOWN + Duration::from_millis(20));
        log_shutdown_count("worker_shutdown_complete", 0);
        flush_worker_logs();
    }
}
