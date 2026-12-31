#![cfg(target_os = "linux")]

use std::{
    ffi::{CString, OsString},
    fs::{self, File},
    io::Read,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::FileTypeExt,
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const WORKER_HEARTBEAT_PATH: &str = "/tmp/taleshelf-worker-heartbeat";
// Live worker CLI tests share the fixed production heartbeat path; serialize them
// so parallel test threads do not clobber each other's PID file.
static WORKER_CLI_LOCK: Mutex<()> = Mutex::new(());

struct HeartbeatPathGuard;

impl HeartbeatPathGuard {
    fn clear() {
        if fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_ok() {
            let _ = fs::remove_file(WORKER_HEARTBEAT_PATH);
        }
    }

    fn new() -> Self {
        Self::clear();
        Self
    }
}

impl Drop for HeartbeatPathGuard {
    fn drop(&mut self) {
        Self::clear();
    }
}

fn run_health_worker_bounded(timeout: Duration) -> ExitStatus {
    let mut child = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .args(["health", "worker"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn taleshelf health worker");
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().expect("try_wait failed") {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("taleshelf health worker did not finish within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

unsafe fn write_own_pid_to_heartbeat_pre_exec() -> std::io::Result<()> {
    let mut pid = libc::getpid();
    if pid <= 0 {
        return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
    }
    let mut digits = [0u8; 16];
    let mut start = digits.len();
    while pid > 0 {
        start -= 1;
        digits[start] = b'0' + (pid % 10) as u8;
        pid /= 10;
    }
    let slice = &digits[start..];
    let path = b"/tmp/taleshelf-worker-heartbeat\0";
    let fd = libc::open(
        path.as_ptr().cast::<libc::c_char>(),
        libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    );
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut off = 0;
    while off < slice.len() {
        let n = libc::write(
            fd,
            slice[off..].as_ptr().cast::<libc::c_void>(),
            slice.len() - off,
        );
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            libc::close(fd);
            return Err(err);
        }
        off += n as usize;
    }
    libc::close(fd);
    Ok(())
}

struct WorkerChild {
    child: Child,
    pid: u32,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    stderr_reader: Option<JoinHandle<()>>,
    exited: bool,
}

impl WorkerChild {
    fn spawn(cmd: &mut Command) -> Self {
        let mut child = cmd.spawn().expect("failed to spawn taleshelf worker");
        let pid = child.id();
        let stderr_buf = Arc::new(Mutex::new(Vec::new()));
        let stderr_reader = child.stderr.take().map(|mut pipe| {
            let buf = Arc::clone(&stderr_buf);
            std::thread::spawn(move || {
                let mut chunk = [0u8; 1024];
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .extend_from_slice(&chunk[..n]),
                    }
                }
            })
        });
        Self {
            child,
            pid,
            stderr_buf,
            stderr_reader,
            exited: false,
        }
    }

    fn wait_stderr_contains(&mut self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let buf = self.stderr_buf.lock().unwrap_or_else(|e| e.into_inner());
                if String::from_utf8_lossy(&buf).contains(needle) {
                    return;
                }
            }
            if let Some(status) = self.child.try_wait().expect("try_wait failed") {
                self.exited = true;
                let stderr = self.take_stderr();
                panic!(
                    "worker exited before stderr contained `{needle}` (pid={}, status={status:?}): {}",
                    self.pid,
                    String::from_utf8_lossy(&stderr)
                );
            }
            assert!(
                Instant::now() < deadline,
                "worker (pid={}) did not emit `{needle}` within {timeout:?}; stderr={}",
                self.pid,
                String::from_utf8_lossy(&self.stderr_buf.lock().unwrap_or_else(|e| e.into_inner()))
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn wait_ready_heartbeat(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let expected = self.pid.to_string();
        loop {
            if let Ok(content) = fs::read_to_string(WORKER_HEARTBEAT_PATH) {
                if content == expected {
                    return;
                }
            }
            if let Some(status) = self.child.try_wait().expect("try_wait failed") {
                self.exited = true;
                let stderr = self.take_stderr();
                panic!(
                    "worker exited before writing heartbeat (pid={}, status={status:?}): {}",
                    self.pid,
                    String::from_utf8_lossy(&stderr)
                );
            }
            assert!(
                Instant::now() < deadline,
                "worker (pid={}) did not write heartbeat within {timeout:?}",
                self.pid
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn send_signal(&self, sig: libc::c_int, name: &str) {
        let rc = unsafe { libc::kill(self.pid as libc::pid_t, sig) };
        assert_eq!(rc, 0, "failed to send signal {name} to pid {}", self.pid);
    }

    fn wait_bounded(&mut self, timeout: Duration) -> (ExitStatus, String) {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait failed") {
                self.exited = true;
                let stderr = self.take_stderr();
                return (status, String::from_utf8_lossy(&stderr).into_owned());
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                self.exited = true;
                let stderr = self.take_stderr();
                panic!(
                    "worker (pid={}) did not exit within {timeout:?}; stderr={}",
                    self.pid,
                    String::from_utf8_lossy(&stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn take_stderr(&mut self) -> Vec<u8> {
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        self.stderr_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for WorkerChild {
    fn drop(&mut self) {
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = true;
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        if fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_ok_and(|m| m.is_file())
            && fs::read_to_string(WORKER_HEARTBEAT_PATH).ok().as_deref()
                == Some(self.pid.to_string().as_str())
        {
            let _ = fs::remove_file(WORKER_HEARTBEAT_PATH);
        }
    }
}

fn migrate_temp_db(db: &Path) {
    let migrate = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .arg("migrate")
        .env("TALESHELF_DATABASE_PATH", db)
        .output()
        .unwrap();
    assert!(
        migrate.status.success(),
        "migrate failed: {}",
        String::from_utf8_lossy(&migrate.stderr)
    );
}

fn seed_file_deletion(db: &Path, rel_path: &str) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        use sqlx::{Connection, SqliteConnection};
        let mut conn =
            SqliteConnection::connect_with(&sqlx::sqlite::SqliteConnectOptions::new().filename(db))
                .await
                .unwrap();
        sqlx::query("INSERT INTO file_deletions(rel_path, queued_at_ms) VALUES(?, 1)")
            .bind(rel_path)
            .execute(&mut conn)
            .await
            .unwrap();
    });
}

fn count_file_deletions(db: &Path) -> i64 {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        use sqlx::{Connection, SqliteConnection};
        let mut conn =
            SqliteConnection::connect_with(&sqlx::sqlite::SqliteConnectOptions::new().filename(db))
                .await
                .unwrap();
        sqlx::query_scalar("SELECT COUNT(*) FROM file_deletions")
            .fetch_one(&mut conn)
            .await
            .unwrap()
    })
}

fn make_prefilled_blocking_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0 as libc::c_int; 2];
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    assert_eq!(rc, 0, "pipe2 failed");
    let read_end = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_end = unsafe { OwnedFd::from_raw_fd(fds[1]) };

    // Temporarily enable O_NONBLOCK only to fill the kernel pipe buffer to capacity,
    // then restore blocking mode so the child inherits a genuine blocking full pipe.
    let orig_flags = unsafe { libc::fcntl(write_end.as_raw_fd(), libc::F_GETFL) };
    assert!(orig_flags >= 0, "F_GETFL failed");
    assert_eq!(
        unsafe {
            libc::fcntl(
                write_end.as_raw_fd(),
                libc::F_SETFL,
                orig_flags | libc::O_NONBLOCK,
            )
        },
        0,
        "set O_NONBLOCK failed"
    );
    let chunk = [b'X'; 4096];
    let mut filled = 0usize;
    loop {
        let n = unsafe {
            libc::write(
                write_end.as_raw_fd(),
                chunk.as_ptr().cast::<libc::c_void>(),
                chunk.len(),
            )
        };
        if n > 0 {
            filled += n as usize;
            continue;
        }
        let err = std::io::Error::last_os_error();
        assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
        break;
    }
    assert!(filled > 0, "pipe buffer should hold at least one chunk");
    assert_eq!(
        unsafe {
            libc::fcntl(
                write_end.as_raw_fd(),
                libc::F_SETFL,
                orig_flags & !libc::O_NONBLOCK,
            )
        },
        0,
        "restore blocking mode failed"
    );
    (read_end, write_end)
}

#[test]
fn worker_startup_invalid_slots_exits_nonzero_with_sanitized_stderr() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    migrate_temp_db(&db);

    for bad_slots in ["SENTINEL_BAD_SLOTS\nINJECTED_LINE", "0", "65"] {
        let output = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
            .arg("worker")
            .env("TALESHELF_DATABASE_PATH", &db)
            .env("TALESHELF_MEDIA_ROOT", &media)
            .env("TALESHELF_BACKUP_ROOT", &backups)
            .env("TALESHELF_WORKER_SLOTS", bad_slots)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success(),
            "invalid slots `{bad_slots}` must exit non-zero"
        );
        assert!(
            stderr.contains(
                "worker_error op=worker_startup err_kind=invalid_config detail=worker_slots"
            ),
            "expected sanitized worker_startup error on stderr, got: {stderr}"
        );
        assert!(
            !stderr.contains("ParseIntError")
                && !stderr.contains("SENTINEL_BAD_SLOTS")
                && !stderr.contains("INJECTED_LINE"),
            "raw ParseIntError or env value leaked to stderr: {stderr}"
        );
    }
}

#[test]
fn worker_startup_missing_db_exits_nonzero_with_sanitized_stderr() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let sentinel_db = dir.path().join("SENTINEL_SECRET_DB_DIR/app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");

    let output = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .arg("worker")
        .env("TALESHELF_DATABASE_PATH", &sentinel_db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "missing db must exit non-zero");
    assert!(
        stderr.contains("worker_error op=worker_startup"),
        "expected structured worker_startup error on stderr, got: {stderr}"
    );
    assert!(
        !stderr.contains("SENTINEL_SECRET_DB_DIR") && !stderr.contains("Error:"),
        "database path or raw Debug error leaked to stderr: {stderr}"
    );
}

#[test]
fn worker_sigterm_and_sigint_exit_zero_with_structured_events() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    migrate_temp_db(&db);

    for (sig, expected_name) in [(libc::SIGTERM, "sigterm"), (libc::SIGINT, "sigint")] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
        cmd.arg("worker")
            .env("TALESHELF_DATABASE_PATH", &db)
            .env("TALESHELF_MEDIA_ROOT", &media)
            .env("TALESHELF_BACKUP_ROOT", &backups)
            .env("TALESHELF_WORKER_SLOTS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut worker = WorkerChild::spawn(&mut cmd);
        worker.wait_ready_heartbeat(Duration::from_secs(15));
        assert!(
            run_health_worker_bounded(Duration::from_secs(3)).success(),
            "{expected_name}: health worker must succeed for live worker heartbeat"
        );

        let started = Instant::now();
        worker.send_signal(sig, expected_name);
        let (status, stderr) = worker.wait_bounded(Duration::from_secs(10));
        let elapsed = started.elapsed();

        assert_eq!(
            status.code(),
            Some(0),
            "{expected_name} must exit with code 0; stderr={stderr}"
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "{expected_name} shutdown took too long: {elapsed:?}"
        );
        assert!(
            !Path::new(WORKER_HEARTBEAT_PATH).exists(),
            "{expected_name} clean exit must remove own heartbeat"
        );
        assert!(
            stderr.contains(&format!(
                "worker_event op=worker_shutdown signal={expected_name}"
            )),
            "missing shutdown signal log for {expected_name}: {stderr}"
        );
        assert!(
            stderr.contains("worker_event op=worker_shutdown_complete remaining=0"),
            "missing shutdown complete log for {expected_name}: {stderr}"
        );
    }
}

#[test]
fn worker_stderr_dev_full_signal_and_startup_exit_cleanly() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    migrate_temp_db(&db);

    // 1. Live worker receiving SIGTERM and SIGINT with stderr=/dev/full must exit 0 (not 101)
    // and clean up its heartbeat file.
    for (sig, name) in [(libc::SIGTERM, "sigterm"), (libc::SIGINT, "sigint")] {
        let dev_full = File::options().write(true).open("/dev/full").unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
        cmd.arg("worker")
            .env("TALESHELF_DATABASE_PATH", &db)
            .env("TALESHELF_MEDIA_ROOT", &media)
            .env("TALESHELF_BACKUP_ROOT", &backups)
            .env("TALESHELF_WORKER_SLOTS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::from(dev_full));

        let mut worker = WorkerChild::spawn(&mut cmd);
        worker.wait_ready_heartbeat(Duration::from_secs(15));
        worker.send_signal(sig, name);
        let (status, _) = worker.wait_bounded(Duration::from_secs(10));
        assert_eq!(
            status.code(),
            Some(0),
            "{name} with stderr=/dev/full must exit 0 without panic"
        );
        assert!(
            !Path::new(WORKER_HEARTBEAT_PATH).exists(),
            "{name} with stderr=/dev/full must remove own heartbeat"
        );
    }

    // 2. Startup failure with stderr=/dev/full must exit 1 (not 101).
    let dev_full = File::options().write(true).open("/dev/full").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::from(dev_full));
    let mut worker = WorkerChild::spawn(&mut cmd);
    let (status, _) = worker.wait_bounded(Duration::from_secs(10));
    assert_eq!(
        status.code(),
        Some(1),
        "startup failure with stderr=/dev/full must exit 1 without panic"
    );
}

