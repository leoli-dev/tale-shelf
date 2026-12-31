use super::*;
use crate::{db, files::Files};

#[tokio::test]
async fn factory_upgrade_and_restore_from_52_append_breeze_without_granting_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let pool = retirement::legacy(&path, 52).await;
    sqlx::raw_sql("
        INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,version,enabled,created_at_ms,updated_at_ms)
        VALUES ('f','factory','工厂','https://example.invalid',1,100,300,7,1,1,1),
               ('off','factory','停用','https://example.invalid',1,100,300,3,0,1,1),
               ('vs','voicestudio','其他','https://example.invalid',1,100,300,2,1,1,1);
        INSERT INTO tts_models(id,provider_id,model_key,display_name,sort_order,capabilities_json,option_schema_json,default_options_json,clone_enabled,created_at_ms,updated_at_ms)
        VALUES ('q','f','qwen3-tts','自定义名称',5,'{}','{}','{\"speed\":1.25}',1,1,1),
               ('c','f','cosyvoice3','CosyVoice3',2,'{}','{}','{}',0,1,1);
    ").execute(&pool).await.unwrap();
    let snapshot = retirement::archive(dir.path(), &pool, 52).await;
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let state = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    restore(&snapshot, state.path(), media.path())
        .await
        .unwrap();
    let catalog = crate::tts::factory::provider::catalog();
    let breeze = catalog
        .models
        .iter()
        .find(|m| m.model_key == "breeze-tts-2")
        .unwrap();
    for db_path in [path, state.path().join("app.sqlite")] {
        let pool = db::open_checked(&db_path).await.unwrap();
        let rows = sqlx::query(
            "SELECT * FROM tts_models WHERE model_key='breeze-tts-2' ORDER BY provider_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get::<&str, _>("provider_id"), "f");
        assert_eq!(rows[0].get::<i64, _>("sort_order"), 6);
        assert_eq!(rows[1].get::<&str, _>("provider_id"), "off");
        for row in rows {
            let json =
                |name: &str| serde_json::from_str::<serde_json::Value>(row.get(name)).unwrap();
            assert_eq!(row.get::<&str, _>("display_name"), breeze.display_name);
            assert!(row.get::<bool, _>("present"));
            assert_ne!(row.get::<Option<bool>, _>("clone_enabled"), Some(true));
            assert_eq!(
                json("capabilities_json"),
                serde_json::json!(breeze.capabilities)
            );
            assert_eq!(
                json("option_schema_json"),
                serde_json::json!(breeze.option_schema)
            );
            assert_eq!(
                json("default_options_json"),
                serde_json::json!(breeze.default_options)
            );
        }
        let unchanged: bool = sqlx::query_scalar(
            "SELECT EXISTS(
            SELECT 1 FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
            WHERE p.id='f' AND p.version=7 AND m.id='q' AND m.clone_enabled=1
            AND m.display_name='自定义名称' AND json_extract(m.default_options_json,'$.speed')=1.25
        ) AND NOT EXISTS(SELECT 1 FROM tts_models WHERE provider_id='vs')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(unchanged);
    }
}

