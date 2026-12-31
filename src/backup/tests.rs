mod factory;
mod retirement;
use super::*;
async fn seed(pool: &SqlitePool, media: &crate::files::Files) {
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES('u','synthetic','synthetic','合成用户','unused','admin',1,1)").execute(pool).await.unwrap();
    media
        .write_atomic("covers/test.webp", b"synthetic-cover")
        .unwrap();
    sqlx::query("INSERT INTO books(id,owner_id,title,cover_path,created_at_ms,updated_at_ms) VALUES('b','u','合成书','covers/test.webp',1,1)").execute(pool).await.unwrap();
    sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES('c','b','合成章',0,1,1)").execute(pool).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms) VALUES('s','c','合成节',0,'r',1,1)").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES('r','s',1,'合成正文',4,?,'paste','u',1)").bind("a".repeat(64)).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    media
        .write_atomic("audio/test.mp3", b"synthetic-audio")
        .unwrap();
    sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) VALUES('a','b','s','r','fake','合成来源','fake','合成模型','fake','合成声音','{}','audio/test.mp3',15,1000,'[]','u',1)").execute(pool).await.unwrap();
    sqlx::query("INSERT INTO auth_sessions(id,user_id,token_hash,csrf_hash,auth_version,created_at_ms,expires_at_ms) VALUES('session','u',zeroblob(32),zeroblob(32),1,1,9999999999999)").execute(pool).await.unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('p','fake','合成来源','internal:',1,100,60,1,1)").execute(pool).await.unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) VALUES('j','u','section','b','s','r','p','fake','fake','{}','queued',0,1,1)").execute(pool).await.unwrap();
}
async fn queue(pool: &SqlitePool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
        .bind(&id)
        .bind(crate::auth::now_ms())
        .execute(pool)
        .await
        .unwrap();
    id
}
fn manifest(path: &Path) -> Manifest {
    let mut tar = tar::Archive::new(File::open(path).unwrap());
    for e in tar.entries().unwrap() {
        let mut e = e.unwrap();
        if e.path().unwrap() == Path::new("manifest.json") {
            let mut bytes = Vec::new();
            e.read_to_end(&mut bytes).unwrap();
            return serde_json::from_slice(&bytes).unwrap();
        }
    }
    panic!("manifest missing")
}

#[tokio::test]
async fn alignment_completed_marker_backup_uses_snapshot_generation_even_before_cleanup() {
    use crate::audio::{
        alignment,
        audio_timings::{AudioTimings, Granularity, Span},
    };
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    sqlx::query("UPDATE rendition_alignments SET status='done',granularity='word',artifacts_ready=1,generation=7,completed_generation=7,attempts=3").execute(&pool).await.unwrap();
    let claim = alignment::Claim {
        id: "a".into(),
        generation: 7,
        owner: String::new(),
    };
    let timings = AudioTimings::new(
        Granularity::Word,
        vec![Span::new(0, 4, 0., 1.)],
        Some(vec![Span::new(0, 4, 0., 1.)]),
    );
    let root = dir.path().join("backups");
    for partial in [false, true] {
        alignment::artifacts::write_generation(
            &media,
            "audio/test.mp3",
            "合成正文",
            &timings,
            &claim,
        )
        .unwrap();
        if partial {
            fs::remove_file(
                media
                    .resolve("audio/test.mp3.alignment-txn/journal.json")
                    .unwrap(),
            )
            .unwrap();
            fs::remove_file(media.resolve("audio/test.mp3.alignment-txn/new0").unwrap()).unwrap();
        }
        let id = queue(&pool).await;
        tick(&pool, &media, &root).await.unwrap();
        let row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(row.get::<&str, _>("status"), "ready");
        let archive = root.join(row.get::<String, _>("file_name"));
        let state = dir.path().join(format!("state-{partial}"));
        let target = dir.path().join(format!("media-{partial}"));
        fs::create_dir(&state).unwrap();
        fs::create_dir(&target).unwrap();
        restore(&archive, &state, &target).await.unwrap();
        let restored = crate::files::Files::open(&target).unwrap();
        assert_eq!(
            alignment::current(&restored, "audio/test.mp3"),
            Some(timings.clone())
        );
        let snap = crate::db::open_checked(&state.join("app.sqlite"))
            .await
            .unwrap();
        let completed: (String, i64, i64) = sqlx::query_as(
            "SELECT status,generation,attempts FROM rendition_alignments WHERE rendition_id='a'",
        )
        .fetch_one(&snap)
        .await
        .unwrap();
        assert_eq!(completed, ("done".into(), 7, 3));
        snap.close().await;
        alignment::artifacts::discard(&media, "audio/test.mp3").unwrap();
    }
    // A later force's marker cannot be accepted using the completed snapshot.
    alignment::artifacts::write_generation(
        &media,
        "audio/test.mp3",
        "合成正文",
        &timings,
        &alignment::Claim {
            generation: 8,
            ..claim
        },
    )
    .unwrap();
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");
}

