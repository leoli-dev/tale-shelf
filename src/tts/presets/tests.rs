use super::*;
use crate::db;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

async fn restore_prefix_archive(
    root: &std::path::Path,
    database: &std::path::Path,
) -> std::path::PathBuf {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(database))
        .await
        .unwrap();
    let mut counts = std::collections::BTreeMap::new();
    for (key, table) in [
        ("users", "users"),
        ("books", "books"),
        ("chapters", "chapters"),
        ("sections", "sections"),
        ("revisions", "section_revisions"),
        ("renditions", "audio_renditions"),
    ] {
        counts.insert(
            key,
            sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap(),
        );
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT max(version) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        12
    );
    pool.close().await;
    let db = std::fs::read(database).unwrap();
    let media: Vec<u8> = (0..123).collect();
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let manifest = json!({"format":"taleshelf-backup-v2","created_at_ms":1,"app_version":"synthetic-prefix-0012","schema_version":12,"counts":counts,"files":[{"rel_path":"app.sqlite","byte_size":db.len(),"sha256":digest(&db)},{"rel_path":"media/audio/old.mp3","byte_size":media.len(),"sha256":digest(&media)}]});
    let archive = root.join("populated-prefix.tar");
    let mut builder = tar::Builder::new(std::fs::File::create(&archive).unwrap());
    for (name, bytes) in [
        ("app.sqlite", db),
        ("media/audio/old.mp3", media.clone()),
        ("manifest.json", manifest.to_string().into_bytes()),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o600);
        header.set_size(bytes.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, name, bytes.as_slice())
            .unwrap();
    }
    builder.finish().unwrap();
    drop(builder);
    std::fs::write(
        root.join("populated-prefix.tar.sha256"),
        format!(
            "{}  populated-prefix.tar\n",
            digest(&std::fs::read(&archive).unwrap())
        ),
    )
    .unwrap();
    let state = root.join("restored-state");
    let files = root.join("restored-media");
    std::fs::create_dir(&state).unwrap();
    std::fs::create_dir(&files).unwrap();
    // Exact offline restore implementation called by the application's CLI:
    // verifies the v12 manifest/media before running the persisted v13 migrator.
    crate::backup::restore(&archive, &state, &files)
        .await
        .unwrap();
    assert_eq!(std::fs::read(files.join("audio/old.mp3")).unwrap(), media);
    state.join("app.sqlite")
}

async fn snapshot(pool: &SqlitePool, table: &str, columns: &[String]) -> String {
    let projection = columns
        .iter()
        .map(|c| format!("'{c}',\"{c}\""))
        .collect::<Vec<_>>()
        .join(",");
    sqlx::query_scalar(&format!("SELECT json_group_array(json_object({projection})) FROM (SELECT * FROM {table} ORDER BY id)")).fetch_one(pool).await.unwrap()
}
async fn columns(pool: &SqlitePool, table: &str) -> Vec<String> {
    sqlx::query(&format!("PRAGMA table_info({table})"))
        .fetch_all(pool)
        .await
        .unwrap()
        .iter()
        .map(|r| r.get("name"))
        .collect()
}