#[tokio::test]
async fn factory_reports_survive_backup_restore_and_attempts_restore_quarantined() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("app.sqlite");
    db::migrate(&db_path).await.unwrap();
    let pool = db::open_checked(&db_path).await.unwrap();
    let media = Files::open(&dir.path().join("media")).unwrap();
    seed(&pool, &media).await;
    let timeline = r#"{"version":1,"chunks":[]}"#.to_string();
    let quality = r#"{"version":1,"verdict":"passed_with_warnings"}"#.to_string();
    let hash = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    sqlx::raw_sql(
        "UPDATE tts_providers SET kind='factory',base_url='https://factory.invalid' WHERE id='p';
         INSERT INTO tts_factory_jobs(job_id,owner_id,revision_id,provider_id,provider_version,model_id,model_key,
             reference_id,reference_version,reference_hash,origin,ca_sha256,text_sha256,config_sha256,options,readings,breaks)
             VALUES('j','u','r','p',1,'m','qwen3-tts','v',1,'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
             'https://factory.invalid','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
             'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
             'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','{}','[]','[]');
         INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,expected_sha256,request_sha256,
             remote_phase,resource_id) VALUES('task','j',1,1,'ready',
             'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
             'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','ready','22222222-2222-4222-8222-222222222222');
         INSERT INTO tts_factory_deletions(task_id,provider_id,origin,ca_sha256,expected_sha256,holds_slot)
             VALUES('delete-me','p','https://factory.invalid',
             'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
             'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',0);
         UPDATE tts_jobs SET status='failed',finished_at_ms=2 WHERE id='j';
        ",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tts_factory_reports(rendition_id,job_id,task_id,resource_id,revision_id,
         request_sha256,text_sha256,audio_sha256,timeline_sha256,quality_sha256,
         timeline_json,quality_json,summary_json,verdict,warnings_json,warning_count,
         duration_ms,samples,created_at_ms)
         VALUES('a','j','task','22222222-2222-4222-8222-222222222222','r',
         ?1,?1,?1,?2,?3,?4,?5,
         '{\"total_chars\":0,\"failed_chars\":0,\"failed_segments\":0,\"failed_char_percent\":0,\"max_failed_char_percent\":10}',
         'passed_with_warnings','[]',0,1000,24000,1)",
    )
    .bind("a".repeat(64))
    .bind(hash(&timeline))
    .bind(hash(&quality))
    .bind(&timeline)
    .bind(&quality)
    .execute(&pool)
    .await
    .unwrap();
    let root = dir.path().join("backups");
    let id = queue(&pool).await;
    tick(&pool, &media, &root).await.unwrap();
    let row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("status"), "ready");
    let archive = root.join(row.get::<String, _>("file_name"));
    let state = tempfile::tempdir().unwrap();
    let restored = tempfile::tempdir().unwrap();
    restore(&archive, state.path(), restored.path())
        .await
        .unwrap();
    let snap = db::open_checked(&state.path().join("app.sqlite"))
        .await
        .unwrap();
    let (raw_timeline, raw_quality, verdict, revision): (String, String, String, String) = sqlx::query_as(
        "SELECT timeline_json,quality_json,verdict,revision_id FROM tts_factory_reports WHERE rendition_id='a'",
    )
    .fetch_one(&snap)
    .await
    .unwrap();
    assert_eq!(raw_timeline, timeline);
    assert_eq!(raw_quality, quality);
    assert_eq!(verdict, "passed_with_warnings");
    assert_eq!(revision, "r");
    let phase: String =
        sqlx::query_scalar("SELECT phase FROM tts_factory_attempts WHERE task_id='task'")
            .fetch_one(&snap)
            .await
            .unwrap();
    assert_eq!(phase, "restored");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_factory_deletions")
            .fetch_one(&snap)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audio_renditions WHERE id='a' AND file_path='audio/test.mp3'",
        )
        .fetch_one(&snap)
        .await
        .unwrap(),
        1
    );
    assert!(restored.path().join("audio/test.mp3").exists());
}

