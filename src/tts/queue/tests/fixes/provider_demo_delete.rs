use super::*;
use std::future::Future;

fn stage_count(f: &Fixture) -> usize {
    std::fs::read_dir(f.w.files.resolve("tmp").unwrap())
        .unwrap()
        .map(|owner| {
            std::fs::read_dir(owner.unwrap().path())
                .unwrap()
                .filter(|entry| entry.as_ref().unwrap().file_name() != ".owner")
                .count()
        })
        .sum()
}

async fn assert_deleted(f: &Fixture) {
    for table in [
        "tts_providers",
        "tts_demo_clips",
        "tts_jobs",
        "tts_job_chunks",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            0,
            "{table}"
        );
    }
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&f.w.pool)
        .await
        .unwrap()
        .is_empty());
    assert!(f.w.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn pending_demo_does_not_trap_unusable_provider_deletion() {
    for (health, enabled) in [("auth_failed", true), ("offline", true), ("ok", false)] {
        let f = Fixture::new().await;
        let mut h = Http::new(&f).await;
        let (ready, ready_job) = super::super::demos::demo(&f).await;
        f.run(&ready_job).await;
        let file: String = sqlx::query_scalar("SELECT file_path FROM tts_demo_clips WHERE id=?")
            .bind(&ready)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        // A different ordinary demo retains existing ready media on this provider.
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        tts::demo::enqueue(
            &mut tx,
            &f.user,
            &f.model,
            "fake-high",
            &json!({}),
            Some(&f.w.files),
            false,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        sqlx::query("UPDATE tts_providers SET health_status=?,enabled=?")
            .bind(health)
            .bind(enabled)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert!(f.w.claim().await.unwrap().is_none());
        let endpoint = format!("/admin/tts/providers/{}", f.provider);
        assert_eq!(
            h.call("DELETE", &endpoint, None, Value::Null).await.0,
            StatusCode::PRECONDITION_REQUIRED
        );
        assert_eq!(
            h.call("DELETE", &endpoint, Some("\"999\""), Value::Null)
                .await
                .0,
            StatusCode::PRECONDITION_FAILED
        );
        let mut anonymous = h.fork();
        anonymous.cookie.clear();
        assert_eq!(
            anonymous
                .call("DELETE", &endpoint, Some("\"1\""), Value::Null)
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
        let (status, value) = h
            .call("DELETE", &endpoint, Some("\"1\""), Value::Null)
            .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "{health}/{enabled}: {value}"
        );
        assert_deleted(&f).await;
        assert!(f.w.files.resolve(&file).unwrap().exists());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions WHERE rel_path=?")
                .bind(&file)
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            1
        );
        f.w.files.drain_deletions(&f.w.pool).await.unwrap();
        assert!(!f.w.files.resolve(&file).unwrap().exists());
    }
}

#[tokio::test]
async fn running_demo_provider_deletion_fences_late_synthesis_and_cleans_chunks() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let (clip, job) = super::super::demos::demo(&f).await;
    sqlx::query("UPDATE tts_demo_clips SET sample_lang='ko' WHERE id=?")
        .bind(&clip)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET model_key='fake-slow' WHERE id=?")
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(job.clone()));
    // Drive this future ourselves: once the fake request starts sleeping, stop
    // polling it until DELETE commits. No wall-clock race with the response.
    let sample = tts::demo::sample("ko");
    let before = tts::adapters::fake::calls(sample);
    let execution = f.w.execute(&job);
    tokio::pin!(execution);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        std::future::poll_fn(|cx| {
            if let std::task::Poll::Ready(result) = execution.as_mut().poll(cx) {
                panic!("execution finished before deletion: {result:?}");
            }
            if tts::adapters::fake::calls(sample) > before {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    })
    .await
    .unwrap();
    // Also exercise cascade cleanup of an already-published temporary chunk.
    let chunk = format!("audio/tmp-jobs/{job}/1.mp3");
    f.w.files
        .write_atomic(&chunk, b"synthetic existing chunk")
        .unwrap();
    sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path,duration_ms) VALUES(?,1,0,1,'done',?,1)")
        .bind(&job).bind(&chunk).execute(&f.w.pool).await.unwrap();
    let endpoint = format!("/admin/tts/providers/{}", f.provider);
    assert_eq!(
        h.call("DELETE", &endpoint, Some("\"1\""), Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_deleted(&f).await;
    execution.await.unwrap();
    f.w.recover().await.unwrap();
    assert_deleted(&f).await;
    assert!(!f
        .w
        .files
        .resolve(&format!("demo/{}/{clip}.mp3", f.provider))
        .unwrap()
        .exists());
    assert!(!f
        .w
        .files
        .resolve(&format!("audio/tmp-jobs/{job}/0.mp3"))
        .unwrap()
        .exists());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions WHERE rel_path=?")
            .bind(&chunk)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        1
    );
    f.w.files.drain_deletions(&f.w.pool).await.unwrap();
    assert!(!f.w.files.resolve(&chunk).unwrap().exists());
    assert_eq!(stage_count(&f), 0);
}

#[tokio::test]
async fn demo_provider_deletion_fences_staged_final_publication() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let (old_clip, old_job) = super::super::demos::demo(&f).await;
    f.run(&old_job).await;
    let old_path = format!("demo/{}/{old_clip}.mp3", f.provider);
    let bytes = std::fs::read(f.w.files.resolve(&old_path).unwrap()).unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let (v, _) = tts::demo::enqueue(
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
    let clip = v["id"].as_str().unwrap().to_owned();
    tx.commit().await.unwrap();
    let job = f.w.claim().await.unwrap().unwrap();
    // Ordinary completed synthetic chunks enter the real final merge directly.
    let chunk = format!("audio/tmp-jobs/{job}/0.mp3");
    f.w.files.write_atomic(&chunk, &bytes).unwrap();
    sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path,duration_ms) VALUES(?,0,0,1,'done',?,1000)")
        .bind(&job).bind(&chunk).execute(&f.w.pool).await.unwrap();
    sqlx::query("UPDATE tts_jobs SET chunks_total=1,chunks_done=1 WHERE id=?")
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let execution = f.w.execute(&job);
    tokio::pin!(execution);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        std::future::poll_fn(|cx| {
            if let std::task::Poll::Ready(result) = execution.as_mut().poll(cx) {
                panic!("publication finished before deletion: {result:?}");
            }
            if stage_count(&f) > 0 {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    })
    .await
    .unwrap();
    let path = format!("demo/{}/{clip}.mp3", f.provider);
    assert_eq!(f.status(&job).await, "running");
    assert!(!f.w.files.resolve(&path).unwrap().exists());
    assert_eq!(
        h.call(
            "DELETE",
            &format!("/admin/tts/providers/{}", f.provider),
            Some("\"1\""),
            Value::Null
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_deleted(&f).await;
    execution.await.unwrap();
    assert!(!f.w.files.resolve(&path).unwrap().exists());
    assert_eq!(stage_count(&f), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions WHERE rel_path=?")
            .bind(&chunk)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        1
    );
    f.w.files.drain_deletions(&f.w.pool).await.unwrap();
    assert!(!f.w.files.resolve(&chunk).unwrap().exists());
    assert_deleted(&f).await;
}