#[test]
fn worker_stderr_blocked_pipe_signal_and_startup_exit_cleanly() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    migrate_temp_db(&db);

    // 1. Prefilled blocking pipe with unread reader: SIGTERM must still exit 0 promptly,
    // remove heartbeat, and leave the shared pipe FD blocking flag unchanged.
    let (_read_end, write_end) = make_prefilled_blocking_pipe();
    let child_stderr_fd = write_end.try_clone().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::from(child_stderr_fd));

    let mut worker = WorkerChild::spawn(&mut cmd);
    worker.wait_ready_heartbeat(Duration::from_secs(15));
    let started = Instant::now();
    worker.send_signal(libc::SIGTERM, "sigterm");
    let (status, _) = worker.wait_bounded(Duration::from_secs(5));
    assert_eq!(
        status.code(),
        Some(0),
        "SIGTERM with prefilled unread stderr pipe must exit 0"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "SIGTERM shutdown blocked on stderr pipe: {:?}",
        started.elapsed()
    );
    assert!(
        !Path::new(WORKER_HEARTBEAT_PATH).exists(),
        "SIGTERM with blocked stderr pipe must remove own heartbeat"
    );
    let flags_after = unsafe { libc::fcntl(write_end.as_raw_fd(), libc::F_GETFL) };
    assert!(flags_after >= 0, "F_GETFL after exit failed");
    assert_eq!(
        flags_after & libc::O_NONBLOCK,
        0,
        "worker must not mutate O_NONBLOCK on inherited/shared stderr FD"
    );

    // 2. Startup failure with the same prefilled unread pipe must exit 1 promptly.
    let child_stderr_fd2 = write_end.try_clone().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::from(child_stderr_fd2));
    let mut worker = WorkerChild::spawn(&mut cmd);
    let (status, _) = worker.wait_bounded(Duration::from_secs(5));
    assert_eq!(
        status.code(),
        Some(1),
        "startup failure with prefilled unread stderr pipe must exit 1 promptly"
    );
    let flags_after2 = unsafe { libc::fcntl(write_end.as_raw_fd(), libc::F_GETFL) };
    assert_eq!(
        flags_after2 & libc::O_NONBLOCK,
        0,
        "startup failure must not mutate O_NONBLOCK on inherited/shared stderr FD"
    );
}