#[tokio::test]
async fn factory_upgrade_and_restore_from_46_preserve_provider_dependents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let media = dir.path().join("media");
    let pool = retirement::legacy(&path, 46).await;
    let files = Files::open(&media).unwrap();
    seed(&pool, &files).await;
    files
        .write_atomic("reference_voices/u/v.wav", b"synthetic")
        .unwrap();
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,file_path,byte_size,file_sha256,duration_ms,created_at_ms,updated_at_ms) VALUES('v','u','private','reference_voices/u/v.wav',9,?,5000,1,1)")
        .bind(format!("{:x}",Sha256::digest(b"synthetic"))).execute(&pool).await.unwrap();
    sqlx::raw_sql("
        UPDATE tts_providers SET kind='voicestudio',version=7,secret_envelope=x'0405';
        INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,clone_enabled,created_at_ms,updated_at_ms)
            VALUES('m','p','qwen3-tts','Qwen','{}','{}',1,1,1);
        INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,updated_at_ms)
            VALUES('voice','p','default','default','builtin',1);
        INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,is_site_default,created_at_ms,updated_at_ms)
            VALUES('t','p','qwen3-tts','default','{}','Qwen',1,1,1);
        INSERT INTO book_tts_defaults(book_id,model_id,preset_id,updated_at_ms) VALUES('b','m','t',1);
        INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,created_at_ms,last_used_at_ms)
            SELECT 'old','v','p',file_sha256,'profile',1,1 FROM reference_voices;
    ").execute(&pool).await.unwrap();
    assert!(db::open_checked(&path).await.is_err());
    let snapshot = retirement::archive(dir.path(), &pool, 46).await;
    pool.close().await;
    let state = tempfile::tempdir().unwrap();
    let restored = tempfile::tempdir().unwrap();
    restore(&snapshot, state.path(), restored.path())
        .await
        .unwrap();
    for (db, root) in [
        (path, media.as_path()),
        (state.path().join("app.sqlite"), restored.path()),
    ] {
        db::migrate(&db).await.unwrap();
        let pool = db::open_checked(&db).await.unwrap();
        let preserved: bool = sqlx::query_scalar("SELECT EXISTS(
            SELECT 1 FROM tts_providers p JOIN tts_models m ON m.provider_id=p.id
            JOIN tts_presets t ON t.provider_id=p.id AND t.model_key=m.model_key
            JOIN book_tts_defaults d ON d.model_id=m.id AND d.preset_id=t.id
            JOIN tts_slots j ON j.slot=p.id AND j.book_id=d.book_id
            JOIN eligible_recordings a ON a.book_id=d.book_id
            JOIN reference_voice_bindings b ON b.provider_id=p.id
            JOIN tts_private_voice_ids v ON v.provider_id=p.id AND v.remote_voice_id=b.remote_voice_id
            JOIN tts_voices s ON s.provider_id=p.id AND s.voice_key=t.voice_key
            WHERE p.kind='voicestudio' AND p.version=7 AND p.secret_envelope=x'0405'
              AND t.is_site_default AND m.clone_enabled AND j.id='j' AND a.id='a' AND b.id='old')")
            .fetch_one(&pool).await.unwrap();
        assert!(preserved);
        assert_eq!(
            fs::read(root.join("reference_voices/u/v.wav")).unwrap(),
            b"synthetic"
        );
        assert_eq!(
            fs::read(root.join("audio/test.mp3")).unwrap(),
            b"synthetic-audio"
        );
        sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,created_at_ms,last_used_at_ms) VALUES('new','v','p',lower(hex(randomblob(32))),' Other ',1,1)")
            .execute(&pool).await.unwrap();
        assert!(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM tts_private_voice_ids WHERE remote_voice_id='other')"
        )
        .fetch_one(&pool)
        .await
        .unwrap());
        for kind in ["", "unknown"] {
            assert!(sqlx::query("UPDATE tts_providers SET kind=?")
                .bind(kind)
                .execute(&pool)
                .await
                .is_err());
        }
        assert!(sqlx::query("INSERT INTO tts_providers(id,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('x','x','x',1,100,10,1,1)").execute(&pool).await.is_err());
        assert!(sqlx::query("UPDATE tts_providers SET max_concurrency=0")
            .execute(&pool)
            .await
            .is_err());
        assert!(sqlx::query("UPDATE tts_models SET model_key='bad'")
            .execute(&pool)
            .await
            .is_err());
        assert!(sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,created_at_ms,updated_at_ms) SELECT 'dup',provider_id,model_key,display_name,'{}','{}',1,1 FROM tts_models").execute(&pool).await.is_err());
        pool.close().await;
    }
}

#[tokio::test]
async fn factory_upgrade_from_47_does_not_infer_remote_work() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let files = Files::open(&dir.path().join("media")).unwrap();
    let pool = retirement::legacy(&path, 47).await;
    seed(&pool, &files).await;
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms)
        VALUES('factory','factory','source','https://example.invalid',1,100,300,1,1)").execute(&pool).await.unwrap();
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    let untouched:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_jobs WHERE id='j' AND status='queued')
        AND NOT EXISTS(SELECT 1 FROM tts_factory_attempts) AND NOT EXISTS(SELECT 1 FROM tts_factory_deletions)")
        .fetch_one(&pool).await.unwrap();
    assert!(untouched);
    sqlx::query("CREATE TABLE unexpected(id INTEGER)")
        .execute(&pool)
        .await
        .unwrap();
    assert!(db::open_checked(&path).await.is_err());
}

#[tokio::test]
async fn factory_upgrade_from_48_preserves_the_pending_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let files = Files::open(&dir.path().join("media")).unwrap();
    let pool = retirement::legacy(&path, 48).await;
    seed(&pool, &files).await;
    sqlx::raw_sql("
        INSERT INTO tts_factory_jobs(job_id,owner_id,revision_id,provider_id,provider_version,
            model_id,model_key,reference_id,reference_version,reference_hash,origin,ca_sha256,
            text_sha256,config_sha256,options,readings,breaks)
            VALUES('j','u','r','p',1,'m','qwen3-tts','v',1,'h','https://example.invalid','','h','h','{}','[]','[]');
        INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,retry_of,
            expected_sha256,request_sha256,reuse_until_ms) VALUES
            ('parent','j',1,0,'reusable',NULL,'h','h',1),
            ('child','j',2,1,'uncertain','parent','k',NULL,NULL);
    ").execute(&pool).await.unwrap();
    pool.close().await;
    let start = crate::auth::now_ms();
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    let preserved: bool = sqlx::query_scalar(
        "SELECT EXISTS(
        SELECT 1 FROM tts_factory_attempts p JOIN tts_factory_attempts c ON c.retry_of=p.task_id
        WHERE p.phase='reusable' AND p.reuse_until_ms=1 AND p.reclaim_after_ms>=?
        AND c.current AND c.phase='uncertain' AND c.expected_sha256='k'
        AND c.request_sha256 IS NULL AND c.reclaim_after_ms IS NULL)
        AND NOT EXISTS(SELECT 1 FROM tts_factory_deletions)",
    )
    .bind(start + 86_400_000 - 1)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(preserved);
}

