//! 通过可控制响应时机的模拟服务和真实 SQLite 数据库复现中断场景，包括时钟偏差、
//! 上传后本地录音损坏、成品有效但本地无法接收，以及身份不可信。
use super::*;

#[derive(Clone, Copy)]
enum Fault {
    Missing,
    Damaged,
}

impl Trial {
    fn reference_path(&self) -> std::path::PathBuf {
        self.f
            .w
            .files
            .resolve(&format!(
                "reference_voices/{}/{}.wav",
                self.f.user, self.reference
            ))
            .unwrap()
    }

    fn break_reference(&self, fault: Fault) {
        let path = self
            .f
            .w
            .files
            .resolve(&format!(
                "reference_voices/{}/{}.wav",
                self.f.user, self.reference
            ))
            .unwrap();
        match fault {
            Fault::Missing => std::fs::remove_file(path).unwrap(),
            Fault::Damaged => {
                let mut bytes = std::fs::read(&path).unwrap();
                bytes[44] ^= 1;
                std::fs::write(path, bytes).unwrap();
            }
        }
    }

    /// 本地时钟显示父任务已过期，但由语音工厂按其时钟做最终判断，迟到的子任务仍可能获准。
    async fn expire_parent(&self) {
        self.sql(
            "UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0",
        )
        .await;
    }

    async fn lookup_misses(&mut self, id: &str) {
        self.poll(id, 404, json!({"code":"not_found"})).await;
    }

    async fn parent_state(&self, parent: &Value) -> (String, Option<String>) {
        let row =
            sqlx::query("SELECT phase,remote_phase FROM tts_factory_attempts WHERE task_id=?")
                .bind(parent["task_id"].as_str().unwrap())
                .fetch_one(&self.f.w.pool)
                .await
                .unwrap();
        (row.get("phase"), row.get("remote_phase"))
    }

    /// 执行一轮待发队列处理。用 `known` 响应对已存在任务的查询。
    async fn clean(&mut self, known: &[&Value]) -> String {
        let w = self.f.w.clone();
        let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
        let get = self.server.next("GET").await;
        let id = get.id.clone();
        match known.iter().find(|t| t["task_id"] == id.as_str()) {
            Some(task) => get.reply(200, (*task).clone()),
            None => get.reply(404, json!({"code":"not_found"})),
        }
        let delete = self.server.next("DELETE").await;
        assert_eq!(delete.id, id);
        delete.reply(204, Value::Null);
        h.await.unwrap();
        id
    }
}

#[tokio::test]
async fn behind_clock_child_is_fenced_by_a_parent_tombstone_before_any_verdict() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.interrupted_post(&id).await;
    let task = late.queued();
    let other = t.other_owner().await;
    t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1 WHERE current=0")
        .await;
    // The source can lag the local clock. Even a negative lookup must not
    // cut short the parent's usable window while a child is being prepared.
    t.lookup_misses(&id).await;
    t.f.w.recover().await.unwrap();
    assert_eq!(t.parent_state(&parent).await.0, "reusable");
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.expire_parent().await;

    // A negative lookup after local expiry cannot prove the child is absent.
    t.lookup_misses(&id).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "uncertain");
    assert!(a.get::<Option<&str>, _>("error_code").is_none());
    assert_eq!(t.parent_state(&parent).await.0, "retired");
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    assert!(t.f.w.claim().await.unwrap().is_none());

    // The remote queue admits the child after the local deadline, then the
    // parent is removed. The child must survive and be tracked normally.
    late.reply(202, task.clone());
    t.drain(&parent).await;
    assert_eq!(t.parent_state(&parent).await.1.as_deref(), Some("deleted"));
    t.f.w.id = Uuid::new_v4().to_string();
    t.f.w.recover().await.unwrap();
    t.poll(&id, 200, task.clone()).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("phase"), "poll");
    assert_eq!(a.get::<&str, _>("request_sha256"), task["request_sha256"]);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.poll(&id, 200, ready(task)).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
    t.server.empty();
}