#[test]
fn worker_startup_clears_stale_own_pid_and_preserves_other_pid() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    fs::create_dir_all(&media).unwrap();
    migrate_temp_db(&db);

    // 1. Invalid slots startup failure must already have cleared a stale same-PID heartbeat.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| write_own_pid_to_heartbeat_pre_exec());
    }
    let mut worker = WorkerChild::spawn(&mut cmd);
    let (status, _) = worker.wait_bounded(Duration::from_secs(5));
    assert!(!status.success(), "invalid slots must fail");
    assert!(
        fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_err(),
        "stale own-PID heartbeat must be cleared before config validation fails"
    );

    // 2. Startup failure must leave another PID's heartbeat untouched.
    fs::write(WORKER_HEARTBEAT_PATH, "9999999").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut worker = WorkerChild::spawn(&mut cmd);
    let (status, _) = worker.wait_bounded(Duration::from_secs(5));
    assert!(!status.success(), "invalid slots must fail");
    assert_eq!(
        fs::read_to_string(WORKER_HEARTBEAT_PATH).unwrap(),
        "9999999",
        "unrelated PID heartbeat must stay untouched"
    );
    HeartbeatPathGuard::clear();

    // 3. Rapid restart reusing PID while media init lock is held must clear stale heartbeat
    // before Files::open so health worker fails during init and passes once ready.
    let lock_path = media.join(".tmp-init.lock");
    let lock_file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX) },
        0
    );
    let canonical_lock = fs::canonicalize(&lock_path).unwrap();

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "1")
        .env("TOKIO_WORKER_THREADS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| write_own_pid_to_heartbeat_pre_exec());
    }
    let mut worker = WorkerChild::spawn(&mut cmd);
    let lock_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let fd_dir = format!("/proc/{}/fd", worker.pid);
        let reached_lock = fs::read_dir(&fd_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .any(|entry| fs::canonicalize(entry.path()).ok().as_ref() == Some(&canonical_lock));
        if reached_lock {
            break;
        }
        assert!(
            worker.child.try_wait().unwrap().is_none(),
            "worker exited before reaching media init lock"
        );
        assert!(
            Instant::now() < lock_deadline,
            "worker did not reach media/.tmp-init.lock within 5s"
        );
        std::thread::sleep(Duration::from_millis(15));
    }

    assert!(
        fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_err(),
        "stale own-PID heartbeat must already be removed while blocked in Files::open"
    );
    assert!(
        !run_health_worker_bounded(Duration::from_secs(3)).success(),
        "health worker must fail while worker is blocked in Files::open"
    );

    assert_eq!(
        unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_UN) },
        0
    );
    drop(lock_file);

    worker.wait_ready_heartbeat(Duration::from_secs(10));
    assert!(
        run_health_worker_bounded(Duration::from_secs(3)).success(),
        "health worker must succeed once worker finished startup"
    );
    worker.send_signal(libc::SIGTERM, "sigterm");
    let (status, _) = worker.wait_bounded(Duration::from_secs(5));
    assert_eq!(status.code(), Some(0));
    assert!(fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_err());
}