#[tokio::test]
async fn alignment_three_sidecars_snapshot_restore_and_running_lease_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    use crate::audio::{
        alignment,
        audio_timings::{AudioTimings, Granularity, Span},
    };
    let timings = AudioTimings::new(
        Granularity::Word,
        vec![Span::new(0, 4, 0., 1.)],
        Some(
            (0..4)
                .map(|i| Span::new(i, i + 1, i as f64 / 4., (i + 1) as f64 / 4.))
                .collect(),
        ),
    );
    alignment::write_artifacts(&media, "audio/test.mp3", "合成正文", &timings).unwrap();
    // Durable word files, but the process died before its SQLite done/word
    // transaction committed. A backup must preserve the whole file generation.
    sqlx::query("UPDATE rendition_alignments SET status='running',granularity='chunk',artifacts_ready=1,attempts=2,last_error='stt offline',lease_owner='old',lease_expires_at_ms=9999999999999").execute(&pool).await.unwrap();
    let root = dir.path().join("backups");
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE id=?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let archive = root.join(name);
    let m = manifest(&archive);
    for suffix in alignment::SUFFIXES {
        assert!(m
            .files
            .iter()
            .any(|e| e.rel_path == format!("media/audio/test.mp3{suffix}")));
    }
    let state = dir.path().join("restored-state");
    let target = dir.path().join("restored-media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&target).unwrap();
    restore(&archive, &state, &target).await.unwrap();
    let restored = crate::files::Files::open(&target).unwrap();
    assert_eq!(
        alignment::current(&restored, "audio/test.mp3"),
        Some(timings.clone())
    );
    let pool = crate::db::open_checked(&state.join("app.sqlite"))
        .await
        .unwrap();
    let row = sqlx::query(
        "SELECT status,lease_owner,generation,attempts,last_error FROM rendition_alignments WHERE rendition_id='a'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "queued");
    assert!(row.get::<Option<String>, _>("lease_owner").is_none());
    assert_eq!(row.get::<i64, _>("generation"), 2);
    assert_eq!(row.get::<i64, _>("attempts"), 1);
    assert!(row.get::<Option<String>, _>("last_error").is_none());
    let worker = alignment::Worker {
        pool: pool.clone(),
        files: std::sync::Arc::new(restored),
        fail_marker_sync: false,
    };
    let claim = worker.claim().await.unwrap().unwrap();
    // Empty output would fail recognition. Recovery must adopt the complete
    // word generation without consulting recognition at all.
    worker
        .execute(&claim, &crate::audio::speech::FakeTimestamper(vec![]))
        .await
        .unwrap();
    let state: (String, String) = sqlx::query_as(
        "SELECT status,granularity FROM rendition_alignments WHERE rendition_id='a'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, ("done".into(), "word".into()));
    // Restoring a preexisting word triple never satisfies a new force job.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    alignment::enqueue(&mut tx, "a", true).await.unwrap();
    tx.commit().await.unwrap();
    let forced = worker.claim().await.unwrap().unwrap();
    assert!(forced.generation > claim.generation);
    worker
        .execute(&forced, &crate::audio::speech::FakeTimestamper(vec![]))
        .await
        .unwrap();
    let state: String =
        sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id='a'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        state, "failed",
        "new force invokes recognition and fails once on the empty result"
    );
    assert_eq!(
        alignment::current(&worker.files, "audio/test.mp3"),
        Some(timings)
    );
}

#[tokio::test]
async fn backup_refuses_corrupt_or_pending_declared_ready_triples() {
    for corrupt in [".timings.json", ".srt", ".vtt", ".alignment-txn"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
        seed(&pool, &media).await;
        let t = crate::audio::alignment::seed(
            "合成正文",
            "[{\"start_char\":0,\"end_char\":4,\"start_ms\":0,\"end_ms\":1000}]",
        );
        crate::audio::alignment::write_artifacts(&media, "audio/test.mp3", "合成正文", &t).unwrap();
        sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1")
            .execute(&pool)
            .await
            .unwrap();
        let target = media.resolve(&format!("audio/test.mp3{corrupt}")).unwrap();
        if corrupt == ".alignment-txn" {
            fs::create_dir(target).unwrap();
        } else {
            fs::write(target, if corrupt == ".vtt" { "WEBVTT" } else { "" }).unwrap();
        }
        let root = dir.path().join("backups");
        let id = queue(&pool).await;
        tick(&pool, &media, &root).await.unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "failed", "{corrupt}");
    }
}
fn evil_archive(path: &Path, entries: Vec<(&str, tar::EntryType, &[u8])>) {
    let mut tar = tar::Builder::new(File::create(path).unwrap());
    for (name, kind, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        tar.append(&header, bytes).unwrap();
    }
    tar.finish().unwrap();
    drop(tar);
    let hash = digest(File::open(path).unwrap()).unwrap().1;
    fs::write(
        path.with_extension("tar.sha256"),
        format!("{hash}  evil.tar\n"),
    )
    .unwrap();
}
#[tokio::test]
async fn restore_rejects_archive_traversal_links_duplicates_and_manifest_hash() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let media = dir.path().join("media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&media).unwrap();
    let archive = dir.path().join("evil.tar");
    for entries in [
        vec![("../escaped", tar::EntryType::Regular, b"x".as_slice())],
        vec![("/absolute", tar::EntryType::Regular, b"x".as_slice())],
        vec![("media/covers/link", tar::EntryType::Symlink, b"".as_slice())],
        vec![("media/covers/hard", tar::EntryType::Link, b"".as_slice())],
        vec![
            ("app.sqlite", tar::EntryType::Regular, b"x".as_slice()),
            ("app.sqlite", tar::EntryType::Regular, b"x".as_slice()),
        ],
        vec![(
            "media/audio/../escaped",
            tar::EntryType::Regular,
            b"x".as_slice(),
        )],
        vec![("media/tmp/upload", tar::EntryType::Regular, b"x".as_slice())],
    ] {
        evil_archive(&archive, entries);
        assert!(restore(&archive, &state, &media).await.is_err());
        assert!(fs::read_dir(&state).unwrap().next().is_none());
        assert!(fs::read_dir(&media).unwrap().next().is_none());
        assert!(!dir.path().join("escaped").exists());
    }
    let m = Manifest {
        format: FORMAT.into(),
        created_at_ms: 1,
        app_version: "test".into(),
        schema_version: 10,
        counts: BTreeMap::new(),
        files: vec![Entry {
            rel_path: "app.sqlite".into(),
            byte_size: 1,
            sha256: "0".repeat(64),
        }],
    };
    let bytes = serde_json::to_vec(&m).unwrap();
    evil_archive(
        &archive,
        vec![
            ("manifest.json", tar::EntryType::Regular, &bytes),
            ("app.sqlite", tar::EntryType::Regular, b"x"),
        ],
    );
    let error = restore(&archive, &state, &media)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("hash mismatch"), "{error}");
    assert!(fs::read_dir(&state).unwrap().next().is_none());
}
#[tokio::test]
async fn restore_rejects_nonempty_and_bad_hash() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let media = dir.path().join("media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&media).unwrap();
    fs::write(state.join("keep"), b"keep").unwrap();
    assert!(restore(&dir.path().join("bad.tar"), &state, &media)
        .await
        .is_err());
    assert_eq!(fs::read(state.join("keep")).unwrap(), b"keep");
    fs::remove_file(state.join("keep")).unwrap();
    fs::write(dir.path().join("bad.tar"), b"bad").unwrap();
    fs::write(dir.path().join("bad.tar.sha256"), "0".repeat(64)).unwrap();
    assert!(restore(&dir.path().join("bad.tar"), &state, &media)
        .await
        .unwrap_err()
        .to_string()
        .contains("SHA-256"));
    assert!(fs::read_dir(&state).unwrap().next().is_none());
}
#[test]
fn restore_cli_preserves_fixed_validation_messages_and_sanitized_classification() {
    for (err, expected) in [
        (
            WorkerOpError::ExpectedRegularFile,
            "expected a regular file",
        ),
        (
            WorkerOpError::InvalidSnapshotMediaPath,
            "invalid snapshot media path",
        ),
        (
            WorkerOpError::InvalidSnapshotArtifactPath,
            "invalid snapshot artifact path",
        ),
    ] {
        let boxed: Box<dyn std::error::Error + Send + Sync> = err.into();
        let cli = restore_cli_error(boxed);
        assert_eq!(format!("{cli:?}"), format!("{expected:?}"));
    }
    assert_eq!(
        crate::worker_ops::classify_error(&WorkerOpError::ExpectedRegularFile).kind,
        "expected_regular_file"
    );
    let media = crate::worker_ops::classify_error(&WorkerOpError::InvalidSnapshotMediaPath);
    let artifact = crate::worker_ops::classify_error(&WorkerOpError::InvalidSnapshotArtifactPath);
    assert_eq!(media.kind, "invalid_snapshot_path");
    assert_eq!(media, artifact);
}
#[tokio::test]
async fn restore_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    fs::create_dir(&root).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',1)")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    let (one, two) = tokio::join!(tick(&pool, &media, &root), tick(&pool, &media, &root));
    one.unwrap();
    two.unwrap();
    let name: String =
        sqlx::query_scalar("SELECT file_name FROM backups WHERE id=? AND status='ready'")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let state = dir.path().join("restored-state");
    // Linux tmpfs forces a different mount from the database staging area,
    // matching separate Docker state/media volumes rather than one temp dir.
    let separate_media = tempfile::tempdir_in("/dev/shm").unwrap();
    let target = separate_media.path().join("restored-media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&target).unwrap();
    restore(&root.join(name), &state, &target).await.unwrap();
    let restored = crate::db::open_checked(&state.join("app.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        counts(&pool).await.unwrap(),
        counts(&restored).await.unwrap()
    );
    assert_eq!(
        fs::read(target.join("audio/test.mp3")).unwrap(),
        b"synthetic-audio"
    );
    assert_eq!(
        fs::read(target.join("covers/test.webp")).unwrap(),
        b"synthetic-cover"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM auth_sessions")
            .fetch_one(&restored)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM tts_jobs WHERE id='j'")
            .fetch_one(&restored)
            .await
            .unwrap(),
        "canceled"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM backups")
            .fetch_one(&restored)
            .await
            .unwrap(),
        0
    );
}
#[tokio::test]
async fn restore_post_publication_io_errors_preserve_database_and_media() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("source.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("source-media")).unwrap();
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE id=?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    for phase in ["sync", "output"] {
        let state = dir.path().join(format!("state-{phase}"));
        let target = dir.path().join(format!("media-{phase}"));
        fs::create_dir(&state).unwrap();
        fs::create_dir(&target).unwrap();
        let error = restore_with_finalizer(&root.join(&name), &state, &target, |state, _| {
            assert!(state.join("app.sqlite").is_file());
            assert_eq!(fs::read(target.join("audio/test.mp3"))?, b"synthetic-audio");
            if phase == "sync" {
                // Ordinary narrow local IO failure at the final sync boundary.
                sync_dir(&state.join("absent-sync-target"))?;
            } else {
                sync_dir(state)?;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "injected counts output failure",
                )
                .into());
            }
            Ok(())
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("database published"), "{error}");
        assert!(error.contains("uncertain"), "{error}");
        assert!(error.contains("preserved"), "{error}");
        let restored = crate::db::open_checked(&state.join("app.sqlite"))
            .await
            .unwrap();
        assert_eq!(
            counts(&restored).await.unwrap(),
            counts(&pool).await.unwrap()
        );
        restored.close().await;
        assert_eq!(
            fs::read(target.join("audio/test.mp3")).unwrap(),
            b"synthetic-audio"
        );
        assert_eq!(
            fs::read(target.join("covers/test.webp")).unwrap(),
            b"synthetic-cover"
        );
        let hash = digest(regular(&state.join("app.sqlite")).unwrap()).unwrap();
        assert!(restore(&root.join(&name), &state, &target).await.is_err());
        assert_eq!(
            digest(regular(&state.join("app.sqlite")).unwrap()).unwrap(),
            hash
        );
        assert!(fs::read_dir(&state).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".restore-")));
        assert!(fs::read_dir(&target).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".restore-")));
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_valid_restores_have_one_owner() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("source.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let files = crate::files::Files::open(&dir.path().join("source-media")).unwrap();
    seed(&pool, &files).await;
    let root = dir.path().join("backups");
    let id = queue(&pool).await;
    tick(&pool, &files, &root).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE id=?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let archive = root.join(name);
    let state = dir.path().join("state");
    let separate = tempfile::tempdir_in("/dev/shm").unwrap();
    let media = separate.path().join("media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&media).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let (archive, state, media, barrier) = (
            archive.clone(),
            state.clone(),
            media.clone(),
            barrier.clone(),
        );
        tasks.push(tokio::task::spawn_blocking(move || {
            barrier.wait();
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(restore(&archive, &state, &media))
                .is_ok()
        }));
    }
    let a = tasks.remove(0).await.unwrap();
    let b = tasks.remove(0).await.unwrap();
    assert_ne!(a, b);
    let bytes = fs::read(state.join("app.sqlite")).unwrap();
    assert!(restore(&archive, &state, &media).await.is_err());
    assert_eq!(fs::read(state.join("app.sqlite")).unwrap(), bytes);
    assert_eq!(
        fs::read(media.join("audio/test.mp3")).unwrap(),
        b"synthetic-audio"
    );
    assert_eq!(
        fs::read(media.join("covers/test.webp")).unwrap(),
        b"synthetic-cover"
    );
    assert!(fs::read_dir(&state).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".restore")));
    // Losing ownership of either target must release the other claim and
    // leave existing staging untouched, including trailing-slash aliases.
    let lock = File::open(&media).unwrap();
    lock.try_lock_exclusive().unwrap();
    assert!(restore(&archive, &state, &media)
        .await
        .unwrap_err()
        .to_string()
        .contains("already owned"));
    File::open(&state).unwrap().try_lock_exclusive().unwrap();
    let stage = state.join(".restore-existing");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("keep"), b"keep").unwrap();
    assert!(Scratch::create(stage.clone()).is_err());
    assert_eq!(fs::read(stage.join("keep")).unwrap(), b"keep");
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&state, &alias).unwrap();
    assert!(restore_target(&alias.join("")).is_err());
    assert!(restore_target(Path::new(&format!("{}/", alias.display()))).is_err());
}
#[test]
fn publication_never_replaces_and_rollback_preserves_other_entries() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("stage");
    let target = dir.path().join("media");
    fs::create_dir_all(source.join("audio")).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("audio/new.mp3"), b"new").unwrap();
    let mut publication = Publication::default();
    publication.media(&source, &target).unwrap();
    assert!(!dir.path().join("app.sqlite").exists());
    // A normal late destination conflict cannot replace the destination.
    fs::write(dir.path().join("app.sqlite"), b"preexisting database").unwrap();
    fs::write(source.join("app.sqlite"), b"new database").unwrap();
    assert!(publish_new(&source.join("app.sqlite"), &dir.path().join("app.sqlite")).is_err());
    fs::write(target.join("keep"), b"keep").unwrap();
    fs::write(target.join("audio/keep.mp3"), b"other writer").unwrap();
    publication.rollback();
    assert!(!target.join("audio/new.mp3").exists());
    assert_eq!(
        fs::read(target.join("audio/keep.mp3")).unwrap(),
        b"other writer"
    );
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"keep");
    assert_eq!(
        fs::read(dir.path().join("app.sqlite")).unwrap(),
        b"preexisting database"
    );
}
#[tokio::test]
async fn backup_setup_failure_is_visible_retryable_and_fenced() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media_root = dir.path().join("media");
    let media = crate::files::Files::open(&media_root).unwrap();
    let root = dir.path().join("backups");
    fs::write(&root, b"ordinary setup conflict").unwrap();
    let id = queue(&pool).await;
    // A paused owner cannot be evicted by setup failure or elapsed time.
    let lease = media.backup_worker_guard().unwrap().unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "queued"
    );
    sqlx::query("UPDATE backups SET status='running' WHERE id=?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "running"
    );
    drop(lease);
    assert!(tick(&pool, &media, &root).await.is_err());
    let row = sqlx::query("SELECT status,error_message,finished_at_ms FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "failed");
    assert!(row.get::<&str, _>("error_message").contains("初始化失败"));
    assert!(row.get::<Option<i64>, _>("finished_at_ms").is_some());
    fs::remove_file(&root).unwrap();
    fs::create_dir(&root).unwrap();
    // A failed record's malformed scratch must not block the next request.
    fs::create_dir(root.join("tmp")).unwrap();
    fs::write(root.join("tmp").join(&id), b"normal cleanup conflict").unwrap();
    let retry = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(retry)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "ready"
    );
    let interrupted = queue(&pool).await;
    sqlx::query("UPDATE backups SET status='running' WHERE id=?")
        .bind(&interrupted)
        .execute(&pool)
        .await
        .unwrap();
    fs::remove_file(media_root.join(".backup-media.lock")).unwrap();
    fs::create_dir(media_root.join(".backup-media.lock")).unwrap();
    assert!(tick(&pool, &media, &root).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(interrupted)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "failed"
    );
    fs::remove_dir(media_root.join(".backup-media.lock")).unwrap();
    let retry = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(retry)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "ready"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_contains_consistent_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    fs::create_dir(&root).unwrap();
    let id = queue(&pool).await;
    let p = pool.clone();
    let m = media.clone();
    let r = root.clone();
    let handle = tokio::spawn(async move {
        tick(&p, &m, &r).await.unwrap();
    });
    let mut writes = 0;
    while !handle.is_finished() {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,'u','备份期间新建',1,1)").bind(&id).execute(&pool).await.unwrap();
        let rel = format!("audio/{id}.mp3");
        media.write_atomic(&rel, b"synthetic-audio").unwrap();
        sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) SELECT ?,book_id,section_id,section_revision_id,provider_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,?,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms FROM audio_renditions WHERE id='a'").bind(&id).bind(rel).execute(&pool).await.unwrap();
        writes += 1;
        tokio::task::yield_now().await;
    }
    handle.await.unwrap();
    assert!(writes > 0);
    let name: String =
        sqlx::query_scalar("SELECT file_name FROM backups WHERE id=? AND status='ready'")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let path = root.join(name);
    let m = manifest(&path);
    let scratch = tempfile::tempdir().unwrap();
    let mut tar = tar::Archive::new(File::open(&path).unwrap());
    tar.unpack(scratch.path()).unwrap();
    let snapshot = crate::db::open_checked(&scratch.path().join("app.sqlite"))
        .await
        .unwrap();
    assert_eq!(counts(&snapshot).await.unwrap(), m.counts);
    let archived: BTreeSet<_> = m
        .files
        .iter()
        .filter_map(|e| e.rel_path.strip_prefix("media/").map(str::to_string))
        .collect();
    assert_eq!(references(&snapshot).await.unwrap(), archived);
    assert!(m.counts["books"] <= counts(&pool).await.unwrap()["books"]);
    // A deleted record queues its immutable file. Both collectors must defer
    // physical deletion while a snapshot reader holds its cross-process lease.
    let guard = media.backup_guard().unwrap();
    let orphan = format!(
        "audio/{}/{}/{}.mp3",
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4()
    );
    media.write_atomic(&orphan, b"synthetic-orphan").unwrap();
    sqlx::query("DELETE FROM audio_renditions WHERE id='a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(media.drain_deletions(&pool).await.unwrap().removed, 0);
    let w = crate::tts::worker::Worker::new(pool.clone(), media.clone());
    w.cleanup().await.unwrap();
    assert!(media.resolve("audio/test.mp3").unwrap().exists());
    assert!(media.resolve(&orphan).unwrap().exists());
    drop(guard);
    // Drain is best-effort: a forked child can inherit the media lock fd and
    // keep it until it exits, so retry the drain until the queue is empty
    // instead of asserting after a single non-blocking attempt.
    let drained = crate::files::test_support::drain_until_empty(&media, &pool)
        .await
        .unwrap();
    assert!(
        drained.drained,
        "deletion queue not drained after {} attempts",
        drained.attempts
    );
    assert_eq!(drained.report.failed, 0);
    assert_eq!(drained.report.removed, 4);
    // The worker reap is best-effort in the same way: `Worker::cleanup` returns
    // early when its own non-blocking `deletion_guard` finds the media lock
    // busy, so retry the cleanup until the untracked file is really gone.
    let mut attempts = 0;
    while media.resolve(&orphan).unwrap().exists() {
        w.cleanup().await.unwrap();
        attempts += 1;
        assert!(
            attempts < crate::files::test_support::ATTEMPTS,
            "untracked media survived {attempts} cleanup passes"
        );
        tokio::time::sleep(crate::files::test_support::RETRY_DELAY).await;
    }
}
#[tokio::test]
async fn backup_retention_and_missing_media_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    sqlx::query("UPDATE system_settings SET value_json='1' WHERE key='backup_keep_count'")
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..3 {
        queue(&pool).await;
        tick(&pool, &media, &root).await.unwrap();
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM backups WHERE status='ready'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        fs::read_dir(&root)
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|s| s == "tar"))
            .count(),
        1
    );
    fs::remove_file(media.resolve("audio/test.mp3").unwrap()).unwrap();
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let row = sqlx::query("SELECT status,error_message FROM backups WHERE id=?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "failed");
    assert!(row
        .get::<&str, _>("error_message")
        .contains("media/audio/test.mp3"));
    media
        .write_atomic("audio/test.mp3", b"synthetic-audio")
        .unwrap();
    queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    assert!(fs::read_dir(root.join("tmp")).unwrap().next().is_none());
    let id = queue(&pool).await;
    sqlx::query("UPDATE backups SET status='running' WHERE id=?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    let temp = root.join("tmp").join(&id);
    fs::create_dir_all(&temp).unwrap();
    fs::write(temp.join("partial"), b"partial").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(!temp.exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "failed"
    );
}
#[tokio::test]
async fn cleanup_batches_rotate_persistent_errors_and_do_not_reenqueue_history() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    let root = dir.path().join("backups");
    fs::create_dir_all(root.join("tmp")).unwrap();
    // More than two batches, with a full batch of persistent ordinary path
    // conflicts first. Rows are retained to exercise the one-time backfill.
    let mut ids = Vec::new();
    let mut names = Vec::new();
    for n in 1..=205 {
        let id = uuid::Uuid::from_u128(n).to_string();
        let name = format!("taleshelf-test-{n}.tar");
        sqlx::query(
            "INSERT INTO backups(id,status,file_name,created_at_ms) VALUES(?,'failed',?,?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(n as i64)
        .execute(&pool)
        .await
        .unwrap();
        let scratch = root.join("tmp").join(&id);
        if n <= 100 {
            fs::write(&scratch, b"directory conflict").unwrap();
            fs::create_dir(root.join(&name)).unwrap();
        } else {
            fs::create_dir(&scratch).unwrap();
            fs::write(scratch.join("partial"), b"owned").unwrap();
            fs::write(root.join(&name), b"owned archive").unwrap();
        }
        ids.push(id);
        names.push(name);
    }
    let unknown = root
        .join("tmp")
        .join(uuid::Uuid::from_u128(999).to_string());
    fs::create_dir(&unknown).unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(root.join("tmp").join(&ids[100]).exists());
    // Restart with durable retry ordering and the one-time backfill marker.
    pool.close().await;
    let pool = crate::db::open_checked(&db).await.unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(!root.join("tmp").join(&ids[100]).exists());
    assert!(root.join("tmp").join(&ids[204]).exists());
    tick(&pool, &media, &root).await.unwrap();
    // Archive discovery is itself bounded to 100 new names per tick, so the
    // last five names need a further pass after the first two discovery batches.
    tick(&pool, &media, &root).await.unwrap();
    for n in 100..205 {
        assert!(!root.join("tmp").join(&ids[n]).exists());
        assert!(!root.join(&names[n]).exists());
    }
    for key in ["backup_scratch_delete_queue", "backup_delete_queue"] {
        let pending: i64 = sqlx::query_scalar(
            "SELECT json_array_length(value_json) FROM system_settings WHERE key=?",
        )
        .bind(key)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pending, 100);
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM backups WHERE status='failed'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        205
    );
    // Acknowledged retained history must not recreate ownership on later ticks.
    for _ in 0..3 {
        tick(&pool, &media, &root).await.unwrap();
        let pending: Vec<String> = serde_json::from_str(
            &sqlx::query_scalar::<_, String>(
                "SELECT value_json FROM system_settings WHERE key='backup_scratch_delete_queue'",
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(pending.len(), 100);
        assert!(pending.iter().all(|id| ids[..100].contains(id)));
    }
    assert!(unknown.exists());
    // Resolving persistent conflicts eventually acknowledges the remaining IDs.
    for n in 0..100 {
        fs::remove_file(root.join("tmp").join(&ids[n])).unwrap();
        fs::remove_dir(root.join(&names[n])).unwrap();
    }
    tick(&pool, &media, &root).await.unwrap();
    for key in ["backup_scratch_delete_queue", "backup_delete_queue"] {
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT value_json FROM system_settings WHERE key=?")
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap(),
            "[]"
        );
    }
    // Also put a full batch of newer errors behind older scratch: reverse
    // ordering used to select those same errors forever and starve the old IDs.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    for n in 206..=410 {
        let id = uuid::Uuid::from_u128(n).to_string();
        enqueue_scratch_delete(&mut tx, &id).await.unwrap();
        let path = root.join("tmp").join(id);
        if n <= 310 {
            fs::create_dir(path).unwrap();
        } else {
            fs::write(path, b"newer persistent conflict").unwrap();
        }
    }
    tx.commit().await.unwrap();
    for _ in 0..3 {
        tick(&pool, &media, &root).await.unwrap();
    }
    for n in 206..=410 {
        let path = root.join("tmp").join(uuid::Uuid::from_u128(n).to_string());
        assert_eq!(path.exists(), n > 310);
    }
}
#[tokio::test]
async fn ready_scratch_ownership_survives_publish_history_deletion_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    let root = dir.path().join("backups");
    // Upgrade a prior ready record with retained scratch, then initialize the
    // marker before a new claim. The ready row itself remains available.
    let prior = queue(&pool).await;
    sqlx::query("UPDATE backups SET status='ready' WHERE id=?")
        .bind(&prior)
        .execute(&pool)
        .await
        .unwrap();
    let prior_path = root.join("tmp").join(&prior);
    fs::create_dir_all(&prior_path).unwrap();
    fs::write(prior_path.join("partial"), b"interrupted old cleanup").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(!prior_path.exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(&prior)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "ready"
    );
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM backups WHERE id=?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "ready"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_scratch_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        format!("[\"{id}\"]")
    );
    // Model interrupted Drop cleanup after the ready publication. Cleanup fails
    // ordinarily, retaining ownership even if retention then removes history.
    let path = root.join("tmp").join(&id);
    fs::write(&path, b"directory conflict").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(path.is_file());
    sqlx::query("DELETE FROM backups WHERE id=?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let pool = crate::db::open_checked(&db).await.unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("partial"), b"staged snapshot").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(!path.exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_scratch_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "[]"
    );
}
#[tokio::test]
async fn deleted_failed_backup_retries_only_owned_scratch_until_cleanup_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let history: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version,checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    // Existing upgraded databases have no new setting or schema requirement.
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM system_settings WHERE key='backup_scratch_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    let root = dir.path().join("backups");
    fs::create_dir_all(root.join("tmp")).unwrap();
    let id = queue(&pool).await;
    sqlx::query("UPDATE backups SET status='failed' WHERE id=?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    let owned = root.join("tmp").join(&id);
    // A file where the scratch directory should be makes removal fail.
    fs::write(&owned, b"ordinary cleanup conflict").unwrap();
    let unknown = root.join("tmp").join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&unknown).unwrap();
    fs::write(unknown.join("keep"), b"untracked scratch").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    enqueue_scratch_delete(&mut tx, &id).await.unwrap();
    assert!(enqueue_scratch_delete(&mut tx, "../unknown").await.is_err());
    sqlx::query("DELETE FROM backups WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // Reopen to prove the identity survives logical deletion and restart.
    pool.close().await;
    let pool = crate::db::open_checked(&db).await.unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(owned.is_file());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_scratch_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        format!("[\"{id}\"]")
    );
    fs::remove_file(&owned).unwrap();
    fs::create_dir(&owned).unwrap();
    fs::write(owned.join("staged"), b"retry cleanup").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(!owned.exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_scratch_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "[]"
    );
    assert_eq!(
        fs::read(unknown.join("keep")).unwrap(),
        b"untracked scratch"
    );
    assert_eq!(
        sqlx::query_as::<_, (i64, Vec<u8>)>(
            "SELECT version,checksum FROM _sqlx_migrations ORDER BY version"
        )
        .fetch_all(&pool)
        .await
        .unwrap(),
        history
    );
}
#[tokio::test]
async fn backup_durable_delete_retry_preserves_untracked_archives() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    let root = dir.path().join("backups");
    fs::create_dir(&root).unwrap();
    let preserved = root.join("taleshelf-20260101T000000000Z-feedface.tar");
    fs::write(&preserved, b"preserved from previous installation").unwrap();
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let name: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    enqueue_delete(&mut tx, &name).await.unwrap();
    sqlx::query("DELETE FROM backups WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // Simulate the process dying after metadata deletion, before either unlink.
    assert!(root.join(&name).exists());
    tick(&pool, &media, &root).await.unwrap();
    assert!(!root.join(&name).exists());
    assert!(!root.join(format!("{name}.sha256")).exists());
    assert!(preserved.exists());
    let blocked = "taleshelf-20260101T000000000Z-deadbeef.tar";
    fs::create_dir(root.join(blocked)).unwrap();
    let mut tx = pool.begin().await.unwrap();
    enqueue_delete(&mut tx, blocked).await.unwrap();
    tx.commit().await.unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        format!("[\"{blocked}\"]")
    );
    fs::remove_dir(root.join(blocked)).unwrap();
    fs::write(root.join(blocked), b"retry").unwrap();
    tick(&pool, &media, &root).await.unwrap();
    assert!(!root.join(blocked).exists());
    assert!(preserved.exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_delete_queue'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        "[]"
    );
}