#[tokio::test]
async fn factory_upgrade_and_restore_from_54_adds_claim_indexes_and_preserves_queue() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let files = Files::open(&dir.path().join("media")).unwrap();
    let pool = retirement::legacy(&path, 54).await;
    seed(&pool, &files).await;
    let sha = "a".repeat(64);
    let future_due = crate::auth::now_ms() + 60_000;
    sqlx::query(
        "UPDATE tts_providers SET kind='factory',base_url='https://factory.invalid',secret_envelope=zeroblob(32) WHERE id='p'",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tts_jobs SET status='retry_wait',next_attempt_at_ms=?,voice_key='' WHERE id='j'",
    )
    .bind(future_due)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,
            model_key,voice_key,options_json,status,priority,queue_rank,created_at_ms,updated_at_ms)
         VALUES('j2','u','section','b','s','r','p','qwen3-tts','','{}','queued',0,2,1,1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (jid, task, phase, req_sha) in [
        ("j", "task-poll", "poll", Some(sha.as_str())),
        ("j2", "task-pending", "pending", None),
    ] {
        sqlx::query(
            "INSERT INTO tts_factory_jobs(job_id,owner_id,revision_id,provider_id,provider_version,
                model_id,model_key,reference_id,reference_version,reference_hash,origin,ca_sha256,
                text_sha256,config_sha256,options,readings,breaks)
             VALUES(?,'u','r','p',1,'m','qwen3-tts','v',1,?,'https://factory.invalid',?,?,?,'{}','[]','[]')",
        )
        .bind(jid)
        .bind(&sha)
        .bind(&sha)
        .bind(&sha)
        .bind(&sha)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,expected_sha256,request_sha256)
             VALUES(?,?,1,1,?,?,?)",
        )
        .bind(task)
        .bind(jid)
        .bind(phase)
        .bind(&sha)
        .bind(req_sha)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO tts_factory_deletions(task_id,provider_id,origin,ca_sha256,expected_sha256,holds_slot)
         VALUES('del-54','p','https://factory.invalid',?,?,1)",
    )
    .bind(&sha)
    .bind(&sha)
    .execute(&pool)
    .await
    .unwrap();

    let snapshot = retirement::archive(dir.path(), &pool, 54).await;
    pool.close().await;

    db::migrate(&path).await.unwrap();
    let state = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    restore(&snapshot, state.path(), media.path())
        .await
        .unwrap();

    for db_path in [&path, &state.path().join("app.sqlite")] {
        let pool = db::open_checked(db_path).await.unwrap();
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type='index'
             AND name IN ('tts_factory_attempts_live_slot','tts_factory_deletions_slot')
             ORDER BY name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            indexes,
            vec![
                "tts_factory_attempts_live_slot",
                "tts_factory_deletions_slot"
            ]
        );
        pool.close().await;
    }

    // Live upgraded DB keeps in-flight poll/deletion fences and claims poll once due and clear.
    let upgraded = db::open_checked(&path).await.unwrap();
    let worker = crate::tts::worker::Worker::new(upgraded.clone(), std::sync::Arc::new(files));
    assert!(worker.claim().await.unwrap().is_none());
    sqlx::query("DELETE FROM tts_factory_deletions WHERE task_id='del-54'")
        .execute(&upgraded)
        .await
        .unwrap();
    assert!(worker.claim().await.unwrap().is_none());
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id='j'")
        .execute(&upgraded)
        .await
        .unwrap();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some("j"));
    upgraded.close().await;

    // Restored offline DB quarantines factory attempts and clears remote deletions.
    let restored = db::open_checked(&state.path().join("app.sqlite"))
        .await
        .unwrap();
    let del_count: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_factory_deletions")
        .fetch_one(&restored)
        .await
        .unwrap();
    assert_eq!(del_count, 0);
    let live_count: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_factory_live")
        .fetch_one(&restored)
        .await
        .unwrap();
    assert_eq!(live_count, 0);
    restored.close().await;
}
