use super::*;
use crate::{db, files::Files};
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use tower::ServiceExt;

pub(super) async fn legacy(path: &Path, version: i64) -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            db::MIGRATOR
                .iter()
                .filter(|m| m.version <= version)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    }
    .run(&pool)
    .await
    .unwrap();
    pool
}

#[tokio::test]
async fn fresh_and_unconfigured_upgrade_match() {
    let dir = tempfile::tempdir().unwrap();
    let mut schemas = Vec::new();
    for name in ["fresh", "upgrade"] {
        let path = dir.path().join(name);
        if name == "upgrade" {
            legacy(&path, 33).await.close().await;
        }
        db::migrate(&path).await.unwrap();
        let pool = db::open_checked(&path).await.unwrap();
        let schema: Vec<String> =
            sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(!schema.iter().any(|s| s.contains("colab_")));
        schemas.push(schema);
    }
    assert_eq!(schemas[0], schemas[1]);
}

const AUDIO: &str = "00000000-0000-4000-8000-000000000001";
async fn configured(db: &Path, media: &Path) -> SqlitePool {
    let pool = legacy(db, 33).await;
    let files = Files::open(media).unwrap();
    seed(&pool, &files).await;
    files
        .write_atomic("audio/history.mp3", b"synthetic-history")
        .unwrap();
    files
        .write_atomic("reference_voices/u/v.wav", b"synthetic")
        .unwrap();
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,language,file_path,byte_size,file_sha256,duration_ms,transcript,version,created_at_ms,updated_at_ms) VALUES('v','u','private','zh','reference_voices/u/v.wav',9,?,5000,'',1,1,1)")
        .bind(format!("{:x}",Sha256::digest(b"synthetic"))).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms,reference_voice_id,reference_voice_name)
    VALUES(?,'b','s','r','colab','Google Colab','qwen3-tts','Qwen','reference','private',json_object('source','colab','batch_id','batch','protocol_version',1),'audio/history.mp3',17,1000,'[]','u',2,'v','private')")
    .bind(AUDIO).execute(&pool).await.unwrap();
    sqlx::raw_sql("
        INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES('other','second','second','private','unused','user',1,1);
        UPDATE colab_settings SET client_secret_envelope=x'0102',refresh_token_envelope=x'0304',oauth_client_id='private',health_status='connected';
        UPDATE colab_model_configs SET enabled=1;
        UPDATE stt_settings SET secret_envelope=x'0506';
        UPDATE tts_providers SET secret_envelope=x'0708';
        INSERT INTO playback_progress SELECT 'u',id,425,1000,0,1,1 FROM audio_renditions WHERE provider_kind='colab';
        INSERT INTO listening_state SELECT 'u','b','s',rendition_id,425,1,1 FROM playback_progress;
        INSERT INTO colab_batches(id,owner_id,status,drive_rel_path,total_jobs,created_at_ms)
        VALUES('batch','u','failed','batches/batch',1,2),('second','other','completed','private',1,3);
        INSERT INTO colab_staged_jobs(id,owner_id,colab_batch_id,section_id,section_revision_id,colab_model_key,chunk_chars,reference_voice_id,status,sort_order,chunks_json,char_count,rendition_id,created_at_ms,updated_at_ms)
        SELECT 'job','u','batch','s','r','qwen3-tts',600,'v','downloaded',0,'[\"private\"]',7,rendition_id,1,2 FROM playback_progress;
    ").execute(&pool).await.unwrap();
    let snapshot=serde_json::json!({"id":"batch","status":"uploading","drive_rel_path":"batches/batch","created_at_ms":2,"jobs":[{"id":"job"}]}).to_string();
    for (user, key, response) in [
        ("u", "dispatch", &*snapshot),
        ("other", "dispatch", &*snapshot),
        ("u", "ordinary", "{}"),
        ("u", "malformed", "invalid"),
    ] {
        sqlx::query("INSERT INTO idempotency_keys VALUES(?,?,?,201,?,2)")
            .bind(user)
            .bind(key)
            .bind(format!("{:x}", Sha256::digest(b"{}")))
            .bind(response)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool
}

#[tokio::test]
async fn blockers_are_independent_and_both_guards_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let pool = configured(&db, &dir.path().join("media")).await;
    for (job, batch, cleanup, expected) in [
        ("pending_batch", "failed", 0, "pending_batch=1"),
        ("dispatched", "failed", 0, "dispatched=1"),
        ("running_remote", "failed", 0, "running_remote=1"),
        ("failed", "uploading", 0, "uploading=1"),
        ("failed", "waiting_colab", 0, "waiting_colab=1"),
        ("failed", "running_colab", 0, "running_colab=1"),
        ("failed", "completed", 1, "cleanup_pending=1"),
        ("failed", "failed", 1, "cleanup_pending=1"),
        ("failed", "canceled", 1, "cleanup_pending=1"),
        (
            "running_remote",
            "running_colab",
            1,
            "batches=1 uploading=0 waiting_colab=0 running_colab=1 cleanup_pending=1",
        ),
    ] {
        sqlx::query("UPDATE colab_staged_jobs SET status=?,colab_batch_id=CASE WHEN ?='pending_batch' THEN NULL ELSE 'batch' END").bind(job).bind(job).execute(&pool).await.unwrap();
        sqlx::query("UPDATE colab_batches SET status=?,cleanup_pending=? WHERE id='batch'")
            .bind(batch)
            .bind(cleanup)
            .execute(&pool)
            .await
            .unwrap();
        let error = db::migrate(&db).await.unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("private"));
        // Bypass the preflight to exercise SQLx's own transactional guard.
        let error = db::MIGRATOR.run(&pool).await.unwrap_err().to_string();
        assert!(error.contains("unresolved_colab_work"), "{error}");
        assert_eq!(sqlx::query_as::<_,(i64,i64,i64,i64,i64,i64)>("SELECT (SELECT max(version) FROM _sqlx_migrations),(SELECT count(*) FROM colab_model_configs),(SELECT count(*) FROM colab_settings WHERE refresh_token_envelope=x'0304'),(SELECT count(*) FROM colab_batches),(SELECT count(*) FROM colab_staged_jobs),(SELECT count(*) FROM idempotency_keys)").fetch_one(&pool).await.unwrap(),(33,5,1,2,1,4));
    }
    sqlx::query("UPDATE colab_batches SET cleanup_pending=1")
        .execute(&pool)
        .await
        .unwrap();
    let error = db::migrate(&db).await.unwrap_err().to_string();
    assert_eq!(error.matches("cleanup_pending=1").count(), 2);
    assert!(error.contains("users.rowid=1 jobs=1") && error.contains("users.rowid=2 jobs=0"));
    sqlx::raw_sql("UPDATE colab_batches SET status='completed',cleanup_pending=0; UPDATE colab_staged_jobs SET status='downloaded';").execute(&pool).await.unwrap();
    pool.close().await;
    db::migrate(&db).await.unwrap();
    db::open_checked(&db).await.unwrap();
}

