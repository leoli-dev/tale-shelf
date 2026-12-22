use super::*;
use tts::AdapterError;

async fn patch(f: &Fixture, h: &mut Http) {
    let (s, v) = h
        .call(
            "PATCH",
            &format!("/admin/tts/providers/{}", f.provider),
            Some("\"1\""),
            json!({"label":"当前维护配置","secret":null}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["version"], 2);
    assert_eq!(v["health_status"], "ok");
    let (s, v) = h
        .call(
            "POST",
            &format!("/admin/tts/providers/{}/test", f.provider),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}
async fn eligible(f: &Fixture) {
    let row=sqlx::query("SELECT version,health_status,health_message,health_checked_at_ms FROM tts_providers WHERE id=?").bind(&f.provider).fetch_one(&f.w.pool).await.unwrap();
    assert_eq!(row.get::<i64, _>("version"), 2);
    assert_eq!(row.get::<&str, _>("health_status"), "ok");
    assert!(row.get::<Option<String>, _>("health_message").is_none());
}

#[tokio::test]
async fn old_context_auth_and_offline_after_passing_patch_release_without_parking_source() {
    for marker in ["auth", "offline"] {
        let f = Fixture::new().await;
        let mut h = Http::new(&f).await;
        let first = format!(
            "{}合成首块",
            if marker == "auth" {
                "权".repeat(96)
            } else {
                "网".repeat(96)
            }
        );
        let id = f.add(&format!("{first}\n后续合成 [[fail:{marker}]]")).await;
        let unrelated = f.add("独立合成任务继续").await;
        sqlx::query("UPDATE tts_jobs SET model_key='fake-slow' WHERE id=?")
            .bind(&id)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
        let w = f.w.clone();
        let job = id.clone();
        let task = tokio::spawn(async move { w.execute(&job).await.unwrap() });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while tts::adapters::fake::calls(&first) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        patch(&f, &mut h).await;
        task.await.unwrap();
        eligible(&f).await;
        let row = sqlx::query("SELECT * FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(row.get::<&str, _>("status"), "queued");
        assert_eq!(row.get::<i64, _>("chunks_done"), 1);
        assert_eq!(row.get::<i64, _>("attempts"), 0);
        assert!(row.get::<Option<String>, _>("error_code").is_none());
        assert!(row.get::<Option<String>, _>("lease_owner").is_none());
        let path: String =
            sqlx::query_scalar("SELECT file_path FROM tts_job_chunks WHERE job_id=? AND ordinal=0")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        let bytes = std::fs::read(f.w.files.resolve(&path).unwrap()).unwrap();
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        set_order(&mut tx, &f.user, &[unrelated.clone(), id.clone()])
            .await
            .unwrap();
        tx.commit().await.unwrap();
        f.run(&unrelated).await;
        assert_eq!(f.status(&unrelated).await, "completed");
        eligible(&f).await;
        // Fresh claim reloads version 2. Its ordinary current-version error must still park.
        f.run(&id).await;
        assert_eq!(f.status(&id).await, "queued");
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT health_status FROM tts_providers WHERE id=?")
                .bind(&f.provider)
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            if marker == "auth" {
                "auth_failed"
            } else {
                "offline"
            }
        );
        assert_eq!(
            std::fs::read(f.w.files.resolve(path.as_str()).unwrap()).unwrap(),
            bytes
        );
        assert_eq!(
            tts::adapters::fake::calls(&first),
            1,
            "committed chunk must not be synthesized again"
        );
    }
}

#[tokio::test]
async fn stale_source_observation_preserves_retry_progress_controls_owner_pause_and_expiry() {
    for auth in [true, false] {
        for control in ["none", "pause", "cancel", "owner", "expired_cancel"] {
            let f = Fixture::new().await;
            let mut h = Http::new(&f).await;
            let id = f.add(&"提交后进度合成".repeat(30)).await;
            assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
            // A durable synthetic fixture isolates the result transaction from adapter timing.
            let path = format!("audio/tmp-jobs/{id}/0.mp3");
            f.w.files
                .write_atomic(&path, b"synthetic committed chunk fixture")
                .unwrap();
            sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path,duration_ms,attempts) VALUES(?,0,0,100,'done',?,1000,2),(?,1,100,180,'pending',NULL,NULL,2)").bind(&id).bind(&path).bind(&id).execute(&f.w.pool).await.unwrap();
            sqlx::query("UPDATE tts_jobs SET chunks_total=2,chunks_done=1,chars_done=100,attempts=3,next_attempt_at_ms=123,error_code='PRIOR',error_message='合成历史错误' WHERE id=?").bind(&id).execute(&f.w.pool).await.unwrap();
            patch(&f, &mut h).await;
            match control {
                "pause" => f.control(&id, "pause").await,
                "cancel" | "expired_cancel" => {
                    f.control(&id, "cancel").await;
                    f.control(&id, "pause").await;
                }
                "owner" => {
                    sqlx::query("INSERT INTO user_queue_state VALUES(?,1,1)")
                        .bind(&f.user)
                        .execute(&f.w.pool)
                        .await
                        .unwrap();
                }
                _ => {}
            }
            if control == "expired_cancel" {
                sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
                    .bind(&id)
                    .execute(&f.w.pool)
                    .await
                    .unwrap();
            }
            let before = sqlx::query("SELECT health_checked_at_ms FROM tts_providers WHERE id=?")
                .bind(&f.provider)
                .fetch_one(&f.w.pool)
                .await
                .unwrap()
                .get::<Option<i64>, _>(0);
            f.w.fail(
                &id,
                Some(1),
                Some(1),
                if auth {
                    AdapterError::Auth(String::new())
                } else {
                    AdapterError::Offline(String::new())
                },
            )
            .await
            .unwrap();
            eligible(&f).await;
            assert_eq!(
                before,
                sqlx::query_scalar::<_, Option<i64>>(
                    "SELECT health_checked_at_ms FROM tts_providers WHERE id=?"
                )
                .bind(&f.provider)
                .fetch_one(&f.w.pool)
                .await
                .unwrap()
            );
            if control == "expired_cancel" {
                assert_eq!(f.status(&id).await, "running");
                f.w.recover().await.unwrap();
            }
            let row = sqlx::query("SELECT * FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
            let expected = match control {
                "cancel" | "expired_cancel" => "canceled",
                "pause" => "paused",
                _ => "queued",
            };
            assert_eq!(row.get::<&str, _>("status"), expected);
            assert_eq!(row.get::<i64, _>("attempts"), 3);
            assert_eq!(
                row.get::<Option<i64>, _>("next_attempt_at_ms"),
                if control == "cancel" || control == "expired_cancel" {
                    None
                } else {
                    Some(123)
                }
            );
            assert_eq!(row.get::<&str, _>("error_code"), "PRIOR");
            assert_eq!(row.get::<&str, _>("error_message"), "合成历史错误");
            assert!(row.get::<Option<String>, _>("lease_owner").is_none());
            assert!(row.get::<Option<String>, _>("control").is_none());
            if expected == "canceled" {
                assert_eq!(row.get::<i64, _>("chunks_done"), 0);
                assert_eq!(row.get::<i64, _>("chars_done"), 0);
                assert_eq!(
                    sqlx::query_scalar::<_, i64>(
                        "SELECT count(*) FROM tts_job_chunks WHERE job_id=?"
                    )
                    .bind(&id)
                    .fetch_one(&f.w.pool)
                    .await
                    .unwrap(),
                    0
                );
                f.w.cleanup().await.unwrap();
                assert!(!f.w.files.resolve(&path).unwrap().exists());
            } else {
                assert_eq!(row.get::<i64, _>("chunks_done"), 1);
                assert_eq!(row.get::<i64, _>("chars_done"), 100);
                assert_eq!(
                    std::fs::read(f.w.files.resolve(&path).unwrap()).unwrap(),
                    b"synthetic committed chunk fixture"
                );
                assert_eq!(
                    sqlx::query_scalar::<_, i64>(
                        "SELECT attempts FROM tts_job_chunks WHERE job_id=? AND ordinal=1"
                    )
                    .bind(&id)
                    .fetch_one(&f.w.pool)
                    .await
                    .unwrap(),
                    2
                );
            }
            if control == "owner" || control == "pause" {
                assert!(f.w.claim().await.unwrap().is_none());
            }
        }
    }
}