#[tokio::test]
async fn confirmed_parent_tombstone_makes_the_next_negative_lookup_final() {
    for pause in [false, true] {
        let mut t = Trial::new().await;
        let (id, parent) = t.child().await;
        let late = t.interrupted_post(&id).await;
        let other = t.other_owner().await;
        t.expire_parent().await;
        if pause {
            t.f.control(&id, "pause").await;
        }
        t.lookup_misses(&id).await;
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
        t.f.w.recover().await.unwrap();
        // A failed DELETE leaves the outbox row. The DELETE can be repeated.
        let w = t.f.w.clone();
        let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
        t.server.next("GET").await.reply(200, parent.clone());
        t.server.next("DELETE").await.reply(503, Value::Null);
        h.await.unwrap();
        assert_eq!(t.count("tts_factory_deletions WHERE failures=1").await, 1);
        t.lookup_misses(&id).await;
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("phase"), "uncertain");
        assert!(a.get::<Option<&str>, _>("error_code").is_none());
        t.sql("UPDATE tts_factory_deletions SET due_ms=0").await;
        // A GET issued before the DELETE can return after it. It cannot
        // settle the child even when the acknowledgement is already durable.
        let (stale, h) = t.run(&id, "GET").await;
        assert_eq!(stale.id, late.id);
        t.drain(&parent).await;
        stale.reply(404, json!({"code":"not_found"}));
        h.await.unwrap();
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
        assert!(t.f.w.claim().await.unwrap().is_none());
        late.reply(409, json!({"code":"retry_unavailable"}));
        t.f.w.id = Uuid::new_v4().to_string();
        t.f.w.recover().await.unwrap();
        t.poll(&id, 404, json!({})).await;
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
        t.lookup_misses(&id).await;
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("phase"), "conflict");
        assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_EXPIRED");
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
        t.server.empty();
    }
}

#[tokio::test]
async fn cancel_while_waiting_for_the_fence_tombstones_both_remote_tasks() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.interrupted_post(&id).await;
    let child = late.id.clone();
    let other = t.other_owner().await;
    t.expire_parent().await;
    t.lookup_misses(&id).await;
    t.f.control(&id, "cancel").await;
    assert_eq!(t.count("tts_factory_deletions").await, 2);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=1").await, 1);
    assert!(t.f.w.claim().await.unwrap().is_none());
    let mut seen = vec![t.clean(&[&parent]).await, t.clean(&[&parent]).await];
    seen.sort();
    let mut expected = vec![child, parent["task_id"].as_str().unwrap().to_string()];
    expected.sort();
    assert_eq!(seen, expected);
    late.reply(410, json!({"code":"gone"}));
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
    t.server.empty();
}

#[tokio::test]
async fn untrusted_parent_cleanup_never_settles_the_child() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.interrupted_post(&id).await;
    t.expire_parent().await;
    t.lookup_misses(&id).await;
    // The parent's remote identity is valid but not ours: never delete it,
    // and do not treat the suppressed cleanup as a fence.
    let mut stranger = parent.clone();
    stranger["request_sha256"] = json!("9".repeat(64));
    let w = t.f.w.clone();
    let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
    t.server.next("GET").await.reply(200, stranger);
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.parent_state(&parent).await.1.as_deref(), Some("failed"));
    t.lookup_misses(&id).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
    assert!(t
        .attempt(&id)
        .await
        .get::<Option<&str>, _>("error_code")
        .is_none());
    drop(late);
    t.server.empty();
}

#[tokio::test]
async fn expiry_without_a_prior_send_still_needs_no_remote_fence() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    t.expire_parent().await;
    t.f.run(&id).await;
    assert_eq!(t.f.status(&id).await, "failed");
    assert_eq!(
        t.attempt(&id).await.get::<&str, _>("error_code"),
        "FACTORY_EXPIRED"
    );
    t.server.empty();
    t.f.w.recover().await.unwrap();
    t.drain(&parent).await;
}

#[tokio::test]
async fn lost_reference_after_upload_still_reads_the_terminal_state() {
    for fault in [Fault::Missing, Fault::Damaged] {
        for pause in [false, true] {
            let mut t = Trial::new().await;
            let id = t.add().await;
            let task = t.submit(&id).await;
            let other = t.other_owner().await;
            t.break_reference(fault);
            if pause {
                t.f.control(&id, "pause").await;
            }
            // A query needs only the stored identity, never the damaged WAV.
            t.poll(&id, 200, task.clone()).await;
            assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
            assert!(t.f.w.claim().await.unwrap().is_none());
            let result = ready(task);
            t.poll(&id, 200, result.clone()).await;
            let a = t.attempt(&id).await;
            assert_eq!(a.get::<&str, _>("phase"), "ready");
            assert_eq!(a.get::<&str, _>("resource_id"), result["resource_id"]);
            assert_eq!(
                a.get::<&str, _>("status"),
                if pause { "paused" } else { "retry_wait" }
            );
            assert_eq!(t.count("tts_factory_deletions").await, 0);
            // The remote result is kept and the source is available again.
            assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
            t.server.empty();
        }
    }
}

