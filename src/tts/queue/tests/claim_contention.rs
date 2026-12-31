use super::*;
use crate::tts::worker::{claim, TestGate, Worker};
use sqlx::Row;
use std::sync::Arc;
use std::time::Duration;

fn sha_hex(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

async fn seed_factory_provider(pool: &sqlx::SqlitePool, provider_id: &str) -> String {
    sqlx::query(
        "INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms)
         VALUES(?,'factory','合成工厂','https://factory.invalid',zeroblob(32),1,100,300,1,1)",
    )
    .bind(provider_id)
    .execute(pool)
    .await
    .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    tts::catalog::upsert(&mut conn, provider_id, tts::factory::provider::catalog())
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET clone_enabled=1 WHERE provider_id=?")
        .bind(provider_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? AND model_key='qwen3-tts'")
        .bind(provider_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[allow(clippy::too_many_arguments)]
async fn insert_factory_job(
    tx: &mut sqlx::SqliteConnection,
    job_id: &str,
    owner_id: &str,
    book_id: &str,
    section_id: &str,
    revision_id: &str,
    provider_id: &str,
    model_id: &str,
    reference_id: &str,
    batch_id: Option<&str>,
    status: &str,
    priority: i64,
    queue_rank: i64,
    next_attempt_at_ms: Option<i64>,
    phase: &str,
    resource_id: Option<&str>,
) {
    let sha = sha_hex('a');
    let req_sha = matches!(phase, "poll" | "ready" | "reusable").then_some(sha.as_str());
    sqlx::query(
        "INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,
            model_key,voice_key,options_json,status,control,priority,queue_rank,attempts,
            next_attempt_at_ms,batch_id,batch_ordinal,created_at_ms,updated_at_ms)
         VALUES(?,?,'section',?,?,?,?,'qwen3-tts','','{}',?,NULL,?,?,0,?,?,?,1,1)",
    )
    .bind(job_id)
    .bind(owner_id)
    .bind(book_id)
    .bind(section_id)
    .bind(revision_id)
    .bind(provider_id)
    .bind(status)
    .bind(priority)
    .bind(queue_rank)
    .bind(next_attempt_at_ms)
    .bind(batch_id)
    .bind(batch_id.map(|_| queue_rank))
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tts_factory_jobs(job_id,owner_id,revision_id,provider_id,provider_version,
            model_id,model_key,reference_id,reference_version,reference_hash,origin,ca_sha256,
            text_sha256,config_sha256,options,readings,breaks)
         VALUES(?,?,?,?,1,?,'qwen3-tts',?,1,?,'https://factory.invalid',?,?,?,'{}','[]','[]')",
    )
    .bind(job_id)
    .bind(owner_id)
    .bind(revision_id)
    .bind(provider_id)
    .bind(model_id)
    .bind(reference_id)
    .bind(&sha)
    .bind(&sha)
    .bind(&sha)
    .bind(&sha)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,
            expected_sha256,request_sha256,resource_id)
         VALUES(?,?,1,1,?,?,?,?)",
    )
    .bind(format!("task-{job_id}-1"))
    .bind(job_id)
    .bind(phase)
    .bind(&sha)
    .bind(req_sha)
    .bind(resource_id)
    .execute(&mut *tx)
    .await
    .unwrap();
}

async fn explain_plan(
    pool: &sqlx::SqlitePool,
    sql: &str,
    now: i64,
    id: Option<&str>,
) -> Vec<String> {
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let statement = if let Some(id) = id {
        sqlx::query(&query).bind(now).bind(id)
    } else if sql == claim::NEXT_DUE_SQL {
        sqlx::query(&query).bind(now + 2_000).bind(now)
    } else {
        sqlx::query(&query).bind(now)
    };
    let rows = statement.fetch_all(pool).await.unwrap();
    rows.into_iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect()
}

async fn idle_wait_at(worker: &Worker, start_ms: i64, elapsed_ms: i64) -> Duration {
    let mut times = [start_ms, start_ms + elapsed_ms].into_iter();
    let (claimed, wait) = worker
        .claim_with_read_clock(|| times.next().unwrap())
        .await
        .unwrap();
    assert_eq!(claimed, None);
    wait
}