#[tokio::test]
async fn reference_voice_roundtrip_in_backup_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    let bytes = b"synthetic-reference-voice-pcm";
    media
        .write_atomic("reference_voices/u/v.wav", bytes)
        .unwrap();
    let digest = format!("{:x}", Sha256::digest(bytes));
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,language,file_path,byte_size,file_sha256,duration_ms,transcript,version,created_at_ms,updated_at_ms) VALUES('v','u','合成参考声音','zh','reference_voices/u/v.wav',?,? ,5000,'',1,1,1)")
        .bind(bytes.len() as i64)
        .bind(&digest)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET reference_voice_id='v',reference_voice_name='合成参考声音' WHERE id='j'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO book_tts_defaults(book_id,reference_voice_id,updated_at_ms) VALUES('b','v',1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let root = dir.path().join("backups");
    fs::create_dir(&root).unwrap();
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let name: String =
        sqlx::query_scalar("SELECT file_name FROM backups WHERE id=? AND status='ready'")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let m = manifest(&root.join(&name));
    assert_eq!(m.counts.get("reference_voices"), Some(&1));
    let entry = m
        .files
        .iter()
        .find(|e| e.rel_path == "media/reference_voices/u/v.wav")
        .unwrap();
    assert_eq!(entry.sha256, digest);
    assert_eq!(entry.byte_size, bytes.len() as u64);
    let state = dir.path().join("restored-state");
    // Linux tmpfs forces a different mount from the database staging area,
    // matching separate Docker state/media volumes rather than one temp dir.
    let separate_media = tempfile::tempdir_in("/dev/shm").unwrap();
    let target = separate_media.path().join("restored-media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&target).unwrap();
    restore(&root.join(name), &state, &target).await.unwrap();
    let restored = crate::db::open_checked(&state.join("app.sqlite"))
        .await
        .unwrap();
    assert_eq!(
        counts(&pool).await.unwrap(),
        counts(&restored).await.unwrap()
    );
    let (file_path, ref_name, duration): (String, String, i64) =
        sqlx::query_as("SELECT file_path,name,duration_ms FROM reference_voices WHERE id='v'")
            .fetch_one(&restored)
            .await
            .unwrap();
    assert_eq!(file_path, "reference_voices/u/v.wav");
    assert_eq!(ref_name, "合成参考声音");
    assert_eq!(duration, 5000);
    assert_eq!(
        fs::read(target.join("reference_voices/u/v.wav")).unwrap(),
        bytes
    );
    // The canceled job keeps its snapshot and the book default keeps its FK.
    let (status, job_ref): (String, Option<String>) =
        sqlx::query_as("SELECT status,reference_voice_id FROM tts_jobs WHERE id='j'")
            .fetch_one(&restored)
            .await
            .unwrap();
    assert_eq!(status, "canceled");
    assert_eq!(job_ref.as_deref(), Some("v"));
    let default_ref: Option<String> =
        sqlx::query_scalar("SELECT reference_voice_id FROM book_tts_defaults WHERE book_id='b'")
            .fetch_one(&restored)
            .await
            .unwrap();
    assert_eq!(default_ref.as_deref(), Some("v"));
}

#[tokio::test]
async fn restore_accepts_legacy_archive_without_reference_voices() {
    restore_legacy(19).await;
}
#[tokio::test]
async fn alignment_restore_upgrades_0034() {
    restore_legacy(34).await;
}
#[tokio::test]
async fn removal_restore_upgrades_0035() {
    restore_legacy(35).await;
}
async fn restore_legacy(version: i64) {
    let dir = tempfile::tempdir().unwrap();
    // Rebuild a historical schema exactly like an old server would have had.
    let migrations = dir.path().join("migrations");
    fs::create_dir(&migrations).unwrap();
    for m in crate::db::MIGRATOR.iter().filter(|m| m.version <= version) {
        fs::write(
            migrations.join(format!("{:04}_old.sql", m.version)),
            m.sql.as_bytes(),
        )
        .unwrap();
    }
    let db = dir.path().join("legacy.sqlite");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&db)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    if version == 34 {
        seed(&pool, &media).await;
        for id in ["running", "done", "other", "reject", "warning", "media"] {
            let path = format!("audio/{id}.mp3");
            media.write_atomic(&path, b"synthetic-audio").unwrap();
            sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) SELECT ?,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,?,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms FROM audio_renditions WHERE id='a'").bind(id).bind(path).execute(&pool).await.unwrap();
        }
        let diagnostic = r#"{"level":"reject","unspoken_units":1,"units":10,"unspoken_ratio":0.1,"worst_chunk_ratio":0.2}"#;
        sqlx::query("UPDATE rendition_alignments SET audio_incomplete=?,status='failed',last_error='stt timeout'").bind(diagnostic).execute(&pool).await.unwrap();
        sqlx::raw_sql("UPDATE rendition_alignments SET status='queued' WHERE rendition_id='a';
          UPDATE rendition_alignments SET status='running',lease_owner='expired',lease_expires_at_ms=1 WHERE rendition_id='running';
          UPDATE rendition_alignments SET status='done' WHERE rendition_id='done';
          UPDATE rendition_alignments SET last_error='alignment media unavailable; retry after checking audio' WHERE rendition_id='media';
          UPDATE rendition_alignments SET last_error='audio incomplete: 10.0% of text not heard (worst chunk 20.0%)' WHERE rendition_id='reject';
          UPDATE rendition_alignments SET status='done',audio_incomplete='{\"level\":\"warning\",\"unspoken_units\":1,\"units\":100,\"unspoken_ratio\":0.01,\"worst_chunk_ratio\":0.1}' WHERE rendition_id='warning';").execute(&pool).await.unwrap();
    } else {
        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES('u','synthetic','synthetic','合成用户','unused','admin',1,1)")
        .execute(&pool)
        .await
        .unwrap();
    }
    let schema_version: i64 = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(schema_version, version);
    let counts_map = counts(&pool).await.unwrap();
    let db_bytes = fs::read(&db).unwrap();
    let mut m = Manifest {
        format: FORMAT.into(),
        created_at_ms: 1,
        app_version: "0.0.0-legacy".into(),
        schema_version,
        counts: counts_map,
        files: vec![Entry {
            rel_path: "app.sqlite".into(),
            byte_size: db_bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(&db_bytes)),
        }],
    };
    for path in references(&pool).await.unwrap() {
        let bytes = fs::read(media.resolve(&path).unwrap()).unwrap();
        m.files.push(Entry {
            rel_path: format!("media/{path}"),
            byte_size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        });
    }
    let archive = dir.path().join("legacy.tar");
    let mut tar = tar::Builder::new(File::create(&archive).unwrap());
    let bytes = serde_json::to_vec(&m).unwrap();
    let mut h = tar::Header::new_gnu();
    h.set_size(bytes.len() as u64);
    h.set_mode(0o600);
    h.set_cksum();
    tar.append_data(&mut h, "manifest.json", bytes.as_slice())
        .unwrap();
    tar.append_path_with_name(&db, "app.sqlite").unwrap();
    for entry in m.files.iter().skip(1) {
        tar.append_path_with_name(dir.path().join(&entry.rel_path), &entry.rel_path)
            .unwrap();
    }
    tar.into_inner().unwrap().sync_all().unwrap();
    drop(pool);
    // Old servers published the same sha256 sidecar next to every archive.
    let archive_bytes = fs::read(&archive).unwrap();
    let mut sidecar = File::create(archive.with_file_name("legacy.tar.sha256")).unwrap();
    writeln!(sidecar, "{:x}  legacy.tar", Sha256::digest(&archive_bytes)).unwrap();
    sidecar.sync_all().unwrap();
    let state = dir.path().join("restored-state");
    let separate_media = tempfile::tempdir_in("/dev/shm").unwrap();
    let target = separate_media.path().join("restored-media");
    fs::create_dir(&state).unwrap();
    fs::create_dir(&target).unwrap();
    restore(&archive, &state, &target).await.unwrap();
    let restored = crate::db::open_checked(&state.join("app.sqlite"))
        .await
        .unwrap();
    if version == 34 {
        let alerts:Vec<(String,String)>=sqlx::query_as("SELECT rendition_id,json_extract(audio_incomplete,'$.level') FROM rendition_alignments WHERE audio_incomplete IS NOT NULL ORDER BY rendition_id").fetch_all(&restored).await.unwrap();
        assert_eq!(
            alerts,
            vec![
                ("reject".into(), "reject".into()),
                ("warning".into(), "warning".into())
            ]
        );
        let running: (String, i64) = sqlx::query_as(
            "SELECT status,generation FROM rendition_alignments WHERE rendition_id='running'",
        )
        .fetch_one(&restored)
        .await
        .unwrap();
        assert_eq!(running, ("queued".into(), 2));
        sqlx::query("UPDATE rendition_alignments SET status='queued' WHERE rendition_id IN ('warning','reject')").execute(&restored).await.unwrap();
        let remaining: Vec<String> = sqlx::query_scalar(
            "SELECT rendition_id FROM rendition_alignments WHERE audio_incomplete IS NOT NULL",
        )
        .fetch_all(&restored)
        .await
        .unwrap();
        assert_eq!(remaining, ["warning"]);
    }
    // Restore migrated the legacy snapshot to the current schema.
    sqlx::query("SELECT latest_failure,previous_failure FROM rendition_alignments")
        .fetch_all(&restored)
        .await
        .unwrap();
    let probe: (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT last_test_at_ms,last_test_result FROM stt_settings")
            .fetch_one(&restored)
            .await
            .unwrap();
    assert_eq!(probe, (None, None));
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reference_voices')",
    )
    .fetch_one(&restored)
    .await
    .unwrap();
    assert!(exists);
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&restored)
        .await
        .unwrap();
    assert_eq!(users, 1);
    let column: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('tts_jobs') WHERE name='reference_voice_id'",
    )
    .fetch_one(&restored)
    .await
    .unwrap();
    assert_eq!(column, 1);
}

