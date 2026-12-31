#![cfg(target_os = "linux")]

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn worker_startup_invalid_slots_exits_nonzero_with_sanitized_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");

    let migrate = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .arg("migrate")
        .env("TALESHELF_DATABASE_PATH", &db)
        .output()
        .unwrap();
    assert!(
        migrate.status.success(),
        "migrate failed: {}",
        String::from_utf8_lossy(&migrate.stderr)
    );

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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let backups = dir.path().join("backups");

    let migrate = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .arg("migrate")
        .env("TALESHELF_DATABASE_PATH", &db)
        .output()
        .unwrap();
    assert!(
        migrate.status.success(),
        "migrate failed: {}",
        String::from_utf8_lossy(&migrate.stderr)
    );

    for (sig, expected_name) in [(libc::SIGTERM, "sigterm"), (libc::SIGINT, "sigint")] {
        let child = Command::new(env!("CARGO_BIN_EXE_taleshelf"))
            .arg("worker")
            .env("TALESHELF_DATABASE_PATH", &db)
            .env("TALESHELF_MEDIA_ROOT", &media)
            .env("TALESHELF_BACKUP_ROOT", &backups)
            .env("TALESHELF_WORKER_SLOTS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id() as libc::pid_t;

        // Wait until media/.tmp-init.lock exists, proving worker completed startup
        // and installed its signal handlers before we deliver SIGTERM/SIGINT.
        let lock_path = media.join(".tmp-init.lock");
        let ready_deadline = Instant::now() + Duration::from_secs(5);
        while !lock_path.exists() {
            assert!(
                Instant::now() < ready_deadline,
                "worker did not initialize media dir in time"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Brief yield so signal handler registration after Files::open completes.
        std::thread::sleep(Duration::from_millis(100));

        let started = Instant::now();
        let rc = unsafe { libc::kill(pid, sig) };
        assert_eq!(rc, 0, "failed to send signal {expected_name}");

        let output = child.wait_with_output().unwrap();
        let elapsed = started.elapsed();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{expected_name} must exit with code 0; stderr={stderr}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "{expected_name} shutdown took too long: {elapsed:?}"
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