#[tokio::test]
async fn claim_idle_wait_accounts_for_read_time_and_resumed_retries() {
    let f = Fixture::new().await;
    let now = 10_000;
    assert_eq!(idle_wait_at(&f.w, now, 0).await, Duration::from_secs(2));
    assert_eq!(
        idle_wait_at(&f.w, now, 800).await,
        Duration::from_millis(1200)
    );
    assert_eq!(
        idle_wait_at(&f.w, now, 2200).await,
        Duration::from_millis(50)
    );

    let id = f.add("暂停后恢复").await;
    sqlx::query("UPDATE tts_jobs SET status='retry_wait',next_attempt_at_ms=? WHERE id=?")
        .bind(now + 600)
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    for (elapsed, expected) in [(0, 600), (200, 400), (590, 50), (800, 50)] {
        assert_eq!(
            idle_wait_at(&f.w, now, elapsed).await,
            Duration::from_millis(expected)
        );
    }
    f.control(&id, "pause").await;
    assert_eq!(idle_wait_at(&f.w, now, 0).await, Duration::from_secs(2));
    f.control(&id, "resume").await;
    assert_eq!(f.status(&id).await, "queued");
    assert_eq!(
        idle_wait_at(&f.w, now + 300, 0).await,
        Duration::from_millis(300)
    );
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(id.as_str()));
}

