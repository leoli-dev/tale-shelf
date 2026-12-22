use super::*;
pub(super) async fn state() -> (tempfile::TempDir, TtsState) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic.sqlite");
    crate::db::migrate(&path).await.unwrap();
    let pool = crate::db::open_checked(&path).await.unwrap();
    let auth = AuthState::new(pool, "https://localhost").unwrap();
    (dir, TtsState::configured(auth, None, true))
}
fn config(id: &str, version: i64, timeout: u64) -> ProbeConfig {
    ProbeConfig {
        id: id.into(),
        version,
        kind: ProviderKind::Fake,
        url: "internal:".into(),
        settings: json!({}),
        envelope: None,
        timeout,
    }
}
pub(super) async fn insert(c: &mut SqliteConnection, id: &str) {
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','合成来源','internal:',2,500,60,1,1)").bind(id).execute(c).await.unwrap();
}
#[tokio::test]
async fn clients_publish_only_with_committed_lifecycle() {
    let (_dir, s) = state().await;
    let id = uuid::Uuid::new_v4().to_string();
    let observation = probe(&s, config(&id, 1, 60), true).await.unwrap();
    assert!(s.clients.lock().await.is_empty());
    let mut tx = s.auth.pool.begin().await.unwrap();
    insert(&mut tx, &id).await;
    let client = observation.client.clone();
    apply_probe(&mut tx, &id, observation).await.unwrap();
    commit_provider(&s, tx, &id, 1, client).await.unwrap();
    assert_eq!(s.clients.lock().await[&id].0, 1);
    // A failed create's deferred FK commit cannot publish its candidate client.
    let failed = uuid::Uuid::new_v4().to_string();
    let candidate = probe(&s, config(&failed, 1, 90), false).await.unwrap();
    let mut tx = s.auth.pool.begin().await.unwrap();
    sqlx::query("PRAGMA defer_foreign_keys=ON")
        .execute(&mut *tx)
        .await
        .unwrap();
    insert(&mut tx, &failed).await;
    sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,updated_at_ms) VALUES('bad','missing','bad','bad','manual',1)").execute(&mut *tx).await.unwrap();
    assert!(commit_provider(&s, tx, &failed, 1, candidate.client)
        .await
        .is_err());
    assert!(!s.clients.lock().await.contains_key(&failed));
    // A stale proposal uses a local client and cannot replace the committed one.
    let stale = probe(&s, config(&id, 2, 180), false).await.unwrap();
    assert_eq!(s.clients.lock().await[&id].1, 60);
    let mut tx = s.auth.pool.begin().await.unwrap();
    sqlx::query("UPDATE tts_providers SET version=2,request_timeout_s=120 WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
    commit_provider(&s, tx, &id, 2, None).await.unwrap();
    let mut tx = s.auth.pool.begin().await.unwrap();
    assert!(unchanged(&mut tx, &id, 1).await.is_err());
    tx.rollback().await.unwrap();
    drop(stale);
    assert!(s.clients.lock().await.is_empty());
    let (_, committed) = current_probe(&s, &id, false).await.unwrap();
    let client = committed.client.clone();
    let mut tx = s.auth.pool.begin().await.unwrap();
    apply_probe(&mut tx, &id, committed).await.unwrap();
    commit_provider(&s, tx, &id, 2, client).await.unwrap();
    assert_eq!(s.clients.lock().await[&id].1, 120);
    // Snapshot obtained before deletion, but probe begins after eviction.
    let snapshot = config(&id, 2, 120);
    let mut tx = s.auth.pool.begin().await.unwrap();
    sqlx::query("DELETE FROM tts_providers WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
    commit_provider(&s, tx, &id, 0, None).await.unwrap();
    let late = probe(&s, snapshot, false).await.unwrap();
    let mut tx = s.auth.pool.begin().await.unwrap();
    assert!(unchanged(&mut tx, &id, 2).await.is_err());
    tx.rollback().await.unwrap();
    drop(late);
    assert!(s.clients.lock().await.is_empty());
}
#[tokio::test]
async fn provider_read_snapshot_survives_concurrent_delete() {
    let (_dir, s) = state().await;
    let id = uuid::Uuid::new_v4().to_string();
    let mut c = s.auth.pool.acquire().await.unwrap();
    insert(&mut c, &id).await;
    drop(c);
    let mut snapshot = s.auth.pool.begin().await.unwrap();
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM tts_providers")
        .fetch_all(&mut *snapshot)
        .await
        .unwrap();
    sqlx::query("DELETE FROM tts_providers WHERE id=?")
        .bind(&id)
        .execute(&s.auth.pool)
        .await
        .unwrap();
    assert_eq!(
        provider(&mut snapshot, &ids[0])
            .await
            .unwrap()
            .get::<String, _>("id"),
        id
    );
}
