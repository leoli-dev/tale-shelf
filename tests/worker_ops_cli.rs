#![cfg(target_os = "linux")]

use std::{
    fs::{self, File},
    io::Read,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::Mutex,
    thread::JoinHandle,
    time::{Duration, Instant},
};

const WORKER_HEARTBEAT_PATH: &str = "/tmp/taleshelf-worker-heartbeat";
// Live worker CLI tests share the fixed production heartbeat path; serialize them
// so parallel test threads do not clobber each other's PID file.
static WORKER_CLI_LOCK: Mutex<()> = Mutex::new(());

struct WorkerChild {
    child: Child,
    pid: u32,
    stderr_reader: Option<JoinHandle<Vec<u8>>>,
    exited: bool,
}

impl WorkerChild {
    fn spawn(cmd: &mut Command) -> Self {
        let mut child = cmd.spawn().expect("failed to spawn taleshelf worker");
        let pid = child.id();
        let stderr_reader = child.stderr.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });
        Self {
            child,
            pid,
            stderr_reader,
            exited: false,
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
        self.stderr_reader
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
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
        if fs::read_to_string(WORKER_HEARTBEAT_PATH).ok().as_deref()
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