// Build a v33 archive directly. The current backup producer requires the latest schema.
pub(super) async fn archive(root: &Path, pool: &SqlitePool, schema_version: i64) -> PathBuf {
    let mut paths = vec!["app.sqlite".to_string()];
    paths.extend(
        references(pool)
            .await
            .unwrap()
            .iter()
            .map(|p| format!("media/{p}")),
    );
    let contents: Vec<_> = paths
        .iter()
        .map(|p| fs::read(root.join(p)).unwrap())
        .collect();
    let manifest = Manifest {
        format: FORMAT.into(),
        created_at_ms: 1,
        app_version: "synthetic".into(),
        schema_version,
        counts: counts(pool).await.unwrap(),
        files: paths
            .iter()
            .zip(&contents)
            .map(|(p, data)| Entry {
                rel_path: p.clone(),
                byte_size: data.len() as u64,
                sha256: format!("{:x}", Sha256::digest(data)),
            })
            .collect(),
    };
    let json = serde_json::to_vec(&manifest).unwrap();
    let mut entries = vec![("manifest.json", tar::EntryType::Regular, json.as_slice())];
    entries.extend(
        paths
            .iter()
            .zip(&contents)
            .map(|(p, data)| (p.as_str(), tar::EntryType::Regular, data.as_slice())),
    );
    let path = root.join("legacy.tar");
    evil_archive(&path, entries);
    path
}