#[tokio::test]
async fn populated_0012_exact_persisted_upgrade_restore_collisions_and_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.sqlite");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let prefix = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            db::MIGRATOR
                .iter()
                .filter(|m| m.version <= 12)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prefix.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES('u','synthetic','synthetic','合成账号','unused','admin',1,1)").execute(&pool).await.unwrap();
    let schema = json!({"fields":[{"key":"speed","label":"语速","type":"number","default":1,"min":0.5,"max":2,"step":0.05},{"key":"emotion","label":"情绪","type":"enum","default":"","choices":[{"value":"","label":"自动"}]}]});
    for (pi, kind, total) in [(0, "minimax", 6), (1, "xai", 1), (2, "voicestudio", 3)] {
        let p = format!("p{pi}");
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,?,?,'https://synthetic.invalid',1,500,60,?,1)").bind(&p).bind(kind).bind(format!("合成 {kind}")).bind(pi).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,present,updated_at_ms) VALUES(?,?,'voice','CaseVoice','builtin',1,1)").bind(format!("v{pi}")).bind(&p).execute(&pool).await.unwrap();
        for mi in 0..total {
            let display = match (pi, mi) {
                (0, 0) => "MiXeD".into(),
                (0, 1) => "mixed".into(),
                (0, 2) => "MiXeD · CaseVoice（2）".into(),
                _ => "长".repeat(90),
            };
            sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,enabled,sort_order,default_voice_key,capabilities_json,option_schema_json,default_options_json,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,'voice','{}',?,? ,1,1)").bind(format!("m{pi}-{mi}")).bind(&p).bind(format!("model-{mi}")).bind(display).bind(!(pi==2&&mi==2)).bind(mi).bind(schema.to_string()).bind("{\"speed\":1, \"emotion\":\"\"}").execute(&pool).await.unwrap();
        }
    }
    sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,updated_at_ms) VALUES('suffix-voice','p0','suffix','CaseVoice（2）','builtin',1)").execute(&pool).await.unwrap();
    sqlx::query(
        "UPDATE tts_models SET display_name='MiXeD',default_voice_key='suffix' WHERE id='m0-2'",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (i, model, options) in [
        (0, "m0-0", "{\"emotion\":\"\",\"speed\":1.0}"),
        (1, "m0-0", "{\"speed\":0.85,\"emotion\":\"\"}"),
        (2, "m2-2", "{\"speed\":1,\"emotion\":\"\"}"),
        (3, "m0-0", "{\"speed\":1.2,\"emotion\":\"\"}"),
    ] {
        sqlx::query(
            "INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,'u',?,1,1)",
        )
        .bind(format!("b{i}"))
        .bind("书".repeat(80))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO book_tts_defaults(book_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,?,'voice',?,123)").bind(format!("b{i}")).bind(model).bind(options).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES('c','b0','章',0,1,1)").execute(&pool).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms) VALUES('s','c','节',0,'r',1,1)").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES('r','s',1,'历史原文',4,?,'paste','u',1)").bind("0".repeat(64)).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) VALUES('job','u','section','b0','s','r','p0','model-0','voice','{ \"speed\": 1.0 }','completed',7,12,34)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) VALUES('audio','b0','s','r','p0','minimax','原来源','model-0','旧模型','voice','旧声音','{ \"speed\": 1.0 }','audio/old.mp3',123,456,'[]','u',789)").execute(&pool).await.unwrap();
    let jc = columns(&pool, "tts_jobs").await;
    let ac = columns(&pool, "audio_renditions").await;
    let jobs = snapshot(&pool, "tts_jobs", &jc).await;
    let audio = snapshot(&pool, "audio_renditions", &ac).await;
    let backup = dir.path().join("backup.sqlite");
    sqlx::query("VACUUM INTO ?")
        .bind(backup.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let restored = restore_prefix_archive(dir.path(), &backup).await;
    let mut expected = None;
    for database in [&path, &backup, &restored] {
        db::migrate(database).await.unwrap();
        db::migrate(database).await.unwrap();
        let pool = db::open_checked(database).await.unwrap();
        assert_eq!(snapshot(&pool, "tts_jobs", &jc).await, jobs);
        assert_eq!(snapshot(&pool, "audio_renditions", &ac).await, audio);
        let rows = sqlx::query("SELECT * FROM tts_presets ORDER BY sort_order,id")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(rows.len(), 12);
        assert_eq!(rows[0].get::<&str, _>("name"), "MiXeD · CaseVoice");
        assert_eq!(rows[1].get::<&str, _>("name"), "mixed · CaseVoice（2）");
        assert_eq!(
            rows[2].get::<&str, _>("name"),
            "MiXeD · CaseVoice（2）（2）"
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r.get::<bool, _>("is_site_default"))
                .count(),
            1
        );
        assert!(rows[0].get::<bool, _>("is_site_default"));
        assert!(rows
            .iter()
            .all(|r| (1..=40).contains(&r.get::<&str, _>("name").chars().count())));
        let mapped: Vec<String> =
            sqlx::query_scalar("SELECT preset_id FROM book_tts_defaults ORDER BY book_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(mapped[0], "legacy-model-m0-0");
        assert_eq!(
            &mapped[1..],
            &["legacy-book-b1", "legacy-book-b2", "legacy-book-b3"]
        );
        assert!(rows
            .iter()
            .filter(|r| r.get::<Option<&str>, _>("migration_book_id").is_some())
            .all(|r| !r.get::<bool, _>("enabled")));
        let contents = snapshot(&pool, "tts_presets", &columns(&pool, "tts_presets").await).await;
        if let Some(previous) = &expected {
            assert_eq!(&contents, previous)
        } else {
            expected = Some(contents)
        }
        assert!(sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&pool)
            .await
            .unwrap()
            .is_empty());
        let model_options: String =
            sqlx::query_scalar("SELECT options_json FROM tts_presets WHERE id='legacy-model-m0-0'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(model_options, "{\"speed\":1, \"emotion\":\"\"}");
        pool.close().await;
    }
}