#[tokio::test]
async fn lost_reference_never_resends_and_never_clears_uncertainty() {
    for fault in [Fault::Missing, Fault::Damaged] {
        let mut t = Trial::new().await;
        let id = t.add().await;
        let late = t.interrupted_post(&id).await;
        let task = late.queued();
        let other = t.other_owner().await;
        t.break_reference(fault);
        for _ in 0..3 {
            // GET only: a POST would fail the mock's method assertion.
            t.lookup_misses(&id).await;
            let a = t.attempt(&id).await;
            // Eligible to retry the same key if the file is repaired. A
            // missing or damaged recording turns this lease into GET only.
            assert_eq!(a.get::<&str, _>("phase"), "resend");
            assert_eq!(a.get::<i64, _>("attempts"), 1);
            assert!(t.f.w.claim().await.unwrap().is_none());
        }
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        // The original upload is delivered late: the query sees it.
        late.reply(202, task.clone());
        t.poll(&id, 200, ready(task.clone())).await;
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
        assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
        t.server.empty();
        // Repairing the file restores the ability to resend when needed.
        let mut t = Trial::new().await;
        let id = t.add().await;
        let late = t.interrupted_post(&id).await;
        let path =
            t.f.w
                .files
                .resolve(&format!(
                    "reference_voices/{}/{}.wav",
                    t.f.user, t.reference
                ))
                .unwrap();
        let original = std::fs::read(&path).unwrap();
        t.break_reference(fault);
        t.lookup_misses(&id).await;
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "resend");
        t.lookup_misses(&id).await;
        std::fs::write(path, &original).unwrap();
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "resend");
        let (resend, h) = t.run(&id, "POST").await;
        assert_eq!(resend.id, late.id);
        resend.reply(202, late.queued());
        h.await.unwrap();
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    }
}

#[tokio::test]
async fn unsent_work_waits_or_stops_on_a_lost_reference_without_remote_calls() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    t.break_reference(Fault::Missing);
    t.f.run(&id).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "pending");
    assert!(a.get::<i64, _>("next_attempt_at_ms") > crate::auth::now_ms() + 15_000);
    t.server.empty();
}