#[tokio::test]
async fn appearance_restore_preserves_absence_and_rolls_back_version() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = crate::files::Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    fs::create_dir(&root).unwrap();
    for version in 0..=1 {
        let id = queue(&pool).await;
        tick(&pool, &media, &root).await.unwrap();
        let name: String =
            sqlx::query_scalar("SELECT file_name FROM backups WHERE id=? AND status='ready'")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let orbit = r#"{"style":"orbit-glass","version":1}"#;
        let next = if version == 0 {
            orbit
        } else {
            r#"{"style":"reading-room","version":2}"#
        };
        sqlx::query("INSERT OR REPLACE INTO system_settings VALUES ('site_appearance',?)")
            .bind(next)
            .execute(&pool)
            .await
            .unwrap();
        let state = dir.path().join(format!("state-{version}"));
        let target = dir.path().join(format!("media-{version}"));
        fs::create_dir(&state).unwrap();
        fs::create_dir(&target).unwrap();
        restore(&root.join(name), &state, &target).await.unwrap();
        let restored = crate::db::open_checked(&state.join("app.sqlite"))
            .await
            .unwrap();
        let value: Option<String> = sqlx::query_scalar(
            "SELECT value_json FROM system_settings WHERE key='site_appearance'",
        )
        .fetch_optional(&restored)
        .await
        .unwrap();
        assert_eq!(value.as_deref(), (version == 1).then_some(orbit));
    }
}

