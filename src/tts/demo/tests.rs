use super::*;
#[tokio::test]
async fn demo_migration_from_eight_preserves_catalog_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic-upgrade.sqlite");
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
            crate::db::MIGRATOR
                .iter()
                .filter(|m| m.version <= 8)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prefix.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('synthetic-provider','fake','保留目录','internal:',1,100,60,1,1)").execute(&pool).await.unwrap();
    pool.close().await;
    crate::db::migrate(&path).await.unwrap();
    crate::db::migrate(&path).await.unwrap();
    let pool = crate::db::open_checked(&path).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT label FROM tts_providers")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "保留目录"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_demo_clips")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await
        .unwrap()
        .is_empty());
}
#[test]
fn demo_sample_language_resolution() {
    for (options, voice, want) in [
        (
            json!({"language":"en","language_boost":"Japanese"}),
            Some("zh"),
            "en",
        ),
        (json!({"language_boost":"Chinese,Yue"}), Some("en"), "yue"),
        (json!({"language":"auto"}), Some("ja"), "ja"),
        (json!({}), Some("ko-KR"), "ko"),
        (json!({}), None, "zh"),
    ] {
        assert_eq!(language(&options, voice), want);
        assert!(!sample(want).is_empty());
    }
}