#[tokio::test]
async fn retry_checks_the_exact_config_limit_before_switching_attempts() {
    use crate::tts::factory::input::{Config, Model};

    const LIMIT: usize = 16 * 1024 * 1024;
    for excess in [0, 1] {
        let mut t = Trial::new().await;
        let section = t.f.section(&"甲".repeat(469_115)).await;
        let revision: String =
            sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
                .bind(&section)
                .fetch_one(&t.f.w.pool)
                .await
                .unwrap();
        let mut config = Config {
            revision_id: revision.clone(),
            model: Model::Qwen3Tts,
            speed: 1.0,
            reference_text: "测试逐字稿".into(),
            readings: vec![],
            breaks: (1..=469_115)
                .map(|end_char| Break {
                    end_char,
                    pause_ms: 1000,
                })
                .collect(),
            max_failed_char_percent: None,
            retry_of: Some(Uuid::new_v4().to_string()),
        };
        // Shorten a few pauses by one decimal digit each. Measure the actual
        // JSON, including retry_of, without assuming a fixed field overhead.
        let trim = serde_json::to_vec(&config).unwrap().len() - (LIMIT + excess);
        for stop in &mut config.breaks[..trim] {
            stop.pause_ms = 999;
        }
        assert_eq!(serde_json::to_vec(&config).unwrap().len(), LIMIT + excess);
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let id = factory::admit(
            &mut tx,
            &t.f.w.files,
            "127.0.0.1",
            &t.f.user,
            &section,
            factory::Selection {
                revision_id: &revision,
                model_id: &t.model,
                reference_id: &t.reference,
                reference_version: 1,
                readings: config.readings,
                breaks: config.breaks,
                options: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
        // Seed the reusable result locally to avoid materializing a second
        // 469k-object JSON tree in the HTTP mock.
        sqlx::query(
            "UPDATE tts_factory_attempts SET phase='reusable',remote_phase='failed',
            expected_sha256=?1,request_sha256=?1,reuse_until_ms=?2 WHERE job_id=?3",
        )
        .bind("a".repeat(64))
        .bind(crate::auth::now_ms() + 3600000)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("UPDATE tts_jobs SET status='failed',attempts=1,error_code='FACTORY_QUALITY' WHERE id=?")
            .bind(&id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        t.break_reference(Fault::Missing);
        let parent = t.attempt(&id).await.get::<String, _>("task_id");
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let result = control_job(
            &mut tx,
            &t.f.user,
            &id,
            "retry",
            ControlSource::FactoryAttempt(1),
        )
        .await;
        // Commit even on error to verify the control itself did no writes.
        tx.commit().await.unwrap();
        let a = t.attempt(&id).await;
        if excess == 0 {
            result.unwrap();
            assert_eq!(a.get::<i64, _>("attempt_no"), 2);
            assert_eq!(a.get::<&str, _>("retry_of"), parent);
            assert_eq!(a.get::<&str, _>("phase"), "pending");
        } else {
            let err = result.unwrap_err();
            assert_eq!(err.status(), StatusCode::PAYLOAD_TOO_LARGE);
            assert_eq!(err.code(), "FACTORY_CONFIG_TOO_LARGE");
            assert_eq!(t.count("tts_factory_attempts").await, 1);
            assert_eq!(a.get::<&str, _>("task_id"), parent);
            assert_eq!(a.get::<i64, _>("attempt_no"), 1);
            assert_eq!(a.get::<i64, _>("attempts"), 1);
            assert_eq!(a.get::<&str, _>("phase"), "reusable");
            assert_eq!(a.get::<&str, _>("status"), "failed");
            assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_QUALITY");
        }
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        t.server.empty();
    }
}

#[tokio::test]
async fn successive_retries_use_only_the_latest_reusable_parent() {
    let mut t = Trial::new().await;
    let (id, first) = t.child().await;
    let second = blocked(t.submit(&id).await);
    t.poll(&id, 200, second.clone()).await;
    t.drain(&first).await;
    t.retry(&id, 2).await;
    let (call, h) = t.run(&id, "POST").await;
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["retry_of"],
        second["task_id"]
    );
    let task = call.queued();
    call.reply(202, task);
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    t.drain(&second).await;
    t.server.empty();
}

#[tokio::test]
async fn damaged_pending_child_keeps_the_same_parent_for_a_later_round() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let pending = t.attempt(&id).await;
    assert_eq!(pending.get::<&str, _>("phase"), "pending");
    let path = t.reference_path();
    let original = std::fs::read(&path).unwrap();
    t.break_reference(Fault::Damaged);
    // No upload was sent for this round: fail closed locally without a remote
    // call, without retiring the still-reusable parent, and without claiming
    // the source.
    t.f.run(&id).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "failed");
    assert_eq!(a.get::<&str, _>("phase"), "rejected");
    assert_eq!(a.get::<i64, _>("attempts"), 0);
    assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_CHANGED");
    assert_eq!(t.parent_state(&parent).await.0, "reusable");
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.server.empty();
    let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(control_job(
        &mut tx,
        &t.f.user,
        &id,
        "retry",
        ControlSource::FactoryAttempt(1)
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    // Restoring the exact original bytes lets the current round reuse the
    // same parent through the existing rejected-attempt retry path.
    std::fs::write(&path, &original).unwrap();
    t.retry(&id, 2).await;
    let (call, h) = t.run(&id, "POST").await;
    assert_ne!(call.id, pending.get::<String, _>("task_id"));
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["retry_of"],
        parent["task_id"]
    );
    let child = call.queued();
    call.reply(202, child.clone());
    h.await.unwrap();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<i64, _>("attempt_no"), 3);
    assert_eq!(a.get::<&str, _>("phase"), "poll");
    assert_eq!(
        a.get::<&str, _>("retry_of"),
        parent["task_id"].as_str().unwrap()
    );
    assert_eq!(a.get::<&str, _>("request_sha256"), child["request_sha256"]);
    assert_eq!(t.parent_state(&parent).await.0, "retired");
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    t.drain(&parent).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn damaged_pending_root_still_retires_without_remote_calls() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    t.break_reference(Fault::Damaged);
    t.f.run(&id).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "failed");
    assert_eq!(a.get::<&str, _>("phase"), "retired");
    assert_eq!(a.get::<i64, _>("attempts"), 0);
    assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_CHANGED");
    t.server.empty();
}