struct ReleaseGateOnDrop(Arc<crate::tts::worker::TestGate>);
impl Drop for ReleaseGateOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_shutdown_while_waiting_media_lock_exits_fast_and_preserves_queued() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    let id = queue(&pool).await;

    // Hold exclusive .backup-media.lock to keep snapshot_guard waiting.
    let blocker = media.deletion_guard().unwrap().unwrap();
    let before_media_lock = Arc::new(tokio::sync::Notify::new());
    let hooks = BackupHooks {
        before_media_lock: Some(before_media_lock.clone()),
        ..Default::default()
    };
    let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
    let task = tokio::spawn(run_with_hooks(
        pool.clone(),
        media.clone(),
        root.clone(),
        shutdown,
        hooks,
        None,
    ));
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        before_media_lock.notified(),
    )
    .await
    .expect("backup run should enter snapshot_guard lock wait");
    let started = std::time::Instant::now();
    controller.trigger();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("backup run should stop promptly while waiting on media lock")
        .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_millis(500));

    let row = sqlx::query("SELECT status,error_message FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "queued");
    assert!(row.get::<Option<String>, _>("error_message").is_none());

    drop(blocker);
    tick(&pool, &media, &root).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "ready");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_shutdown_while_waiting_sqlite_lock_exits_fast_and_preserves_queued() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    let id = queue(&pool).await;

    // Hold SQLite BEGIN IMMEDIATE on an independent connection.
    let locker_pool = crate::db::sqlite_pool_options(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&db)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                .busy_timeout(std::time::Duration::from_secs(5)),
        )
        .await
        .unwrap();
    let locker_tx = locker_pool.begin_with("BEGIN IMMEDIATE").await.unwrap();

    let before_sqlite_lock = Arc::new(tokio::sync::Notify::new());
    let hooks = BackupHooks {
        before_sqlite_lock: Some(before_sqlite_lock.clone()),
        ..Default::default()
    };
    let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
    let p = pool.clone();
    let m = media.clone();
    let r = root.clone();
    let task = tokio::spawn(async move { tick_with_hooks(&p, &m, &r, &shutdown, &hooks).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        before_sqlite_lock.notified(),
    )
    .await
    .expect("backup tick should enter SQLite lock wait");
    let started = std::time::Instant::now();
    controller.trigger();
    let res = tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("backup tick should exit promptly while waiting on SQLite lock")
        .unwrap();
    assert!(
        res.is_ok(),
        "shutdown during SQLite lock wait must be clean"
    );
    assert!(started.elapsed() < std::time::Duration::from_millis(500));

    locker_tx.rollback().await.unwrap();
    locker_pool.close().await;

    let row = sqlx::query("SELECT status,error_message FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "queued");
    assert!(row.get::<Option<String>, _>("error_message").is_none());

    tick(&pool, &media, &root).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "ready");
}

