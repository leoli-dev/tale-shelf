use super::*;
pub(super) async fn demo(f: &Fixture) -> (String, String) {
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let (v, _) = tts::demo::enqueue(
        &mut tx,
        &f.user,
        &f.model,
        "fake-low",
        &json!({}),
        Some(&f.w.files),
        false,
    )
    .await
    .unwrap();
    let clip = v["id"].as_str().unwrap().to_string();
    let job = sqlx::query_scalar("SELECT job_id FROM tts_demo_clips WHERE id=?")
        .bind(&clip)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (clip, job)
}
#[tokio::test]
async fn demo_priority_over_section_jobs() {
    let f = Fixture::new().await;
    let mut sections = Vec::new();
    for _ in 0..5 {
        sections.push(f.add("合成队列文本。").await);
    }
    let (_, job) = demo(&f).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let queue = views::queue(&mut tx, &f.user).await.unwrap();
    assert_eq!(queue["active"].as_array().unwrap().len(), 5);
    assert!(queue["active"]
        .as_array()
        .unwrap()
        .iter()
        .all(|j| j["kind"] == "section"));
    assert_eq!(
        views::job(&mut tx, &f.user, &sections[0]).await.unwrap()["position"],
        2
    );
    assert!(views::job(&mut tx, &f.user, &job).await.is_err());
    for action in ["pause", "cancel", "retry", "resume"] {
        assert!(apply_control(&mut tx, &f.user, &job, action).await.is_err());
    }
    set_order(&mut tx, &f.user, &sections).await.unwrap();
    let mut wrong = sections.clone();
    wrong.push(job.clone());
    assert!(set_order(&mut tx, &f.user, &wrong).await.is_err());
    tx.commit().await.unwrap();
    f.run(&job).await;
    assert_eq!(f.w.claim().await.unwrap(), Some(sections[0].clone()));
    assert!(f.w.claim().await.unwrap().is_none()); // demo and section share one provider slot
}
#[tokio::test]
async fn demo_projection_follows_retry_eligibility_and_retains_occupied_slots() {
    let f = Fixture::new().await;
    let section = f.add("合成队列文本。").await;
    sqlx::query("INSERT INTO tts_model_speed VALUES(?,'fake-fast',10,1,1)")
        .bind(&f.provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (_, job) = demo(&f).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let baseline = views::job(&mut tx, &f.user, &section).await.unwrap();
    assert_eq!(baseline["position"], 2);
    for (status, timestamp, eligible) in [
        ("retry_wait", Some(crate::auth::now_ms() + 60_000), false),
        ("retry_wait", None, false),
        ("queued", Some(crate::auth::now_ms() + 60_000), false),
        ("retry_wait", Some(0), true),
        ("queued", None, true),
    ] {
        sqlx::query("UPDATE tts_jobs SET status=?,next_attempt_at_ms=? WHERE id=?")
            .bind(status)
            .bind(timestamp)
            .bind(&job)
            .execute(&mut *tx)
            .await
            .unwrap();
        let projected = views::job(&mut tx, &f.user, &section).await.unwrap();
        assert_eq!(projected["position"], if eligible { 2 } else { 1 });
        if eligible {
            assert_eq!(projected["eta_seconds"], baseline["eta_seconds"]);
        } else {
            assert!(
                projected["eta_seconds"].as_i64().unwrap()
                    < baseline["eta_seconds"].as_i64().unwrap()
            );
        }
    }
    tx.commit().await.unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(job.clone()));
    let mut tx = f.w.pool.begin().await.unwrap();
    let occupied = views::job(&mut tx, &f.user, &section).await.unwrap();
    assert_eq!(occupied["position"], 1);
    assert_eq!(occupied["eta_seconds"], baseline["eta_seconds"]);
    tx.rollback().await.unwrap();
    assert!(f.w.claim().await.unwrap().is_none());
    sqlx::query("UPDATE tts_jobs SET status='retry_wait',next_attempt_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms() + 60_000)
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(section.clone()));
    // Existing section retry projection intentionally stays unchanged.
    sqlx::query("UPDATE tts_jobs SET status='retry_wait',next_attempt_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms() + 60_000)
        .bind(&section)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let next = f.add("另一段合成队列文本。").await;
    let mut tx = f.w.pool.begin().await.unwrap();
    assert_eq!(
        views::job(&mut tx, &f.user, &next).await.unwrap()["position"],
        2
    );
    tx.rollback().await.unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(next));
}
#[tokio::test]
async fn demo_ignores_user_pause() {
    let f = Fixture::new().await;
    let section = f.add("暂停队列合成文本。").await;
    sqlx::query("INSERT INTO user_queue_state(user_id,paused,updated_at_ms) VALUES(?,1,1)")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (clip, job) = demo(&f).await;
    f.run(&job).await;
    assert_eq!(f.status(&job).await, "completed");
    assert_eq!(f.status(&section).await, "queued");
    assert!(f.w.claim().await.unwrap().is_none());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM tts_demo_clips WHERE id=?")
            .bind(clip)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        "ready"
    );
}
#[tokio::test]
async fn demo_retry_lease_recovery_missing_file_and_orphan_cleanup() {
    let f = Fixture::new().await;
    let (clip, job) = demo(&f).await;
    assert_eq!(f.w.claim().await.unwrap(), Some(job.clone()));
    f.w.fail(
        &job,
        None,
        None,
        tts::AdapterError::BadResponse(String::new()),
    )
    .await
    .unwrap();
    assert_eq!(f.status(&job).await, "retry_wait");
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(job.clone()));
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.recover().await.unwrap();
    f.run(&job).await;
    let file: String = sqlx::query_scalar("SELECT file_path FROM tts_demo_clips WHERE id=?")
        .bind(&clip)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let orphan = format!("demo/{}/{}.mp3", f.provider, uuid::Uuid::new_v4());
    f.w.files.write_atomic(&orphan, b"orphan").unwrap();
    let unknown = format!("demo/{}/keep.txt", f.provider);
    f.w.files.write_atomic(&unknown, b"preserve").unwrap();
    f.w.cleanup().await.unwrap();
    assert!(f.w.files.resolve(&file).unwrap().exists());
    assert!(!f.w.files.resolve(&orphan).unwrap().exists());
    assert!(f.w.files.resolve(&unknown).unwrap().exists());
    sqlx::query("UPDATE tts_jobs SET finished_at_ms=0 WHERE id=?")
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.cleanup().await.unwrap();
    let retained = sqlx::query("SELECT status,job_id FROM tts_demo_clips WHERE id=?")
        .bind(&clip)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(retained.get::<&str, _>("status"), "ready");
    assert!(retained.get::<Option<String>, _>("job_id").is_none());
    assert!(f.w.files.resolve(&file).unwrap().exists());
    std::fs::remove_file(f.w.files.resolve(&file).unwrap()).unwrap();
    let (next, _) = demo(&f).await;
    assert_ne!(next, clip);
    // Regeneration of an active lease must retain the slot and coalesce.
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let (_, new) = tts::demo::enqueue(
        &mut tx,
        &f.user,
        &f.model,
        "fake-low",
        &json!({}),
        Some(&f.w.files),
        true,
    )
    .await
    .unwrap();
    assert!(!new);
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn demo_publication_rollback_and_expired_lease_do_not_publish() {
    let f = Fixture::new().await;
    let (clip, job) = demo(&f).await;
    sqlx::query("CREATE TRIGGER synthetic_demo_failure BEFORE UPDATE OF status ON tts_demo_clips WHEN new.status='ready' BEGIN SELECT RAISE(ABORT,'synthetic rollback'); END").execute(&f.w.pool).await.unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(job.clone()));
    assert!(f.w.execute(&job).await.is_err());
    let path = format!("demo/{}/{clip}.mp3", f.provider);
    assert!(!f.w.files.resolve(&path).unwrap().exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM tts_demo_clips WHERE id=?")
            .bind(&clip)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        "pending"
    );
    sqlx::query("DROP TRIGGER synthetic_demo_failure")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.execute(&job).await.unwrap();
    assert!(!f.w.files.resolve(&path).unwrap().exists());
    f.w.recover().await.unwrap();
    sqlx::query("UPDATE tts_jobs SET error_code='MEDIA_STAGE',error_message='synthetic storage failure' WHERE id=?").bind(&job).execute(&f.w.pool).await.unwrap();
    f.run(&job).await;
    assert!(f.w.files.resolve(&path).unwrap().exists());
    assert!(sqlx::query_scalar::<_,bool>("SELECT status='completed' AND error_code IS NULL AND error_message IS NULL FROM tts_jobs WHERE id=?").bind(&job).fetch_one(&f.w.pool).await.unwrap());
}