#[tokio::test]
async fn paused_or_damaged_pending_child_does_not_hold_the_source() {
    for paused in [false, true] {
        let mut t = Trial::new().await;
        let (id, parent) = t.child().await;
        if paused {
            t.f.control(&id, "pause").await;
            let a = t.attempt(&id).await;
            assert_eq!(a.get::<&str, _>("status"), "paused");
            assert_eq!(a.get::<&str, _>("phase"), "pending");
            assert_eq!(a.get::<i64, _>("attempts"), 0);
        } else {
            t.break_reference(Fault::Damaged);
            t.f.run(&id).await;
            let a = t.attempt(&id).await;
            assert_eq!(a.get::<&str, _>("status"), "failed");
            assert_eq!(a.get::<&str, _>("phase"), "rejected");
            assert_eq!(a.get::<i64, _>("attempts"), 0);
        }
        let other = t.other_owner().await;
        assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
        assert_eq!(t.parent_state(&parent).await.0, "reusable");
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        t.server.empty();
    }
}

#[tokio::test]
async fn damaged_pending_child_cannot_reuse_an_expired_parent_or_revoked_grant() {
    for case in ["expired", "account_revoked", "model_revoked"] {
        let mut t = Trial::new().await;
        let (id, parent) = t.child().await;
        let path = t.reference_path();
        let original = std::fs::read(&path).unwrap();
        t.break_reference(Fault::Damaged);
        t.f.run(&id).await;
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "rejected");
        std::fs::write(&path, &original).unwrap();
        match case {
            "expired" => {
                t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0")
                    .await
            }
            "account_revoked" => t.sql("UPDATE users SET active=0").await,
            "model_revoked" => t.sql("UPDATE tts_models SET clone_enabled=0").await,
            _ => unreachable!(),
        }
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(control_job(
            &mut tx,
            &t.f.user,
            &id,
            "retry",
            ControlSource::FactoryAttempt(2)
        )
        .await
        .is_err());
        tx.rollback().await.unwrap();
        assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=1").await, 0);
        t.server.empty();
        if case == "expired" {
            assert_eq!(t.f.status(&id).await, "failed");
            t.f.w.recover().await.unwrap();
        } else {
            assert_eq!(t.f.status(&id).await, "canceled");
        }
        assert_eq!(t.parent_state(&parent).await.0, "retired");
        assert_eq!(t.count("tts_factory_deletions").await, 1);
        t.drain(&parent).await;
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        t.server.empty();
    }
}

fn oversized(task: Value, part: &str, bytes: u64) -> Value {
    let mut task = ready(task);
    task["result"]["parts"][part]["bytes"] = json!(bytes);
    task
}

#[tokio::test]
async fn oversized_success_is_kept_remotely_reported_locally_and_frees_the_source() {
    for (part, bytes) in [
        ("timeline", (32u64 << 20) + 1),
        ("quality", (64u64 << 20) + 1),
        ("audio", (32u64 << 30) + 1),
        ("audio", u64::MAX - 180),
    ] {
        for pause in [false, true] {
            let mut t = Trial::new().await;
            let id = t.add().await;
            let task = t.submit(&id).await;
            let other = t.other_owner().await;
            let result = oversized(task, part, bytes);
            if pause {
                t.f.control(&id, "pause").await;
            }
            t.poll(&id, 200, result.clone()).await;
            let a = t.attempt(&id).await;
            assert_eq!(a.get::<&str, _>("phase"), "ready");
            assert_eq!(a.get::<&str, _>("resource_id"), result["resource_id"]);
            assert_eq!(a.get::<&str, _>("failure_code"), "FACTORY_OVERSIZE");
            assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_OVERSIZE");
            assert_eq!(
                a.get::<&str, _>("status"),
                if pause { "paused" } else { "failed" }
            );
            assert_eq!(t.count("tts_factory_deletions").await, 0);
            assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
            if pause {
                // Resume exposes the settled diagnosis and never publishes.
                t.f.control(&id, "resume").await;
                assert_eq!(t.f.status(&id).await, "failed");
            }
            let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            assert!(control_job(
                &mut tx,
                &t.f.user,
                &id,
                "retry",
                ControlSource::FactoryAttempt(1)
            )
            .await
            .is_err());
            tx.rollback().await.unwrap();
            assert!(t.f.w.claim().await.unwrap().is_none());
            // History retention must not silently dispose of an unpublished result.
            t.sql("UPDATE tts_jobs SET finished_at_ms=1 WHERE status='failed'")
                .await;
            t.f.w.cleanup().await.unwrap();
            assert_eq!(t.count("tts_factory_deletions").await, 0);
            // An explicit cancel removes the retained remote resource.
            t.f.control(&id, "cancel").await;
            assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
            t.drain(&result).await;
            assert_eq!(t.count("tts_factory_deletions").await, 0);
            t.server.empty();
        }
    }
}