#[test]
fn backup_transient_sqlite_busy_defers_without_failing_queued() {
    // Run in an isolated child process so we verify real stderr output from
    // `backup::run` without cross-test interference from global log sinks.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "backup::tests::backup_transient_sqlite_busy_subprocess_helper",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "busy subprocess helper failed: stdout={stdout}\nstderr={stderr}"
    );
    assert!(
        stderr.lines().any(|l| l.contains("worker_error")
            && l.contains("op=backup_maintenance")
            && l.contains("err_kind=sqlite")
            && l.contains("detail=busy")
            && l.contains("sqlite_code=5")),
        "expected real backup_maintenance SQLITE_BUSY log on stderr, got: {stderr}"
    );
}

#[ignore]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_transient_sqlite_busy_subprocess_helper() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    let id = queue(&pool).await;

    // Release the external writer AFTER the first busy_timeout (300ms) and BEFORE a
    // hypothetical second busy_timeout (600ms) so a buggy fail_active() call WOULD
    // acquire the lock and corrupt the queued backup to failed.
    let busy_timeout = std::time::Duration::from_millis(300);
    let release_after = std::time::Duration::from_millis(420);
    let short_busy_pool = crate::db::sqlite_pool_options(2)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&db)
                .foreign_keys(true)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                .busy_timeout(busy_timeout),
        )
        .await
        .unwrap();
    let locker_tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();

    let before_sqlite_lock = Arc::new(tokio::sync::Notify::new());
    let tick_done = Arc::new(tokio::sync::Notify::new());
    let hooks = BackupHooks {
        before_sqlite_lock: Some(before_sqlite_lock.clone()),
        ..Default::default()
    };
    let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
    let run_task = tokio::spawn(run_with_hooks(
        short_busy_pool.clone(),
        media.clone(),
        root.clone(),
        shutdown,
        hooks,
        Some(tick_done.clone()),
    ));

    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        before_sqlite_lock.notified(),
    )
    .await
    .expect("backup::run should reach SQLite write lock");

    let locker_release = tokio::spawn(async move {
        tokio::time::sleep(release_after).await;
        locker_tx.rollback().await.unwrap();
    });

    // Wait for both the first tick (which logs real SQLITE_BUSY error) and the
    // between-timeouts lock release before stopping backup::run.
    tokio::time::timeout(std::time::Duration::from_secs(5), tick_done.notified())
        .await
        .expect("backup::run first tick should finish on SQLITE_BUSY");
    locker_release.await.unwrap();
    controller.trigger();
    tokio::time::timeout(std::time::Duration::from_secs(3), run_task)
        .await
        .expect("backup::run should exit promptly on shutdown")
        .unwrap();
    short_busy_pool.close().await;

    // Transient BUSY must not fail the queued backup via fail_active.
    let row = sqlx::query("SELECT status,error_message FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "queued");
    assert!(row.get::<Option<String>, _>("error_message").is_none());

    // Once unlocked, the backup succeeds normally.
    tick(&pool, &media, &root).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "ready");
    pool.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_interrupted_during_copy_recovers_on_restart_and_preserves_unknown_entries() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    fs::create_dir_all(root.join("tmp/unknown-dir")).unwrap();
    fs::write(root.join("tmp/unknown-dir/keep.txt"), b"keep-scratch").unwrap();
    fs::write(root.join("manual-keep.tar"), b"keep-archive").unwrap();

    let first = queue(&pool).await;

    let copy_gate = Arc::new(crate::tts::worker::TestGate::new());
    copy_gate.arm();
    let _release = ReleaseGateOnDrop(copy_gate.clone());
    let hooks = BackupHooks {
        during_copy: Some(copy_gate.clone()),
        ..Default::default()
    };
    let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
    let p = pool.clone();
    let m = media.clone();
    let r = root.clone();
    let task = tokio::spawn(async move { tick_with_hooks(&p, &m, &r, &shutdown, &hooks).await });

    tokio::time::timeout(std::time::Duration::from_secs(5), copy_gate.entered())
        .await
        .expect("backup build should reach copy gate");
    controller.trigger();
    copy_gate.release();

    let res = tokio::time::timeout(std::time::Duration::from_secs(3), task)
        .await
        .expect("interrupted backup build should exit promptly")
        .unwrap();
    assert!(res.is_ok(), "shutdown interruption must not return Err");

    // First backup stays running (never falsely marked ready).
    let first_status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(&first)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(first_status, "running");
    assert!(!root.join("tmp").join(&first).exists());
    assert!(root.join("tmp/unknown-dir/keep.txt").exists());
    assert!(root.join("manual-keep.tar").exists());

    // Restart tick recovers the interrupted running backup as failed and cleans its scratch/archive.
    tick(&pool, &media, &root).await.unwrap();
    let first_row = sqlx::query("SELECT status,error_message,file_name FROM backups WHERE id=?")
        .bind(&first)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(first_row.get::<&str, _>("status"), "failed");
    assert_eq!(
        first_row.get::<Option<&str>, _>("error_message"),
        Some("备份中断，请重新备份")
    );
    assert!(first_row.get::<Option<String>, _>("file_name").is_none());

    // A subsequent queued backup succeeds normally without disturbing unknown files.
    let second = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let second_row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
        .bind(&second)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(second_row.get::<&str, _>("status"), "ready");
    assert!(root
        .join(second_row.get::<String, _>("file_name"))
        .is_file());
    assert!(root.join("tmp/unknown-dir/keep.txt").exists());
    assert!(root.join("manual-keep.tar").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_interrupted_during_tar_read_stops_without_spin_releases_locks_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;

    // Make the referenced audio larger than std::io::copy's internal buffer so tar::Builder
    // performs multiple reads on the entry and hits the post-shutdown read immediately.
    let audio_rel: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let large_audio = vec![0x5au8; 256 * 1024];
    media.write_atomic(&audio_rel, &large_audio).unwrap();
    sqlx::query("UPDATE audio_renditions SET byte_size=? WHERE file_path=?")
        .bind(large_audio.len() as i64)
        .bind(&audio_rel)
        .execute(&pool)
        .await
        .unwrap();

    let root = dir.path().join("backups");
    fs::create_dir_all(root.join("tmp/unknown-dir")).unwrap();
    fs::write(root.join("tmp/unknown-dir/keep.txt"), b"keep-scratch").unwrap();
    fs::write(root.join("manual-keep.tar"), b"keep-archive").unwrap();

    let first = queue(&pool).await;

    let tar_gate = Arc::new(crate::tts::worker::TestGate::new());
    tar_gate.arm();
    let _release = ReleaseGateOnDrop(tar_gate.clone());
    let reads_after_shutdown = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hooks = BackupHooks {
        during_tar: Some(tar_gate.clone()),
        tar_reads_after_shutdown: Some(reads_after_shutdown.clone()),
        ..Default::default()
    };
    let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
    let p = pool.clone();
    let m = media.clone();
    let r = root.clone();
    let task = tokio::spawn(async move { tick_with_hooks(&p, &m, &r, &shutdown, &hooks).await });

    tokio::time::timeout(std::time::Duration::from_secs(5), tar_gate.entered())
        .await
        .expect("backup build should pause inside tar entry data read");
    let started = std::time::Instant::now();
    controller.trigger();
    tar_gate.release();

    let res = tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("tar read cancellation must exit without spinning or runtime timeout")
        .unwrap();
    assert!(res.is_ok(), "shutdown interruption during tar must be Ok");
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(
        reads_after_shutdown.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "std::io::copy must abort on the first post-shutdown read without retrying"
    );

    // Blocking thread must have released both the exclusive worker lease and media snapshot lock.
    let worker_lock = media
        .backup_worker_guard()
        .unwrap()
        .expect("backup worker lease must be released");
    let media_lock = media
        .deletion_guard()
        .unwrap()
        .expect("media snapshot lock must be released");
    drop(media_lock);
    drop(worker_lock);

    // Ownership stays persisted on the running row, scratch is removed, and unknown entries stay intact.
    let row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
        .bind(&first)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "running");
    let file_name: String = row.get("file_name");
    assert!(!root.join(&file_name).exists());
    assert!(!root.join("tmp").join(&first).exists());
    assert!(root.join("tmp/unknown-dir/keep.txt").exists());
    assert!(root.join("manual-keep.tar").exists());

    // Restart tick recovers the interrupted backup and allows a subsequent backup to succeed.
    tick(&pool, &media, &root).await.unwrap();
    let recovered = sqlx::query("SELECT status,error_message,file_name FROM backups WHERE id=?")
        .bind(&first)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(recovered.get::<&str, _>("status"), "failed");
    assert_eq!(
        recovered.get::<Option<&str>, _>("error_message"),
        Some("备份中断，请重新备份")
    );
    assert!(recovered.get::<Option<String>, _>("file_name").is_none());

    let second = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let second_row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
        .bind(&second)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(second_row.get::<&str, _>("status"), "ready");
    assert!(root
        .join(second_row.get::<String, _>("file_name"))
        .is_file());
    assert!(root.join("tmp/unknown-dir/keep.txt").exists());
    assert!(root.join("manual-keep.tar").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_claim_stops_before_write_and_rolls_back_before_commit() {
    for before_commit in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("app.sqlite");
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
        seed(&pool, &media).await;
        let root = dir.path().join("backups");
        let id = queue(&pool).await;

        let gate = Arc::new(crate::tts::worker::TestGate::new());
        gate.arm();
        let _release = ReleaseGateOnDrop(gate.clone());
        let hooks = if before_commit {
            BackupHooks {
                before_claim_commit: Some(gate.clone()),
                ..Default::default()
            }
        } else {
            BackupHooks {
                before_claim: Some(gate.clone()),
                ..Default::default()
            }
        };
        let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
        let p = pool.clone();
        let m = media.clone();
        let r = root.clone();
        let task =
            tokio::spawn(async move { tick_with_hooks(&p, &m, &r, &shutdown, &hooks).await });

        tokio::time::timeout(std::time::Duration::from_secs(5), gate.entered())
            .await
            .expect("backup claim should reach gate");
        controller.trigger();
        gate.release();

        let res = tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .expect("backup claim should exit promptly on shutdown")
            .unwrap();
        assert!(res.is_ok());

        let row = sqlx::query("SELECT status,error_message,file_name FROM backups WHERE id=?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            row.get::<&str, _>("status"),
            "queued",
            "before_commit={before_commit}: uncommitted backup claim must roll back to queued"
        );
        assert!(row.get::<Option<String>, _>("error_message").is_none());
        assert!(row.get::<Option<String>, _>("file_name").is_none());

        // Subsequent restart tick runs the preserved queued backup cleanly.
        tick(&pool, &media, &root).await.unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "ready");
        pool.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_interrupted_before_rename_never_publishes_and_recovers_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    let id = queue(&pool).await;

    let rename_gate = Arc::new(crate::tts::worker::TestGate::new());
    rename_gate.arm();
    let _release = ReleaseGateOnDrop(rename_gate.clone());
    let hooks = BackupHooks {
        before_rename: Some(rename_gate.clone()),
        ..Default::default()
    };
    let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
    let p = pool.clone();
    let m = media.clone();
    let r = root.clone();
    let task = tokio::spawn(async move { tick_with_hooks(&p, &m, &r, &shutdown, &hooks).await });

    tokio::time::timeout(std::time::Duration::from_secs(5), rename_gate.entered())
        .await
        .expect("backup build should reach before_rename gate");
    controller.trigger();
    rename_gate.release();

    tokio::time::timeout(std::time::Duration::from_secs(3), task)
        .await
        .expect("backup build should exit promptly after before_rename shutdown")
        .unwrap()
        .unwrap();
    let row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "running");
    let name: String = row.get("file_name");
    assert!(!root.join(&name).exists());
    assert!(!root.join(format!("{name}.sha256")).exists());

    tick(&pool, &media, &root).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_build_sqlite_trigger_error_logs_code_without_leaking_sentinel() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;
    let root = dir.path().join("backups");
    let sentinel = format!("SENTINEL_BACKUP_SQLITE_{}", uuid::Uuid::new_v4());
    sqlx::query(&format!(
        "CREATE TRIGGER fail_ready_backup BEFORE UPDATE OF status ON backups \
         WHEN NEW.status='ready' \
         BEGIN SELECT RAISE(ABORT, '{sentinel}'); END"
    ))
    .execute(&pool)
    .await
    .unwrap();

    let id = queue(&pool).await;
    let capture = crate::worker_ops::test_capture::LogCapture::start();
    tick(&pool, &media, &root).await.unwrap();

    let row = sqlx::query("SELECT status,error_message FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "failed");
    let msg: String = row.get("error_message");
    assert!(!msg.contains(&sentinel), "error_message leaked sentinel");

    let lines = capture.snapshot();
    assert!(
        lines.iter().any(|l| l.contains("op=backup_build")
            && l.contains(&format!("id={id}"))
            && l.contains("err_kind=sqlite")
            && l.contains("sqlite_code=1811")),
        "expected sanitized backup_build sqlite_code=1811 log, got {lines:?}"
    );
    assert!(
        lines.iter().all(|l| !l.contains(&sentinel)),
        "sentinel leaked into worker logs: {lines:?}"
    );
}

