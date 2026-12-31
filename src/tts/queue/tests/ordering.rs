use super::*;

async fn snapshot(f: &Fixture) -> Vec<String> {
    sqlx::query_scalar("SELECT json_object('id',id,'owner',owner_id,'rank',queue_rank,'status',status,'priority',priority,'batch',batch_id,'ordinal',batch_ordinal,'updated',updated_at_ms) FROM tts_jobs ORDER BY id")
        .fetch_all(&f.w.pool).await.unwrap()
}

async fn metadata(f: &Fixture) -> Vec<String> {
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_table_info('tts_jobs') WHERE name<>'queue_rank' ORDER BY cid",
    )
    .fetch_all(&f.w.pool)
    .await
    .unwrap();
    sqlx::query_scalar(&format!(
        "SELECT json_array({}) FROM tts_jobs ORDER BY id",
        columns.join(",")
    ))
    .fetch_all(&f.w.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn standalone_order_preserves_sparse_and_tied_slots_priority_and_claims() {
    for tied in [false, true] {
        let f = Fixture::new().await;
        let mut jobs = Vec::new();
        for i in 0..7 {
            jobs.push(f.add(&format!("排序 {i}")).await);
        }
        let [a, batch1, paused, foreign, batch2, b, high] = jobs.as_slice() else {
            unreachable!()
        };
        sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'batch',owner_id,book_id,'排序',1 FROM tts_jobs WHERE id=?")
            .bind(a).execute(&f.w.pool).await.unwrap();
        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,active,must_change_password,created_at_ms,updated_at_ms) SELECT 'foreign','foreign','foreign','Foreign',password_hash,role,active,must_change_password,created_at_ms,updated_at_ms FROM users WHERE id=?")
            .bind(&f.user).execute(&f.w.pool).await.unwrap();
        sqlx::query("UPDATE tts_jobs SET owner_id='foreign' WHERE id=?")
            .bind(foreign)
            .execute(&f.w.pool)
            .await
            .unwrap();
        for (ordinal, id) in [batch1, batch2].iter().enumerate() {
            sqlx::query("UPDATE tts_jobs SET batch_id='batch',batch_ordinal=? WHERE id=?")
                .bind(ordinal as i64)
                .bind(id)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        for (i, id) in jobs.iter().enumerate() {
            sqlx::query("UPDATE tts_jobs SET queue_rank=?,created_at_ms=? WHERE id=?")
                .bind(if tied { 17 } else { 17 + i as i64 * 13 })
                .bind(i as i64)
                .bind(id)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        sqlx::query("UPDATE tts_jobs SET status='paused' WHERE id IN (?,?)")
            .bind(paused)
            .bind(batch2)
            .execute(&f.w.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_jobs SET status='retry_wait',next_attempt_at_ms=0 WHERE id=?")
            .bind(b)
            .execute(&f.w.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_jobs SET priority=1 WHERE id=?")
            .bind(high)
            .execute(&f.w.pool)
            .await
            .unwrap();
        let before = snapshot(&f).await;
        let metadata_before = metadata(&f).await;
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        // Unknown, missing, duplicate, foreign, batch and stale/terminal IDs all
        // fail against the same current owner-scoped set before any rank writes.
        for ids in [
            vec![a.clone(), paused.clone(), b.clone()],
            vec![a.clone(), paused.clone(), b.clone(), b.clone()],
            vec![a.clone(), paused.clone(), b.clone(), foreign.clone()],
            vec![a.clone(), paused.clone(), b.clone(), batch1.clone()],
            vec![a.clone(), paused.clone(), b.clone(), "stale".into()],
        ] {
            assert!(set_standalone_order(&mut tx, &f.user, &ids).await.is_err());
        }
        tx.rollback().await.unwrap();
        assert_eq!(snapshot(&f).await, before);
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let changes: i64 = sqlx::query_scalar("SELECT total_changes()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        // Crossing priority classes alone is a supported, ineffective request.
        set_standalone_order(
            &mut tx,
            &f.user,
            &[high.clone(), a.clone(), paused.clone(), b.clone()],
        )
        .await
        .unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT total_changes()")
                .fetch_one(&mut *tx)
                .await
                .unwrap(),
            changes
        );
        set_standalone_order(
            &mut tx,
            &f.user,
            &[b.clone(), paused.clone(), a.clone(), high.clone()],
        )
        .await
        .unwrap();
        let view = views::queue(&mut tx, &f.user).await.unwrap();
        assert_eq!(
            view["active"]
                .as_array()
                .unwrap()
                .iter()
                .map(|j| j["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [high, b, batch1, paused, batch2, a]
        );
        tx.commit().await.unwrap();
        assert_eq!(metadata(&f).await, metadata_before);
        let rank_ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM tts_jobs ORDER BY queue_rank,created_at_ms,id")
                .fetch_all(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(
            rank_ids.iter().collect::<Vec<_>>(),
            [b, batch1, paused, foreign, batch2, a, high]
        );
        for (i, id) in [b, batch1, paused, foreign, batch2, a, high]
            .iter()
            .enumerate()
        {
            let row = sqlx::query(
                "SELECT queue_rank,batch_id,batch_ordinal,status FROM tts_jobs WHERE id=?",
            )
            .bind(id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
            assert_eq!(
                row.get::<i64, _>("queue_rank"),
                if tied { i as i64 } else { 17 + i as i64 * 13 }
            );
            if *id == batch1 || *id == batch2 {
                assert_eq!(row.get::<String, _>("batch_id"), "batch");
                assert_eq!(
                    row.get::<i64, _>("batch_ordinal"),
                    if *id == batch1 { 0 } else { 1 }
                );
            }
        }
        assert_eq!(f.status(paused).await, "paused");
        assert_eq!(f.status(batch2).await, "paused");
        assert_eq!(f.w.claim().await.unwrap(), Some(high.clone()));
        sqlx::query("UPDATE tts_jobs SET status='completed' WHERE id=?")
            .bind(high)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(f.w.claim().await.unwrap(), Some(b.clone()));
    }
}

#[tokio::test]
async fn standalone_order_preserves_returning_slots_and_only_changes_ranks() {
    for mode in ["canceled", "failed", "pause", "owner", "recover"] {
        let f = Fixture::new().await;
        let a = f.add("前独立任务").await;
        let returning = f.add("可返回的批任务").await;
        let later = f.add("较晚的批任务").await;
        let foreign = f.add("另一用户任务").await;
        let b = f.add("后独立任务").await;
        let completed = f.add("已完成任务").await;
        let (_, demo) = super::demos::demo(&f).await;
        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,active,must_change_password,created_at_ms,updated_at_ms) SELECT 'other','other','other','Other',password_hash,role,active,must_change_password,created_at_ms,updated_at_ms FROM users WHERE id=?")
            .bind(&f.user).execute(&f.w.pool).await.unwrap();
        sqlx::query("UPDATE tts_jobs SET owner_id='other' WHERE id=?")
            .bind(&foreign)
            .execute(&f.w.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'returning-batch',owner_id,book_id,'返回顺序',1 FROM tts_jobs WHERE id=?")
            .bind(&a).execute(&f.w.pool).await.unwrap();
        for (ordinal, id) in [&returning, &later].iter().enumerate() {
            sqlx::query(
                "UPDATE tts_jobs SET batch_id='returning-batch',batch_ordinal=? WHERE id=?",
            )
            .bind(ordinal as i64)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
        }
        // The tie can involve a returning row itself. Completion cannot return
        // and must receive no normalization or metadata writes.
        for (i, id) in [&a, &returning, &foreign, &demo, &later, &b, &completed]
            .iter()
            .enumerate()
        {
            sqlx::query("UPDATE tts_jobs SET queue_rank=?,created_at_ms=?,priority=0 WHERE id=?")
                .bind(if i < 2 { 100 } else { 100 + i as i64 * 10 })
                .bind(i as i64)
                .bind(id)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        sqlx::query("UPDATE tts_jobs SET status='completed' WHERE id=?")
            .bind(&completed)
            .execute(&f.w.pool)
            .await
            .unwrap();
        // Demo regeneration admits a new job; terminal demo ranks never return.
        for status in ["failed", "canceled"] {
            sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) SELECT ?,owner_id,'demo',provider_id,model_key,voice_key,options_json,?,1000,1,1 FROM tts_jobs WHERE id=?")
                .bind(format!("terminal-demo-{status}")).bind(status).bind(&demo)
                .execute(&f.w.pool).await.unwrap();
        }
        let mut task = None;
        let checkpoint = Arc::new(tts::worker::PublicationCheckpoints::default());
        if mode == "canceled" {
            f.control(&returning, "cancel").await;
        } else {
            // Claim through the real worker, before restoring equal priority.
            sqlx::query("UPDATE tts_jobs SET priority=1 WHERE id=?")
                .bind(&returning)
                .execute(&f.w.pool)
                .await
                .unwrap();
            assert_eq!(f.w.claim().await.unwrap(), Some(returning.clone()));
            sqlx::query("UPDATE tts_jobs SET priority=0 WHERE id=?")
                .bind(&returning)
                .execute(&f.w.pool)
                .await
                .unwrap();
            if mode == "failed" {
                f.w.fail(
                    &returning,
                    None,
                    None,
                    tts::AdapterError::InvalidRequest(String::new()),
                )
                .await
                .unwrap();
                assert_eq!(f.status(&returning).await, "failed");
            } else if mode != "recover" {
                let mut w = f.w.clone();
                w.publication_checkpoints = Some(checkpoint.clone());
                let id = returning.clone();
                task = Some(tokio::spawn(async move { w.execute(&id).await.unwrap() }));
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    checkpoint.before.notified(),
                )
                .await
                .unwrap();
            }
        }
        let before = metadata(&f).await;
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let foreign_before = views::queue(&mut tx, "other").await.unwrap();
        // These retained/running rows are slots, never valid mover IDs.
        for invalid in [&returning, &later, &foreign, &demo, &completed] {
            assert!(
                set_standalone_order(&mut tx, &f.user, &[b.clone(), invalid.clone()])
                    .await
                    .is_err()
            );
        }
        set_standalone_order(&mut tx, &f.user, &[a.clone(), b.clone()])
            .await
            .unwrap();
        assert_eq!(metadata(&f).await, before);
        set_standalone_order(&mut tx, &f.user, &[b.clone(), a.clone()])
            .await
            .unwrap();
        assert_eq!(
            views::queue(&mut tx, "other").await.unwrap(),
            foreign_before
        );
        tx.commit().await.unwrap();
        assert_eq!(metadata(&f).await, before);
        let order: Vec<String> =
            sqlx::query_scalar("SELECT id FROM tts_jobs WHERE id NOT LIKE 'terminal-demo-%' ORDER BY queue_rank,created_at_ms,id")
                .fetch_all(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(
            order,
            [&b, &returning, &foreign, &demo, &later, &a, &completed].map(String::clone)
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM tts_jobs WHERE id LIKE 'terminal-demo-%' AND queue_rank=1000"
            )
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
            2
        );
        match mode {
            "canceled" | "failed" => f.control(&returning, "retry").await,
            "recover" => {
                sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
                    .bind(&returning)
                    .execute(&f.w.pool)
                    .await
                    .unwrap();
                f.w.recover().await.unwrap();
            }
            _ => {
                if mode == "pause" {
                    f.control(&returning, "pause").await;
                } else {
                    sqlx::query("INSERT INTO user_queue_state VALUES(?,1,1)")
                        .bind(&f.user)
                        .execute(&f.w.pool)
                        .await
                        .unwrap();
                }
                checkpoint.enter.notify_one();
                checkpoint.locked.notified().await;
                checkpoint.apply.notify_one();
                task.unwrap().await.unwrap();
                if mode == "pause" {
                    assert_eq!(f.status(&returning).await, "paused");
                    f.control(&returning, "resume").await;
                } else {
                    sqlx::query("UPDATE user_queue_state SET paused=0 WHERE user_id=?")
                        .bind(&f.user)
                        .execute(&f.w.pool)
                        .await
                        .unwrap();
                }
            }
        }
        assert_eq!(f.status(&returning).await, "queued");
        // Real claims preserve rank precedence and provider capacity.
        assert_eq!(f.w.claim().await.unwrap(), Some(b.clone()));
        assert_eq!(f.w.claim().await.unwrap(), None); // provider's one slot is occupied
        sqlx::query("UPDATE tts_jobs SET status='completed' WHERE id=?")
            .bind(&b)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(f.w.claim().await.unwrap(), Some(returning.clone()));
        sqlx::query("UPDATE tts_providers SET max_concurrency=2 WHERE id=?")
            .bind(&f.provider)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(f.w.claim().await.unwrap(), Some(foreign.clone()));
        let ordinals: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM tts_jobs WHERE batch_id='returning-batch' ORDER BY batch_ordinal",
        )
        .fetch_all(&f.w.pool)
        .await
        .unwrap();
        assert_eq!(ordinals, [returning, later]);
    }
}

#[tokio::test]
async fn standalone_order_noop_and_writer_rollback() {
    let f = Fixture::new().await;
    let a = f.add("排序甲").await;
    let b = f.add("排序乙").await;
    sqlx::query("UPDATE tts_jobs SET queue_rank=19,created_at_ms=CASE WHEN id=? THEN 0 ELSE 1 END")
        .bind(&a)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let before = snapshot(&f).await;
    sqlx::query("CREATE TRIGGER reject_noop BEFORE UPDATE ON tts_jobs BEGIN SELECT RAISE(ABORT,'no-op wrote'); END")
        .execute(&f.w.pool).await.unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    set_standalone_order(&mut tx, &f.user, &[a.clone(), b.clone()])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(snapshot(&f).await, before);
    sqlx::query("DROP TRIGGER reject_noop")
        .execute(&f.w.pool)
        .await
        .unwrap();
    // Abort after the first write, proving the caller's transaction rolls back
    // both normalization and the permutation rather than leaving a partial order.
    sqlx::query("CREATE TRIGGER reject_order BEFORE UPDATE OF queue_rank ON tts_jobs WHEN NEW.queue_rank=1 BEGIN SELECT RAISE(ABORT,'synthetic failure'); END")
        .execute(&f.w.pool).await.unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(
        set_standalone_order(&mut tx, &f.user, &[b.clone(), a.clone()])
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(snapshot(&f).await, before);
    sqlx::query("DROP TRIGGER reject_order")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET status='completed' WHERE id=?")
        .bind(&a)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let stale = snapshot(&f).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(set_standalone_order(&mut tx, &f.user, &[b, a])
        .await
        .is_err());
    tx.rollback().await.unwrap();
    assert_eq!(snapshot(&f).await, stale);
}

#[tokio::test]
async fn unit_order_cross_type_moves_preserve_fixed_slots_and_batch_ordinals() {
    let f = Fixture::new().await;
    let paused = f.add("固定暂停").await;
    let a = f.add("单项甲").await;
    let b1 = f.add("批次一").await;
    let b2 = f.add("批次二").await;
    let z = f.add("单项末").await;
    let book: String = sqlx::query_scalar("SELECT book_id FROM chapters WHERE id=?")
        .bind(&f.chapter)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES('unit-batch',?,?,'整批',1)").bind(&f.user).bind(book).execute(&f.w.pool).await.unwrap();
    for (i, id) in [&b1, &b2].iter().enumerate() {
        sqlx::query("UPDATE tts_jobs SET batch_id='unit-batch',batch_ordinal=? WHERE id=?")
            .bind(i as i64)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE tts_jobs SET status='paused' WHERE id=?")
        .bind(&paused)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let fixed: i64 = sqlx::query_scalar("SELECT queue_rank FROM tts_jobs WHERE id=?")
        .bind(&paused)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let desired = vec![b1.clone(), b2.clone(), a.clone(), z.clone()];
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    set_slotted_order(&mut tx, &f.user, &desired, true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let ordered: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tts_jobs ORDER BY queue_rank,created_at_ms,id")
            .fetch_all(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(ordered, [vec![paused.clone()], desired].concat());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT queue_rank FROM tts_jobs WHERE id=?")
            .bind(&paused)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        fixed
    );
    for invalid in [
        vec![b2.clone(), b1.clone(), a.clone(), z.clone()],
        vec![b1.clone(), a.clone(), b2.clone(), z.clone()],
        vec![paused.clone(), b1.clone(), b2.clone(), a.clone(), z.clone()],
    ] {
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(set_slotted_order(&mut tx, &f.user, &invalid, true)
            .await
            .is_err());
        tx.rollback().await.unwrap();
    }
    // Once a member is paused, every member's original slot becomes fixed.
    sqlx::query("UPDATE tts_jobs SET status='paused' WHERE id=?")
        .bind(&b1)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    set_slotted_order(&mut tx, &f.user, &[z.clone(), a.clone()], true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let ordered: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tts_jobs ORDER BY queue_rank,created_at_ms,id")
            .fetch_all(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(ordered, vec![paused, b1, b2, z, a]);
}

#[tokio::test]
async fn unrelated_unit_move_never_regroups_interleaved_reactivated_members() {
    let f = Fixture::new().await;
    let b1 = f.add("重新进入的成员").await;
    let a = f.add("夹在成员之间").await;
    let b2 = f.add("原排队成员").await;
    let c = f.add("单项丙").await;
    let d = f.add("单项丁").await;
    let book: String = sqlx::query_scalar("SELECT book_id FROM chapters WHERE id=?")
        .bind(&f.chapter)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES('interleaved',?,?,'交错批次',1)").bind(&f.user).bind(book).execute(&f.w.pool).await.unwrap();
    for (i, id) in [&b1, &b2].iter().enumerate() {
        sqlx::query("UPDATE tts_jobs SET batch_id='interleaved',batch_ordinal=? WHERE id=?")
            .bind(i as i64)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    set_slotted_order(&mut tx, &f.user, &[a.clone(), d.clone(), c.clone()], true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tts_jobs ORDER BY queue_rank,created_at_ms,id")
            .fetch_all(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(ids, vec![b1, a, b2, d, c]);
}

#[tokio::test]
async fn reversed_batches_are_fixed_and_destinations_cannot_split_a_batch() {
    let f = Fixture::new().await;
    let s1 = f.add("单项一").await;
    let paused = f.add("固定暂停").await;
    let s2 = f.add("单项二").await;
    let b1 = f.add("批次一").await;
    let b2 = f.add("批次二").await;
    let book: String = sqlx::query_scalar("SELECT book_id FROM chapters WHERE id=?")
        .bind(&f.chapter)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES('canonical',?,?,'标准顺序',1)").bind(&f.user).bind(book).execute(&f.w.pool).await.unwrap();
    for (i, id) in [&b1, &b2].iter().enumerate() {
        sqlx::query("UPDATE tts_jobs SET batch_id='canonical',batch_ordinal=? WHERE id=?")
            .bind(i as i64)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE tts_jobs SET status='paused' WHERE id=?")
        .bind(&paused)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let before = snapshot(&f).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(set_slotted_order(
        &mut tx,
        &f.user,
        &[b1.clone(), b2.clone(), s1.clone(), s2.clone()],
        true
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    assert_eq!(snapshot(&f).await, before);
    // A legacy order can reverse ordinals. New unrelated moves leave both fixed.
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    set_order(
        &mut tx,
        &f.user,
        &[
            b2.clone(),
            b1.clone(),
            s1.clone(),
            s2.clone(),
            paused.clone(),
        ],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    set_slotted_order(&mut tx, &f.user, &[s2.clone(), s1.clone()], true)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let order: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tts_jobs ORDER BY queue_rank,created_at_ms,id")
            .fetch_all(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(order, vec![b2, b1, s2, s1, paused]);
}