#[tokio::test]
async fn blocked_scale_queue_skips_write_lock_keeps_stable_plan_and_advances_when_poll_due() {
    let f = Fixture::new().await;
    let factory_provider = uuid::Uuid::new_v4().to_string();
    let factory_model = seed_factory_provider(&f.w.pool, &factory_provider).await;
    let reference = f.add_reference(4000, "合成逐字稿", "合成声音").await;
    let section = f.section("测试正文").await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES('b-scale',?,?,'大批量',1)",
    )
    .bind(&f.user)
    .bind(&f.book)
    .execute(&f.w.pool)
    .await
    .unwrap();

    // Verify completely idle queue never acquires the SQLite write lock.
    {
        let writer_tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert_eq!(idle_wait_at(&f.w, 0, 0).await, Duration::from_secs(2));
        writer_tx.rollback().await.unwrap();
    }

    // Seed production-scale history (3,618 jobs, 3,632 attempts):
    // 2,901 completed + 716 queued pending + 1 retry_wait poll not yet due,
    // plus 200 extra paused pending jobs that must not be scanned.
    let now = 10_000;
    let poll_id = "scale-poll".to_string();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    for i in 0..2901 {
        let jid = format!("scale-done-{i:04}");
        insert_factory_job(
            &mut tx,
            &jid,
            &f.user,
            &f.book,
            &section,
            &revision,
            &factory_provider,
            &factory_model,
            &reference,
            Some("b-scale"),
            "completed",
            0,
            i,
            None,
            "retired",
            None,
        )
        .await;
        if i < 14 {
            sqlx::query(
                "INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,expected_sha256)
                 VALUES(?,?,2,0,'retired',?)",
            )
            .bind(format!("task-{jid}-0"))
            .bind(&jid)
            .bind(sha_hex('b'))
            .execute(&mut *tx)
            .await
            .unwrap();
        }
    }
    for i in 0..716 {
        let jid = format!("scale-queued-{i:04}");
        insert_factory_job(
            &mut tx,
            &jid,
            &f.user,
            &f.book,
            &section,
            &revision,
            &factory_provider,
            &factory_model,
            &reference,
            Some("b-scale"),
            "queued",
            0,
            3000 + i,
            None,
            "pending",
            None,
        )
        .await;
    }
    insert_factory_job(
        &mut tx,
        &poll_id,
        &f.user,
        &f.book,
        &section,
        &revision,
        &factory_provider,
        &factory_model,
        &reference,
        Some("b-scale"),
        "retry_wait",
        0,
        4000,
        Some(now + 60_000),
        "poll",
        None,
    )
    .await;
    for i in 0..200 {
        let jid = format!("scale-paused-{i:04}");
        insert_factory_job(
            &mut tx,
            &jid,
            &f.user,
            &f.book,
            &section,
            &revision,
            &factory_provider,
            &factory_model,
            &reference,
            Some("b-scale"),
            "paused",
            0,
            5000 + i,
            None,
            "pending",
            None,
        )
        .await;
    }
    tx.commit().await.unwrap();

    // Check query plan stability both before and after ANALYZE.
    for analyzed in [false, true] {
        if analyzed {
            sqlx::query("ANALYZE").execute(&f.w.pool).await.unwrap();
        }
        for sql in [claim::SELECT_CANDIDATE_SQL, claim::NEXT_DUE_SQL] {
            let select_plan = explain_plan(&f.w.pool, sql, now, None).await;
            assert!(
                select_plan
                    .iter()
                    .any(|d| d.contains("tts_factory_attempts_live_slot")),
                "expected partial live-slot index (analyzed={analyzed}): {select_plan:?}"
            );
            assert!(
                select_plan
                    .iter()
                    .any(|d| d.contains("tts_factory_deletions_slot")),
                "expected partial deletion-slot index (analyzed={analyzed}): {select_plan:?}"
            );
            assert!(
                select_plan.iter().any(|d| d.contains("tts_jobs_claim")),
                "expected tts_jobs_claim index (analyzed={analyzed}): {select_plan:?}"
            );
            assert!(
                !select_plan.iter().any(|d| d.starts_with("SCAN tts_jobs")
                    || d == "SCAN j"
                    || d == "SCAN a"
                    || d == "SCAN r"
                    || (d.starts_with("SCAN tts_factory_")
                        && !d.contains("USING INDEX tts_factory_deletions_slot"))),
                "unexpected full scan in candidate plan (analyzed={analyzed}): {select_plan:?}"
            );
        }

        let recheck_plan =
            explain_plan(&f.w.pool, claim::RECHECK_CANDIDATE_SQL, now, Some(&poll_id)).await;
        assert!(
            recheck_plan
                .iter()
                .any(|d| d.contains("sqlite_autoindex_tts_jobs_1")),
            "expected PK lookup in recheck plan (analyzed={analyzed}): {recheck_plan:?}"
        );
    }

    // While another connection holds BEGIN IMMEDIATE, a blocked 716-queued + 1-poll queue
    // must return None immediately without ever requesting the SQLite write lock.
    {
        let writer_tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert_eq!(idle_wait_at(&f.w, now, 0).await, Duration::from_secs(2));
        writer_tx.rollback().await.unwrap();
    }

    // 716 个同源重试相隔 5 ms 到期，均被远端轮询占槽阻挡。
    let updated = sqlx::query(
        "UPDATE tts_jobs SET status='retry_wait', next_attempt_at_ms=? + (queue_rank-2999)*5
         WHERE status='queued'",
    )
    .bind(now)
    .execute(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 716);
    for offset in [0, 2_000, 3_500] {
        assert_eq!(
            idle_wait_at(&f.w, now + offset, 0).await,
            Duration::from_secs(2)
        );
    }

    // When Retry-After is due sooner than 2s, wait tracks the remaining delay instead of overshooting.
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=? WHERE id=?")
        .bind(now + 600)
        .bind(&poll_id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    {
        let writer_tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert_eq!(
            idle_wait_at(&f.w, now, 200).await,
            Duration::from_millis(400)
        );
        assert_eq!(
            idle_wait_at(&f.w, now, 800).await,
            Duration::from_millis(50)
        );
        writer_tx.rollback().await.unwrap();
    }

    sqlx::query("UPDATE tts_jobs SET status='queued',next_attempt_at_ms=NULL WHERE status='retry_wait' AND id!=?")
        .bind(&poll_id)
        .execute(&f.w.pool)
        .await
        .unwrap();

    // Once the poll job's Retry-After expires, claim selects and leases that exact poll job.
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms() - 1)
        .bind(&poll_id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some(poll_id.as_str())
    );

    // Retire the poll job and verify a holds_slot=1 deletion also blocks all 716 pending jobs
    // without acquiring the write lock.
    sqlx::query("UPDATE tts_jobs SET status='completed',lease_owner=NULL,lease_expires_at_ms=NULL WHERE id=?")
        .bind(&poll_id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE tts_factory_attempts SET phase='retired',remote_phase='succeeded' WHERE job_id=?",
    )
    .bind(&poll_id)
    .execute(&f.w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tts_factory_deletions(task_id,provider_id,origin,ca_sha256,expected_sha256,holds_slot)
         VALUES('del-hold',?,'https://factory.invalid',?,?,1)",
    )
    .bind(&factory_provider)
    .bind(sha_hex('c'))
    .bind(sha_hex('d'))
    .execute(&f.w.pool)
    .await
    .unwrap();
    {
        let writer_tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(f.w.claim().await.unwrap().is_none());
        writer_tx.rollback().await.unwrap();
    }

    // Clearing all holds_slot rows (including the one inserted by factory_retire)
    // releases the queued pending jobs in exact rank order.
    sqlx::query("UPDATE tts_factory_deletions SET holds_slot=0")
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some("scale-queued-0000")
    );
}