#[test]
fn backup_run_shutdown_on_dedicated_runtime_drop_has_no_tokio_panic() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media_dir = dir.path().join("media");
    let root = dir.path().join("backups");

    // Reproduces the exact runtime-drop scenario from main() when stopping while
    // waiting on .backup-media.lock or during active backup copy.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        crate::db::migrate(&db).await.unwrap();
        let pool = crate::db::open_checked(&db).await.unwrap();
        let media = Arc::new(crate::files::Files::open(&media_dir).unwrap());
        seed(&pool, &media).await;
        let _id = queue(&pool).await;
        let blocker = media.deletion_guard().unwrap().unwrap();
        let (controller, shutdown) = crate::worker_ops::Shutdown::channel();
        let handle = tokio::spawn(run(pool.clone(), media.clone(), root.clone(), shutdown));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        controller.trigger();
        handle.await.unwrap();
        drop(blocker);
        pool.close().await;
    });
    // Dropping the runtime must complete cleanly without any Tokio timer panic.
    drop(runtime);
}

#[test]
fn backup_regular_rejects_fifo_and_symlink_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.bin");
    fs::write(&real, b"hello").unwrap();
    assert!(regular(&real).is_ok());

    let link = dir.path().join("link.bin");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(
        regular(&link).is_err(),
        "regular() must not follow symlinks"
    );

    let fifo = dir.path().join("cover.fifo");
    let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    let started = std::time::Instant::now();
    let err = regular(&fifo).expect_err("regular() must reject no-writer FIFO");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "regular() blocked on no-writer FIFO: {:?}",
        started.elapsed()
    );
    assert!(
        err.downcast_ref::<WorkerOpError>()
            .is_some_and(|e| matches!(e, WorkerOpError::ExpectedRegularFile)),
        "expected ExpectedRegularFile, got: {err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_fifo_cover_fails_fast_without_blocking_or_holding_locks() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let media = Arc::new(crate::files::Files::open(&dir.path().join("media")).unwrap());
    seed(&pool, &media).await;

    // Replace the synthetic cover with a no-writer FIFO.
    let cover_path = media.resolve("covers/test.webp").unwrap();
    fs::remove_file(&cover_path).unwrap();
    let c_cover = std::ffi::CString::new(cover_path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_cover.as_ptr(), 0o600) }, 0);

    let root = dir.path().join("backups");
    let id = queue(&pool).await;
    let started = std::time::Instant::now();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tick(&pool, &media, &root),
    )
    .await
    .expect("backup tick must not hang on a no-writer FIFO cover")
    .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));

    let row = sqlx::query("SELECT status,error_message FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "failed");
    assert!(
        row.get::<String, _>("error_message")
            .contains("snapshot file missing or unsafe"),
        "unexpected error_message: {}",
        row.get::<String, _>("error_message")
    );

    // Locks must be released cleanly so subsequent backups succeed once fixed.
    let worker_lock = media
        .backup_worker_guard()
        .unwrap()
        .expect("backup worker lock must be released");
    let media_lock = media
        .deletion_guard()
        .unwrap()
        .expect("media snapshot lock must be released");
    drop(media_lock);
    drop(worker_lock);

    fs::remove_file(&cover_path).unwrap();
    media
        .write_atomic("covers/test.webp", b"synthetic-cover-restored")
        .unwrap();
    let retry = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
        .bind(&retry)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "ready");
    pool.close().await;
}