async fn check_history(pool: &SqlitePool, media: &Path) {
    let state = crate::auth::AuthState::new(pool.clone(), "https://localhost").unwrap();
    let app = crate::http::library_router(state, Arc::new(Files::open(media).unwrap()));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
            .fetch_one(pool)
            .await
            .unwrap(),
        2
    );
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT json_extract(options_json,'$.batch_id') FROM audio_renditions WHERE provider_kind='colab' AND created_by='u' AND reference_voice_id='v' AND provider_label='Google Colab'").fetch_one(pool).await.unwrap(),"batch");
    assert_eq!(
        fs::read(media.join("reference_voices/u/v.wav")).unwrap(),
        b"synthetic"
    );
    for user in ["u", "other"] {
        let token = format!("{user:0>43}");
        sqlx::query("INSERT OR REPLACE INTO auth_sessions(id,user_id,token_hash,csrf_hash,auth_version,created_at_ms,expires_at_ms) SELECT id,id,?,zeroblob(32),auth_version,1,9999999999999 FROM users WHERE id=?").bind(Sha256::digest(token.as_bytes()).to_vec()).bind(user).execute(pool).await.unwrap();
        for path in [
            format!("/audio/{AUDIO}/file"),
            "/books/b/listening".into(),
            format!("/playback/progress?rendition_ids={AUDIO}"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1{path}"))
                        .header("cookie", format!("__Host-taleshelf={token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            if user == "other" {
                assert_eq!(response.status(), 404, "{path}");
                continue;
            }
            assert_eq!(response.status(), 200, "{path}");
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            if path.ends_with("/file") {
                assert_eq!(Sha256::digest(bytes), Sha256::digest(b"synthetic-history"));
            } else {
                let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                let item = if path.starts_with("/books") {
                    &data
                } else {
                    &data["items"][0]
                };
                assert_eq!(item["position_ms"], 425);
                assert_eq!(item["rendition_id"], AUDIO);
            }
        }
    }
}

#[tokio::test]
async fn upgrade_and_offline_restore_preserve_owner_audio_and_shared_state() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let pool = configured(&db, &media).await;
    check_history(&pool, &media).await;
    let state = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    sqlx::query("UPDATE colab_batches SET cleanup_pending=1")
        .execute(&pool)
        .await
        .unwrap();
    let blocked = archive(dir.path(), &pool, 33).await;
    let error = restore(&blocked, state.path(), target.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("cleanup_pending=1"), "{error}");
    empty(state.path()).unwrap();
    empty(target.path()).unwrap();
    sqlx::query("UPDATE colab_batches SET cleanup_pending=0")
        .execute(&pool)
        .await
        .unwrap();
    let ready = archive(dir.path(), &pool, 33).await;
    pool.close().await;
    restore(&ready, state.path(), target.path()).await.unwrap();
    db::migrate(&db).await.unwrap();
    for (path, files) in [
        (db, media.as_path()),
        (state.path().join("app.sqlite"), target.path()),
    ] {
        db::migrate(&path).await.unwrap();
        let pool = db::open_checked(&path).await.unwrap();
        check_history(&pool, files).await;
        let keys: Vec<(String, String)> =
            sqlx::query_as("SELECT user_id,key FROM idempotency_keys ORDER BY user_id,key")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            keys,
            [
                ("other".into(), "dispatch".into()),
                ("u".into(), "malformed".into()),
                ("u".into(), "ordinary".into())
            ]
        );
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM tts_providers,stt_settings WHERE tts_providers.secret_envelope=x'0708' AND stt_settings.secret_envelope=x'0506'").fetch_one(&pool).await.unwrap(),1);
        assert!(sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&pool)
            .await
            .unwrap()
            .is_empty());
    }
}