#[tokio::test]
async fn phase_race_handles_revoked_eligibility_priority_preemption_and_multi_pool_contention() {
    let f = Fixture::new().await;
    let first = f.add("任务甲").await;
    let second = f.add("任务乙").await;

    // 1) Candidate paused between Phase 1 and Phase 2 -> Phase 2 rejects and re-selects second.
    let gate = Arc::new(TestGate::new());
    gate.arm();
    let mut w1 = f.w.clone();
    w1.id = "worker-race-1".into();
    w1.claim_gate = Some(gate.clone());
    let handle = tokio::spawn(async move { w1.claim().await.unwrap() });
    gate.entered().await;
    sqlx::query("UPDATE tts_jobs SET status='paused' WHERE id=?")
        .bind(&first)
        .execute(&f.w.pool)
        .await
        .unwrap();
    gate.release();
    assert_eq!(handle.await.unwrap().as_deref(), Some(second.as_str()));

    // Clean up both jobs before priority preemption test.
    sqlx::query("UPDATE tts_jobs SET status='completed',lease_owner=NULL,lease_expires_at_ms=NULL")
        .execute(&f.w.pool)
        .await
        .unwrap();

    // 2) Higher-priority job arrives between Phase 1 and Phase 2 -> data_version triggers
    // bounded reorder and claims the higher-priority job instead of the stale lower-priority one.
    let low = f.add("低优先级").await;
    let gate = Arc::new(TestGate::new());
    gate.arm();
    let mut w2 = f.w.clone();
    w2.id = "worker-race-2".into();
    w2.claim_gate = Some(gate.clone());
    let handle = tokio::spawn(async move { w2.claim().await.unwrap() });
    gate.entered().await;
    let high = f.add("高优先级").await;
    sqlx::query("UPDATE tts_jobs SET priority=10 WHERE id=?")
        .bind(&high)
        .execute(&f.w.pool)
        .await
        .unwrap();
    gate.release();
    assert_eq!(handle.await.unwrap().as_deref(), Some(high.as_str()));
    let low_status: String = sqlx::query_scalar("SELECT status FROM tts_jobs WHERE id=?")
        .bind(&low)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(low_status, "queued");

    // 3) Unrelated concurrent writes beyond reorder limit must not starve a still-eligible candidate.
    sqlx::query("UPDATE tts_jobs SET status='completed',lease_owner=NULL,lease_expires_at_ms=NULL")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let steady = f.add("持续写入不饿死").await;
    let gate = Arc::new(TestGate::new());
    gate.arm();
    let mut w3 = f.w.clone();
    w3.id = "worker-race-3".into();
    w3.claim_gate = Some(gate.clone());
    let claim = w3.claim();
    tokio::pin!(claim);
    // 每次预选后都由另一连接提交写入。前两次必须重排，第三次必须直接领取。
    for round in 1..=3 {
        tokio::select! {
            result = &mut claim => panic!("第 {round} 次预选前就结束了领取 {result:?}"),
            _ = gate.entered() => {}
        }
        let updated = sqlx::query("UPDATE books SET updated_at_ms=updated_at_ms+1 WHERE id=?")
            .bind(&f.book)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(updated.rows_affected(), 1);
        gate.arm();
        gate.release();
    }
    tokio::select! {
        result = &mut claim => assert_eq!(result.unwrap().as_deref(), Some(steady.as_str())),
        _ = gate.entered() => panic!("超过两次重排上限"),
    }

    // 4) Two independent SqlitePools (cross-process simulation) racing on single-slot factory
    // provider: exactly one worker claims one job, and zero double-claims occur.
    sqlx::query("UPDATE tts_jobs SET status='completed',lease_owner=NULL,lease_expires_at_ms=NULL")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let db_path = f._dir.path().join("synthetic.sqlite");
    let pool_b = db::open_checked(&db_path).await.unwrap();
    let factory_provider = uuid::Uuid::new_v4().to_string();
    let factory_model = seed_factory_provider(&f.w.pool, &factory_provider).await;
    let reference = f.add_reference(4000, "竞争逐字稿", "竞争声音").await;
    let section = f.section("竞争正文").await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    for i in 0..8 {
        insert_factory_job(
            &mut tx,
            &format!("race-fac-{i}"),
            &f.user,
            &f.book,
            &section,
            &revision,
            &factory_provider,
            &factory_model,
            &reference,
            None,
            "queued",
            0,
            100 + i,
            None,
            "pending",
            None,
        )
        .await;
    }
    tx.commit().await.unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut joins = Vec::new();
    for i in 0..8 {
        let pool = if i % 2 == 0 {
            f.w.pool.clone()
        } else {
            pool_b.clone()
        };
        let files = f.w.files.clone();
        let b = barrier.clone();
        joins.push(tokio::spawn(async move {
            let mut w = Worker::new(pool, files);
            w.id = format!("fac-proc-{i}");
            b.wait().await;
            w.claim().await.unwrap()
        }));
    }
    let mut claimed = Vec::new();
    for h in joins {
        if let Some(id) = h.await.unwrap() {
            claimed.push(id);
        }
    }
    assert_eq!(claimed.len(), 1, "single-slot factory claimed: {claimed:?}");
    let running_fac: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tts_jobs WHERE provider_id=? AND status='running'",
    )
    .bind(&factory_provider)
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(running_fac, 1);

    // 5) Multi-slot contention across two independent pools: 6 workers racing for 6 eligible jobs
    // on a max_concurrency=6 non-factory provider must claim all 6 distinct jobs without losing work.
    sqlx::query("UPDATE tts_providers SET max_concurrency=6 WHERE id=?")
        .bind(&f.provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let mut expected_ids = std::collections::BTreeSet::new();
    for i in 0..6 {
        expected_ids.insert(f.add(&format!("并发槽位 {i}")).await);
    }
    let barrier = Arc::new(tokio::sync::Barrier::new(6));
    let mut joins = Vec::new();
    for i in 0..6 {
        let pool = if i % 2 == 0 {
            f.w.pool.clone()
        } else {
            pool_b.clone()
        };
        let files = f.w.files.clone();
        let b = barrier.clone();
        joins.push(tokio::spawn(async move {
            let mut w = Worker::new(pool, files);
            w.id = format!("slot-proc-{i}");
            b.wait().await;
            w.claim().await.unwrap()
        }));
    }
    let mut multi_claimed = std::collections::BTreeSet::new();
    for h in joins {
        let id = h
            .await
            .unwrap()
            .expect("each slot should claim one available job");
        assert!(multi_claimed.insert(id), "duplicate claim detected");
    }
    assert_eq!(multi_claimed, expected_ids);
    pool_b.close().await;
}