#[tokio::test]
async fn a_malformed_report_is_still_a_protocol_error_not_an_oversized_one() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    let mut result = oversized(task, "audio", 33u64 << 30);
    result["result"]["parts"]["timeline"]["sha256"] = json!("not-a-digest");
    t.poll(&id, 200, result).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("phase"), "poll");
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
}

#[tokio::test]
async fn confirmed_task_needs_a_coded_conflict_before_it_is_abandoned() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    let other = t.other_owner().await;
    for (status, body) in [
        (409, Value::Null),
        (409, json!({})),
        (409, json!({"code":"gone"})),
        (409, json!({"code":"id_conflict","extra":true})),
        (409, json!("busy")),
        (410, json!({"code":"id_conflict"})),
        (404, json!({"code":"gone"})),
    ] {
        t.poll(&id, status, body).await;
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("phase"), "poll");
        assert_eq!(a.get::<&str, _>("status"), "retry_wait");
        assert!(a.get::<Option<&str>, _>("error_code").is_none());
        assert!(t.f.w.claim().await.unwrap().is_none());
    }
    t.poll(&id, 200, ready(task)).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.submit(&other).await;
    t.poll(&other, 409, json!({"code":"id_conflict"})).await;
    assert_eq!(t.attempt(&other).await.get::<&str, _>("phase"), "conflict");
    t.server.empty();
}

#[tokio::test]
async fn cleanup_retries_malformed_identities_and_suppresses_a_real_conflict() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    let result = ready(task);
    let other = t.other_owner().await;
    t.f.control(&id, "cancel").await;
    let bad = |key: &str, value: Value| {
        let mut bad = result.clone();
        bad[key] = value;
        bad
    };
    let attempts = [
        // Malformed or transient: keep the only record and retry later.
        bad("task_id", json!("abcd")),
        bad("request_sha256", json!("abcd")),
        bad("task_id", json!("ABCDEFAB-ABCD-4BCD-8BCD-ABCDEFABCDEF")),
        bad("request_sha256", json!("F".repeat(64))),
    ];
    for (i, reply) in attempts.into_iter().enumerate() {
        let w = t.f.w.clone();
        let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
        t.server.next("GET").await.reply(200, reply);
        h.await.unwrap();
        t.server.empty();
        assert_eq!(
            t.count(&format!(
                "tts_factory_deletions WHERE holds_slot=1 AND failures={}",
                i + 1
            ))
            .await,
            1
        );
        assert!(t.f.w.claim().await.unwrap().is_none());
        t.sql("UPDATE tts_factory_deletions SET due_ms=0").await;
    }
    // A valid but different identity is a real conflict: suppress, never DELETE.
    let w = t.f.w.clone();
    let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
    t.server
        .next("GET")
        .await
        .reply(200, bad("task_id", json!(Uuid::new_v4().to_string())));
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
    t.server.empty();
}

#[tokio::test]
async fn malformed_post_or_delete_never_drops_an_unresolved_upload() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.refused(&id, 422, "id_conflict").await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
    let (lookup, h) = t.run(&id, "GET").await;
    let mut bad = task.clone();
    bad["task_id"] = json!("bad");
    bad["request_sha256"] = json!("a".repeat(64));
    lookup.reply(200, bad);
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
    t.poll(&id, 200, task.clone()).await;
    t.poll(&id, 409, json!({})).await;
    t.f.control(&id, "cancel").await;
    for (status, body) in [
        (404, json!({"code":"id_conflict"})),
        (410, json!({})),
        (200, task.clone()),
    ] {
        let w = t.f.w.clone();
        let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
        t.server.next("GET").await.reply(status, body);
        if status == 200 {
            t.server.next("DELETE").await.reply(409, json!({}));
        }
        h.await.unwrap();
        t.server.empty();
        assert_eq!(
            t.count("tts_factory_deletions WHERE holds_slot=1 AND due_ms>0")
                .await,
            1
        );
        t.sql("UPDATE tts_factory_deletions SET due_ms=0").await;
    }
    t.drain(&task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}
