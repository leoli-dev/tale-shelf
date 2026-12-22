use super::*;
#[tokio::test]
async fn whitespace_chunks_resume_without_audio_or_calls() {
    let f = Fixture::new().await;
    let text = format!(
        "{}{}{}{}{}",
        " ".repeat(250),
        "空白前测试".repeat(25),
        " ".repeat(250),
        "空白后测试".repeat(25),
        " ".repeat(250)
    );
    let id = f.add(&text).await;
    sqlx::query("UPDATE tts_jobs SET model_key='fake-slow'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.claim().await.unwrap();
    let w = f.w.clone();
    let job = id.clone();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    loop {
        let n:i64=sqlx::query_scalar("SELECT count(*) FROM tts_job_chunks WHERE job_id=? AND status='done' AND duration_ms=0 AND file_path IS NULL").bind(&id).fetch_one(&f.w.pool).await.unwrap();
        if n >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    task.abort();
    let _ = task.await;
    assert_eq!(tts::adapters::fake::calls(""), 0);
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.recover().await.unwrap();
    f.run(&id).await;
    let r = sqlx::query("SELECT * FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let map: Vec<Value> = serde_json::from_str(r.get("chunk_map_json")).unwrap();
    assert_eq!(map.first().unwrap()["start_char"], 0);
    assert_eq!(map.last().unwrap()["end_char"], text.chars().count());
    assert!(map.iter().filter(|v| v["start_ms"] == v["end_ms"]).count() >= 5);
    for pair in map.windows(2) {
        assert_eq!(pair[0]["end_char"], pair[1]["start_char"]);
        assert_eq!(pair[0]["end_ms"], pair[1]["start_ms"]);
    }
    assert_eq!(tts::adapters::fake::calls(""), 0);
    assert!(r.get::<i64, _>("duration_ms") > 0);
    f.w.cleanup().await.unwrap();
    assert_eq!(
        std::fs::read_dir(f.w.files.resolve(&format!("audio/tmp-jobs/{id}")).unwrap())
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn heartbeat_renews_during_long_adapter_request() {
    let f = Fixture::new().await;
    let id = f.add(&"长请求心跳测试".repeat(150)).await;
    sqlx::query("UPDATE tts_providers SET chunk_chars=5000")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET model_key='fake-slow'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.claim().await.unwrap();
    let initial: i64 = sqlx::query_scalar("SELECT lease_expires_at_ms FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let w = f.w.clone();
    let job = id.clone();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    tokio::time::timeout(std::time::Duration::from_secs(18), async {
        loop {
            let row =
                sqlx::query("SELECT lease_expires_at_ms,chunks_done FROM tts_jobs WHERE id=?")
                    .bind(&id)
                    .fetch_one(&f.w.pool)
                    .await
                    .unwrap();
            if row.get::<i64, _>("lease_expires_at_ms") > initial + 10000 {
                assert_eq!(row.get::<i64, _>("chunks_done"), 0);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn publication_rollback_removes_final_file_and_preserves_chunks() {
    let f = Fixture::new().await;
    let id = f.add("原子发布失败测试").await;
    sqlx::query("CREATE TRIGGER synthetic_publication_failure BEFORE INSERT ON audio_renditions BEGIN SELECT RAISE(ABORT,'synthetic failure'); END").execute(&f.w.pool).await.unwrap();
    f.w.claim().await.unwrap();
    assert!(f.w.execute(&id).await.is_err());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let row = sqlx::query("SELECT book_id,section_id,chunks_done FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(row.get::<i64, _>("chunks_done"), 1);
    let dir =
        f.w.files
            .resolve(&format!(
                "audio/{}/{}",
                row.get::<&str, _>("book_id"),
                row.get::<&str, _>("section_id")
            ))
            .unwrap();
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
    sqlx::query("DROP TRIGGER synthetic_publication_failure")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.recover().await.unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    f.w.files
        .write_atomic("audio/unowned/synthetic.mp3", b"synthetic unrelated media")
        .unwrap();
    f.w.cleanup().await.unwrap();
    assert!(f
        .w
        .files
        .resolve("audio/unowned/synthetic.mp3")
        .unwrap()
        .exists());
}

#[tokio::test]
async fn expired_controls_preserve_intent_and_cancel_can_retry() {
    let f = Fixture::new().await;
    for action in ["pause", "cancel"] {
        let id = f.add(&format!("崩溃控制 {action}")).await;
        f.w.claim().await.unwrap();
        f.control(&id, action).await;
        sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0,chunks_total=1 WHERE id=?")
            .bind(&id)
            .execute(&f.w.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status) VALUES(?,0,0,1,'pending')").bind(&id).execute(&f.w.pool).await.unwrap();
        f.w.recover().await.unwrap();
        assert_eq!(
            f.status(&id).await,
            if action == "pause" {
                "paused"
            } else {
                "canceled"
            }
        );
        if action == "cancel" {
            f.control(&id, "retry").await;
            f.run(&id).await;
            assert_eq!(f.status(&id).await, "completed");
        }
    }
}
#[tokio::test]
async fn owner_pause_yields_at_boundary_and_preserves_retry_and_individual_pause() {
    let f = Fixture::new().await;
    let id = f.add(&"暂停边界验证".repeat(40)).await;
    let individual = f.add("单独暂停保持").await;
    f.control(&individual, "pause").await;
    sqlx::query("UPDATE tts_jobs SET model_key='fake-slow' WHERE id=?")
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.claim().await.unwrap();
    let w = f.w.clone();
    let job = id.clone();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    // Wait for actual synthesis to start, then pause the owner while it is in flight.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    sqlx::query("INSERT INTO user_queue_state VALUES(?,1,1)")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    task.await.unwrap();
    assert_eq!(f.status(&id).await, "queued");
    assert!(f.w.claim().await.unwrap().is_none());
    let done: i64 = sqlx::query_scalar("SELECT chunks_done FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(done, 1);
    sqlx::query("UPDATE user_queue_state SET paused=0")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&individual).await, "paused");
    let retry = f.add("重试计时 [[fail:500]]").await;
    f.run(&retry).await;
    let deadline: i64 = sqlx::query_scalar("SELECT next_attempt_at_ms FROM tts_jobs WHERE id=?")
        .bind(&retry)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    f.control(&retry, "pause").await;
    f.control(&retry, "resume").await;
    assert!(f.w.claim().await.unwrap().is_none());
    let after: i64 = sqlx::query_scalar("SELECT next_attempt_at_ms FROM tts_jobs WHERE id=?")
        .bind(&retry)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(deadline, after);
}
#[tokio::test]
async fn shared_provider_labels_keep_identity_and_owner_scope() {
    let f = Fixture::new().await;
    let a = f.add("同名来源甲正文").await;
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,health_status,created_at_ms,updated_at_ms) VALUES('another-provider','fake','合成来源','internal:',1,100,60,'offline',1,1)").execute(&f.w.pool).await.unwrap();
    let mut tx = f.w.pool.begin().await.unwrap();
    tts::catalog::upsert(&mut tx, "another-provider", tts::adapters::fake::catalog())
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET enabled=1 WHERE provider_id='another-provider'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let b = f.add("同名来源乙正文").await;
    sqlx::query("UPDATE tts_jobs SET provider_id='another-provider' WHERE id=?")
        .bind(&b)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let mut c = f.w.pool.acquire().await.unwrap();
    let view = views::queue(&mut c, &f.user).await.unwrap();
    let jobs = view["active"].as_array().unwrap();
    assert_eq!(
        jobs.iter().find(|j| j["id"] == a).unwrap()["provider_id"],
        f.provider
    );
    assert_eq!(
        jobs.iter().find(|j| j["id"] == b).unwrap()["provider_id"],
        "another-provider"
    );
    assert!(jobs.iter().all(|j| j["provider_label"] == "合成来源"));
    let foreign = views::queue(&mut c, "unrelated-owner").await.unwrap();
    assert_eq!(foreign["active"], json!([]));
    assert_eq!(foreign["recent"], json!([]));
    assert!(views::job(&mut c, "unrelated-owner", &a).await.is_err());
}