#[tokio::test]
async fn claim_preserves_ordering_ready_pause_non_current_block_demo_and_recognition_slot() {
    let f = Fixture::new().await;
    let factory_provider = uuid::Uuid::new_v4().to_string();
    let factory_model = seed_factory_provider(&f.w.pool, &factory_provider).await;
    let reference = f.add_reference(4000, "语义逐字稿", "语义声音").await;
    let section = f.section("语义正文").await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();

    // Add second user for owner running-count fairness checks.
    sqlx::query(
        "INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,active,must_change_password,created_at_ms,updated_at_ms)
         SELECT 'u2','u2','u2','User 2',password_hash,role,active,must_change_password,created_at_ms,updated_at_ms FROM users WHERE id=?",
    )
    .bind(&f.user)
    .execute(&f.w.pool)
    .await
    .unwrap();

    // 1) Same priority: remote factory synthesis (pending) comes BEFORE ready local publication,
    //    even if ready has an earlier queue_rank. Higher priority ready still beats lower pending.
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    insert_factory_job(
        &mut tx,
        "fac-ready-low",
        &f.user,
        &f.book,
        &section,
        &revision,
        &factory_provider,
        &factory_model,
        &reference,
        None,
        "queued",
        0,
        1,
        None,
        "ready",
        Some("11111111-1111-4111-8111-111111111111"),
    )
    .await;
    insert_factory_job(
        &mut tx,
        "fac-pending-same",
        &f.user,
        &f.book,
        &section,
        &revision,
        &factory_provider,
        &factory_model,
        &reference,
        None,
        "queued",
        0,
        2,
        None,
        "pending",
        None,
    )
    .await;
    insert_factory_job(
        &mut tx,
        "fac-ready-high",
        &f.user,
        &f.book,
        &section,
        &revision,
        &factory_provider,
        &factory_model,
        &reference,
        None,
        "queued",
        5,
        3,
        None,
        "ready",
        Some("22222222-2222-4222-8222-222222222222"),
    )
    .await;
    tx.commit().await.unwrap();

    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some("fac-ready-high")
    );
    // Ready local publication does NOT consume the factory GPU slot, so pending is next
    // and beats same-priority fac-ready-low despite higher queue_rank.
    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some("fac-pending-same")
    );
    // Even while fac-pending-same is running AND a holds_slot=1 deletion exists,
    // ready local publication can still be claimed.
    sqlx::query(
        "INSERT INTO tts_factory_deletions(task_id,provider_id,origin,ca_sha256,expected_sha256,holds_slot)
         VALUES('del-while-ready',?,'https://factory.invalid',?,?,1)",
    )
    .bind(&factory_provider)
    .bind(sha_hex('e'))
    .bind(sha_hex('f'))
    .execute(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some("fac-ready-low"));

    // Clear previous factory jobs and deletion.
    sqlx::query("DELETE FROM tts_factory_deletions")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET status='completed',lease_owner=NULL,lease_expires_at_ms=NULL")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_factory_attempts SET phase='retired'")
        .execute(&f.w.pool)
        .await
        .unwrap();

    // 2) Non-current live attempt (current=0, phase='uncertain') MUST block other jobs on the
    //    same factory provider AND keep its own paused job claimable for read-only polling
    //    preserving control='pause'.
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    insert_factory_job(
        &mut tx,
        "fac-noncurr-holder",
        &f.user,
        &f.book,
        &section,
        &revision,
        &factory_provider,
        &factory_model,
        &reference,
        None,
        "paused",
        0,
        10,
        Some(10_600),
        "pending",
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,expected_sha256)
         VALUES('task-noncurr-0','fac-noncurr-holder',2,0,'uncertain',?)",
    )
    .bind(sha_hex('9'))
    .execute(&mut *tx)
    .await
    .unwrap();
    insert_factory_job(
        &mut tx,
        "fac-blocked-peer",
        &f.user,
        &f.book,
        &section,
        &revision,
        &factory_provider,
        &factory_model,
        &reference,
        None,
        "queued",
        10,
        1,
        None,
        "pending",
        None,
    )
    .await;
    tx.commit().await.unwrap();

    // Peer is blocked by non-current uncertain attempt; holder is not due yet.
    assert_eq!(
        idle_wait_at(&f.w, 10_000, 0).await,
        Duration::from_millis(600)
    );

    // Once holder is due, it is claimed even while paused, and keeps control='pause'.
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id='fac-noncurr-holder'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some("fac-noncurr-holder")
    );
    let control: Option<String> =
        sqlx::query_scalar("SELECT control FROM tts_jobs WHERE id='fac-noncurr-holder'")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(control.as_deref(), Some("pause"));

    // 3) While factory provider is busy/blocked, non-factory jobs, demos (even when user paused),
    //    quality rows with NULL error_code, and the global recognition slot (slot IS NULL)
    //    remain independently claimable, and non-factory retry_wait with NULL next_attempt_at_ms
    //    is NOT claimable.
    let retry_null = f.add("空等待时间").await;
    sqlx::query("UPDATE tts_jobs SET status='retry_wait',next_attempt_at_ms=NULL WHERE id=?")
        .bind(&retry_null)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert!(f.w.claim().await.unwrap().is_none());

    // Non-factory job with tts_quality row (batch_hold=0, inflight=NULL, error_code=NULL) must be claimable.
    let qual_ok = f.add("质检无阻挡").await;
    sqlx::query("INSERT INTO tts_quality(job_id,stt_version,state) VALUES(?,1,'pending')")
        .bind(&qual_ok)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some(qual_ok.as_str())
    );

    // Owner running-count fairness: user 1 has 1 running job on f.provider; raise max_concurrency
    // and queue jobs for user 1 (earlier rank) and user 2 (later rank) -> user 2 goes first.
    sqlx::query("UPDATE tts_providers SET max_concurrency=4 WHERE id=?")
        .bind(&f.provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let u1_next = f.add("用户一后续").await;
    let u2_job = f.add("用户二公平").await;
    sqlx::query("UPDATE tts_jobs SET owner_id='u2' WHERE id=?")
        .bind(&u2_job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(u2_job.as_str()));
    assert_eq!(
        f.w.claim().await.unwrap().as_deref(),
        Some(u1_next.as_str())
    );

    // Pause user 1: regular non-factory jobs stop, but demo job is still claimed.
    sqlx::query("INSERT INTO user_queue_state(user_id,paused,updated_at_ms) VALUES(?,1,1)")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let paused_regular = f.add("暂停用户普通任务").await;
    assert!(f.w.claim().await.unwrap().is_none());
    sqlx::query(
        "INSERT INTO tts_jobs(id,owner_id,kind,provider_id,model_key,voice_key,options_json,status,priority,queue_rank,created_at_ms,updated_at_ms)
         VALUES('demo-1',?,'demo',?,'fake-fast','fake-low','{}','queued',0,999,1,1)",
    )
    .bind(&f.user)
    .bind(&f.provider)
    .execute(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some("demo-1"));
    sqlx::query("UPDATE tts_jobs SET status='completed' WHERE id=?")
        .bind(&paused_regular)
        .execute(&f.w.pool)
        .await
        .unwrap();

    // Global recognition slot (slot IS NULL): unpause user 1, fill synthesis provider concurrency,
    // and verify recognition jobs use their own single global slot (max 1 running).
    sqlx::query("UPDATE user_queue_state SET paused=0 WHERE user_id=?")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_providers SET max_concurrency=1 WHERE id=?")
        .bind(&f.provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    for idx in 1..=2 {
        let rend_id = format!("rend-{idx}");
        let check_job = format!("check-{idx}");
        sqlx::query(
            "INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_id,
                provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,
                options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms)
             VALUES(?,?,?,?,?,'fake','合成','fake-fast','Fast','fake-low','Low','{}',?,100,1000,'[]',?,1)",
        )
        .bind(&rend_id)
        .bind(&f.book)
        .bind(&section)
        .bind(&revision)
        .bind(&f.provider)
        .bind(format!("audio/check-{idx}.mp3"))
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,
                model_key,voice_key,options_json,status,priority,queue_rank,check_source,created_at_ms,updated_at_ms)
             VALUES(?,?,'section',?,?,?,?,'fake-fast','fake-low','{}','queued',0,?,?,1,1)",
        )
        .bind(&check_job)
        .bind(&f.user)
        .bind(&f.book)
        .bind(&section)
        .bind(&revision)
        .bind(&f.provider)
        .bind(200 + idx)
        .bind(&rend_id)
        .execute(&f.w.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tts_quality(job_id,stt_version,state,generation) VALUES(?,1,'pending',0)",
        )
        .bind(&check_job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    }
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some("check-1"));
    // Second recognition job waits because global recognition slot (slot IS NULL) is full (1/1).
    assert!(f.w.claim().await.unwrap().is_none());
}