#[test]
fn restore_cli_preserves_directory_archive_error_message() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let media = dir.path().join("media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&media).unwrap();
    let archive = dir.path().join("archive.tar");
    fs::create_dir(&archive).unwrap();
    fs::write(dir.path().join("archive.tar.sha256"), "0".repeat(64)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .arg("restore")
        .arg("--archive")
        .arg(&archive)
        .arg("--state")
        .arg(&state)
        .arg("--media")
        .arg(&media)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: \"expected a regular file\"\n"
    );
}

#[test]
fn worker_single_thread_rejects_fifo_and_symlink_heartbeat_without_hanging() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    migrate_temp_db(&db);

    for mode in ["fifo", "symlink"] {
        HeartbeatPathGuard::clear();
        let witness = dir.path().join(format!("witness-{mode}"));
        if mode == "fifo" {
            let c_path = CString::new(WORKER_HEARTBEAT_PATH).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        } else {
            fs::write(&witness, "unchanged").unwrap();
            std::os::unix::fs::symlink(&witness, WORKER_HEARTBEAT_PATH).unwrap();
        }

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
        cmd.arg("worker")
            .env("TALESHELF_DATABASE_PATH", &db)
            .env("TALESHELF_MEDIA_ROOT", &media)
            .env("TALESHELF_BACKUP_ROOT", &backups)
            .env("TALESHELF_WORKER_SLOTS", "1")
            .env("TOKIO_WORKER_THREADS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut worker = WorkerChild::spawn(&mut cmd);
        worker.wait_stderr_contains("worker_error op=worker_heartbeat", Duration::from_secs(10));

        assert!(
            !run_health_worker_bounded(Duration::from_secs(3)).success(),
            "{mode}: health worker must fail non-blockingly"
        );

        let started = Instant::now();
        worker.send_signal(libc::SIGTERM, "sigterm");
        let (status, stderr) = worker.wait_bounded(Duration::from_secs(5));
        assert_eq!(
            status.code(),
            Some(0),
            "{mode}: single-thread worker must exit 0 on SIGTERM; stderr={stderr}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{mode}: shutdown took {:?}",
            started.elapsed()
        );
        assert_eq!(
            stderr.matches("worker_error op=worker_heartbeat").count(),
            1,
            "{mode}: expected deduplicated worker_heartbeat error on stderr, got: {stderr}"
        );
        assert!(
            !stderr.contains(WORKER_HEARTBEAT_PATH)
                && !stderr.contains(&witness.to_string_lossy().into_owned()),
            "{mode}: heartbeat error log leaked path: {stderr}"
        );

        let meta = fs::symlink_metadata(WORKER_HEARTBEAT_PATH).unwrap();
        if mode == "fifo" {
            assert!(meta.file_type().is_fifo(), "FIFO must remain untouched");
        } else {
            assert!(
                meta.file_type().is_symlink(),
                "symlink must remain untouched"
            );
            assert_eq!(
                fs::read_to_string(&witness).unwrap(),
                "unchanged",
                "symlink target content must remain unchanged"
            );
        }
    }
}

#[test]
fn worker_startup_non_utf8_paths_exit_nonzero_without_leak_or_cleanup() {
    let _guard = WORKER_CLI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _hb_guard = HeartbeatPathGuard::new();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");
    migrate_temp_db(&db);
    seed_file_deletion(&db, "covers/sentinel.jpg");

    fs::create_dir_all(media.join("covers")).unwrap();
    fs::write(media.join("covers/sentinel.jpg"), b"synthetic-cover").unwrap();

    let mut bad_media_bytes = dir.path().as_os_str().as_bytes().to_vec();
    bad_media_bytes.extend_from_slice(b"/SENTINEL_RAW_MEDIA_\xff");
    let bad_media = OsString::from_vec(bad_media_bytes);
    let bad_media_path = Path::new(&bad_media);
    fs::create_dir_all(bad_media_path.join("covers")).unwrap();
    fs::write(bad_media_path.join("covers/sentinel.jpg"), b"raw-cover").unwrap();

    let mut bad_db_dir_bytes = dir.path().as_os_str().as_bytes().to_vec();
    bad_db_dir_bytes.extend_from_slice(b"/SENTINEL_RAW_DB_\xff");
    let bad_db_dir = OsString::from_vec(bad_db_dir_bytes);
    fs::create_dir_all(&bad_db_dir).unwrap();
    let bad_db = Path::new(&bad_db_dir).join("app.sqlite");
    fs::hard_link(&db, &bad_db).unwrap();

    // 1. Non-UTF-8 TALESHELF_MEDIA_ROOT fails early with sanitized config error,
    // clears stale own-PID heartbeat, and runs no cleanup.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &db)
        .env("TALESHELF_MEDIA_ROOT", &bad_media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| write_own_pid_to_heartbeat_pre_exec());
    }
    let mut worker = WorkerChild::spawn(&mut cmd);
    let (status, stderr) = worker.wait_bounded(Duration::from_secs(5));
    assert_eq!(
        status.code(),
        Some(1),
        "non-UTF-8 media root must exit 1; stderr={stderr}"
    );
    assert!(
        stderr.contains("worker_error op=worker_startup err_kind=invalid_config detail=media_root"),
        "expected sanitized media_root startup error, got: {stderr}"
    );
    assert!(
        !stderr.contains("SENTINEL_RAW_MEDIA"),
        "raw media root leaked to stderr: {stderr}"
    );
    assert!(
        fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_err(),
        "stale own-PID heartbeat must be removed before failing"
    );
    assert_eq!(
        count_file_deletions(&db),
        1,
        "file_deletions queue must remain untouched on media_root config error"
    );
    assert!(media.join("covers/sentinel.jpg").exists());
    assert!(bad_media_path.join("covers/sentinel.jpg").exists());
    assert!(
        !bad_media_path.join("tmp").exists(),
        "media directory must not be initialized on config error"
    );

    // 2. Non-UTF-8 TALESHELF_DATABASE_PATH fails early with sanitized config error,
    // clears stale own-PID heartbeat, and runs no cleanup.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &bad_db)
        .env("TALESHELF_MEDIA_ROOT", &media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| write_own_pid_to_heartbeat_pre_exec());
    }
    let mut worker = WorkerChild::spawn(&mut cmd);
    let (status, stderr) = worker.wait_bounded(Duration::from_secs(5));
    assert_eq!(
        status.code(),
        Some(1),
        "non-UTF-8 database path must exit 1; stderr={stderr}"
    );
    assert!(
        stderr.contains(
            "worker_error op=worker_startup err_kind=invalid_config detail=database_path"
        ),
        "expected sanitized database_path startup error, got: {stderr}"
    );
    assert!(
        !stderr.contains("SENTINEL_RAW_DB"),
        "raw database path leaked to stderr: {stderr}"
    );
    assert!(
        fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_err(),
        "stale own-PID heartbeat must be removed before failing"
    );
    assert_eq!(
        count_file_deletions(&db),
        1,
        "file_deletions queue must remain untouched on database_path config error"
    );
    assert!(media.join("covers/sentinel.jpg").exists());
    assert!(
        !media.join("tmp").exists(),
        "media directory must not be initialized on database_path config error"
    );

    // 3. Valid UTF-8 paths (including Chinese characters) continue to work normally.
    let zh_db_dir = dir.path().join("中文库");
    let zh_media = dir.path().join("中文媒体");
    fs::create_dir_all(&zh_db_dir).unwrap();
    let zh_db = zh_db_dir.join("app.sqlite");
    migrate_temp_db(&zh_db);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_taleshelf"));
    cmd.arg("worker")
        .env("TALESHELF_DATABASE_PATH", &zh_db)
        .env("TALESHELF_MEDIA_ROOT", &zh_media)
        .env("TALESHELF_BACKUP_ROOT", &backups)
        .env("TALESHELF_WORKER_SLOTS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut worker = WorkerChild::spawn(&mut cmd);
    worker.wait_ready_heartbeat(Duration::from_secs(15));
    worker.send_signal(libc::SIGTERM, "sigterm");
    let (status, stderr) = worker.wait_bounded(Duration::from_secs(5));
    assert_eq!(
        status.code(),
        Some(0),
        "valid Chinese UTF-8 paths must run and exit cleanly; stderr={stderr}"
    );
    assert!(fs::symlink_metadata(WORKER_HEARTBEAT_PATH).is_err());
}
