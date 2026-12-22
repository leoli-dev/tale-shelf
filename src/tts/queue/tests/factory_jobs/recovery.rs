use super::*;

impl Trial {
    pub(super) async fn other_owner(&self) -> String {
        self.sql("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms)
            SELECT 'other','other','other','其他用户',password_hash,'user',1,1 FROM users LIMIT 1;
            INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('other','other','测试',1,1);
            INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES('other','other','测试',0,1,1)").await;
        let f = Fixture {
            _dir: tempfile::tempdir().unwrap(),
            w: self.f.w.clone(),
            user: "other".into(),
            book: "other".into(),
            chapter: "other".into(),
            provider: self.provider.clone(),
            model: self.model.clone(),
        };
        let reference = Self::private_voice(&f).await;
        self.admit_for(&f, &reference, &f.section("甲乙丙丁").await)
            .await
            .unwrap()
    }

    pub(super) async fn child(&mut self) -> (String, Value) {
        let id = self.add().await;
        let parent = blocked(self.submit(&id).await);
        self.poll(&id, 200, parent.clone()).await;
        self.retry(&id, 1).await;
        (id, parent)
    }

    pub(super) async fn interrupted_post(&mut self, id: &str) -> Call {
        let (call, h) = self.run(id, "POST").await;
        h.abort();
        let _ = h.await;
        self.sql("UPDATE tts_jobs SET lease_expires_at_ms=0").await;
        self.f.w.id = Uuid::new_v4().to_string();
        self.f.w.recover().await.unwrap();
        call
    }

    pub(super) async fn lost_upload(&mut self, id: &str) -> Call {
        let call = self.interrupted_post(id).await;
        self.poll(id, 404, json!({"code":"not_found"})).await;
        assert_eq!(self.attempt(id).await.get::<&str, _>("phase"), "resend");
        call
    }

    pub(super) async fn refused(&mut self, id: &str, status: u16, code: &str) -> Value {
        let (call, h) = self.run(id, "POST").await;
        let task = call.queued();
        call.reply(status, json!({"code":code}));
        h.await.unwrap();
        task
    }

    pub(super) async fn missing(&mut self, id: &str, task: &Value) {
        let (lookup, h) = self.run(id, "GET").await;
        assert_eq!(lookup.id, task["task_id"]);
        lookup.reply(404, json!({"code":"not_found"}));
        h.await.unwrap();
    }

    async fn offline_attempts(&mut self, id: &str, count: i64) {
        let socket = self.server.offline().await;
        for _ in 0..count {
            self.sql("UPDATE tts_jobs SET next_attempt_at_ms=0").await;
            self.f.run(id).await;
        }
        self.server = Mock::serve(socket.listen(128).unwrap());
    }
}

#[tokio::test]
async fn pending_connect_failures_are_bounded_and_release_the_source() {
    for child in [false, true] {
        let mut t = Trial::new().await;
        let (id, parent) = if child {
            t.child().await
        } else {
            (t.add().await, Value::Null)
        };
        let key = t.attempt(&id).await.get::<String, _>("task_id");
        if child {
            t.offline_attempts(&id, 5).await;
        } else {
            for _ in 0..4 {
                let task = t.refused(&id, 429, "queue_full").await;
                assert_eq!(task["task_id"], key);
                t.missing(&id, &task).await;
            }
            t.offline_attempts(&id, 1).await;
        }
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("task_id"), key);
        assert_eq!(a.get::<i64, _>("attempts"), 5);
        assert_eq!(a.get::<&str, _>("phase"), "rejected");
        assert_eq!(a.get::<&str, _>("status"), "failed");
        assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_UNAVAILABLE");
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        let other = t.other_owner().await;
        let task = t.submit(&other).await;
        t.poll(&other, 200, ready(task)).await;
        if child {
            t.retry(&id, 2).await;
            let (call, h) = t.run(&id, "POST").await;
            assert_ne!(call.id, key);
            assert_eq!(
                call.upload.as_ref().unwrap()["spec"]["retry_of"],
                parent["task_id"]
            );
            let task = call.queued();
            call.reply(202, task);
            h.await.unwrap();
            t.drain(&parent).await;
        } else {
            t.f.control(&id, "cancel").await;
            assert_eq!(t.count("tts_factory_deletions").await, 0);
        }
        t.server.empty();
    }
}

#[tokio::test]
async fn refused_connection_on_last_resend_keeps_the_disconnected_upload() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    for _ in 0..3 {
        let task = t.refused(&id, 429, "queue_full").await;
        t.missing(&id, &task).await;
    }
    let (call, h) = t.run(&id, "POST").await;
    let task = call.queued();
    call.disconnect();
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
    t.missing(&id, &task).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "resend");
    t.offline_attempts(&id, 1).await;
    t.missing(&id, &task).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("phase"), "uncertain");
    assert_eq!(a.get::<i64, _>("attempts"), 5);
    let other = t.other_owner().await;
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.poll(&id, 200, ready(task)).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
    t.server.empty();
}

#[tokio::test]
async fn last_post_can_commit_after_repeated_negative_lookups_and_resume() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let key = t.attempt(&id).await.get::<String, _>("task_id");
    for _ in 0..4 {
        let task = t.refused(&id, 429, "queue_full").await;
        assert_eq!(task["task_id"], key);
        t.missing(&id, &task).await;
    }
    let late = t.interrupted_post(&id).await;
    assert_eq!(late.id, key);
    let task = late.queued();
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["phase"], "uncertain");
    assert_eq!(view["unconfirmed"], true);
    assert_eq!(view["holds_slot"], true);
    let (_, queue) = t.http.call("GET", "/queue", None, Value::Null).await;
    let queued_row = queue["active"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id.as_str())
        .expect("unconfirmed job is projected in the queue");
    assert_eq!(queued_row["unconfirmed"], true);
    assert_eq!(queued_row["holds_slot"], true);
    t.f.control(&id, "pause").await;
    let other = t.other_owner().await;
    for i in 0..9 {
        if i == 2 {
            t.f.control(&id, "resume").await;
        }
        t.missing(&id, &task).await;
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<i64, _>("attempts"), 5);
        assert_eq!(a.get::<&str, _>("phase"), "uncertain");
        let wait = a.get::<i64, _>("next_attempt_at_ms") - crate::auth::now_ms();
        assert!((15_000..=300_000).contains(&wait));
        if i >= 7 {
            assert!(wait > 298_000);
        }
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        assert!(t.f.w.claim().await.unwrap().is_none());
    }
    late.reply(202, task.clone());
    let result = ready(task);
    t.poll(&id, 200, result.clone()).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert_eq!(a.get::<&str, _>("resource_id"), result["resource_id"]);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["unconfirmed"], false);
    assert_eq!(view["holds_slot"], false);
    assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
    t.server.empty();
}

#[tokio::test]
async fn losing_a_read_only_lease_after_throttle_never_creates_remote_work() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.refused(&id, 429, "queue_full").await;
    let (lookup, h) = t.run(&id, "GET").await;
    assert_eq!(lookup.id, task["task_id"]);
    t.f.control(&id, "pause").await;
    t.sql("UPDATE tts_jobs SET lease_expires_at_ms=0").await;
    t.f.w.id = Uuid::new_v4().to_string();
    t.f.w.recover().await.unwrap();
    let other = t.other_owner().await;
    t.submit(&other).await;
    lookup.reply(404, json!({"code":"not_found"}));
    h.await.unwrap();
    assert_eq!(t.f.status(&id).await, "paused");
    t.f.control(&id, "cancel").await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn refused_resend_does_not_clear_an_older_upload_or_its_revocation_fence() {
    for (status, code) in [(413, "body_too_large"), (429, "queue_full")] {
        let mut t = Trial::new().await;
        let id = t.add().await;
        let late = t.lost_upload(&id).await;
        let task = t.refused(&id, status, code).await;
        assert_eq!(task, late.queued());
        t.missing(&id, &task).await;
        t.f.w.id = Uuid::new_v4().to_string();
        t.f.w.recover().await.unwrap();
        if status == 413 {
            // Definitive refusal of a resend stops further uploads.
            t.missing(&id, &task).await;
        }
        t.f.control(&id, "pause").await;
        t.missing(&id, &task).await;
        let other = t.other_owner().await;
        assert!(t.f.w.claim().await.unwrap().is_none());
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        sqlx::query("UPDATE users SET active=0 WHERE id=?")
            .bind(&t.f.user)
            .execute(&t.f.w.pool)
            .await
            .unwrap();
        assert_eq!(t.f.status(&id).await, "canceled");
        assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=1").await, 1);
        assert!(t.f.w.claim().await.unwrap().is_none());
        late.reply(202, task.clone());
        t.drain(&task).await;
        assert_eq!(t.f.w.claim().await.unwrap(), Some(other));
        t.server.empty();
    }
}

#[tokio::test]
async fn malformed_replies_do_not_prove_conflict_or_finish_cleanup() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let (call, h) = t.run(&id, "POST").await;
    let task = call.queued();
    call.reply(202, json!({}));
    h.await.unwrap();
    t.poll(&id, 409, Value::Null).await;
    let result = ready(task.clone());
    t.poll(&id, 200, result.clone()).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.f.control(&id, "cancel").await;
    let w = t.f.w.clone();
    let h = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
    let lookup = t.server.next("GET").await;
    assert_eq!(lookup.id, task["task_id"]);
    lookup.reply(409, Value::Null);
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions WHERE failures=1").await, 1);
    t.sql("UPDATE tts_factory_deletions SET due_ms=0").await;
    t.drain(&result).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn paused_refusal_releases_source_and_preserves_lookup_before_retry() {
    for (status, code) in [(429, "queue_full"), (401, "unauthorized")] {
        let mut t = Trial::new().await;
        let id = t.add().await;
        let task = t.refused(&id, status, code).await;
        t.f.control(&id, "pause").await;
        assert!(
            t.attempt(&id).await.get::<i64, _>("next_attempt_at_ms")
                > crate::auth::now_ms() + 15_000
        );
        t.sql("UPDATE tts_jobs SET next_attempt_at_ms=0").await;
        t.f.w.id = Uuid::new_v4().to_string();
        t.f.w.recover().await.unwrap();
        assert!(t.f.w.claim().await.unwrap().is_none());
        let other = t.other_owner().await;
        let other_task = t.submit(&other).await;
        t.f.control(&id, "resume").await;
        assert!(t.f.w.claim().await.unwrap().is_none());
        t.poll(&other, 200, ready(other_task)).await;
        t.missing(&id, &task).await;
        assert_eq!(t.submit(&id).await, task);
        t.poll(&id, 200, ready(task)).await;
        assert_eq!(t.attempt(&id).await.get::<i64, _>("attempts"), 2);
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        t.server.empty();
    }
}

#[tokio::test]
async fn all_refused_children_keep_the_same_parent_until_a_new_round_is_confirmed() {
    for (status, code, throttles) in [
        (413, "body_too_large", 0),
        (422, "invalid_section_or_reference", 0),
        (503, "model_not_installed", 1),
        (429, "queue_full", 4),
    ] {
        let mut t = Trial::new().await;
        let (id, parent) = t.child().await;
        for _ in 0..throttles {
            let task = t.refused(&id, 429, "queue_full").await;
            t.missing(&id, &task).await;
        }
        let refused = t.refused(&id, status, code).await;
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("status"), "failed");
        assert_eq!(a.get::<&str, _>("phase"), "rejected");
        if code == "invalid_section_or_reference" {
            assert_eq!(
                a.get::<Option<&str>, _>("error_code"),
                Some("FACTORY_UPLOAD_REJECTED")
            );
            let message: String =
                sqlx::query_scalar("SELECT error_message FROM tts_jobs WHERE id=?")
                    .bind(&id)
                    .fetch_one(&t.f.w.pool)
                    .await
                    .unwrap();
            assert!(message.contains("invalid_section_or_reference"));
            assert!(message.contains("旧版本"));
            assert!(message.contains("尚未支持未标注的英文"));
            assert!(message.contains("设置读音"));
            assert!(message.contains("调整停顿"));
            assert!(message.contains("参考录音"));
            assert!(!message.contains("请检查输入内容"));
        }
        assert_eq!(a.get::<i64, _>("attempts"), throttles + 1);
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        let other = t.other_owner().await;
        let task = t.submit(&other).await;
        t.poll(&other, 200, ready(task)).await;
        t.retry(&id, 2).await;
        let (call, h) = t.run(&id, "POST").await;
        assert_ne!(call.id, refused["task_id"]);
        assert_eq!(
            call.upload.as_ref().unwrap()["spec"]["retry_of"],
            parent["task_id"]
        );
        let child = call.queued();
        call.reply(202, child);
        h.await.unwrap();
        assert_eq!(t.attempt(&id).await.get::<i64, _>("attempt_no"), 3);
        t.drain(&parent).await;
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        t.server.empty();
    }
}

#[tokio::test]
async fn retry_unavailable_during_parallel_preparation_can_follow_a_commit() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.lost_upload(&id).await;
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["phase"], "resend");
    assert_eq!(view["unconfirmed"], true);
    assert_eq!(view["holds_slot"], true);
    let (resend, h) = t.run(&id, "POST").await;
    let task = late.queued();
    assert_eq!(resend.queued(), task);
    late.reply(202, task.clone());
    t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0")
        .await;
    resend.reply(409, json!({"code":"retry_unavailable"}));
    h.await.unwrap();
    t.f.w.id = Uuid::new_v4().to_string();
    t.f.w.recover().await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let result = ready(task);
    t.poll(&id, 200, result.clone()).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.drain(&parent).await;
    t.f.control(&id, "cancel").await;
    t.drain(&result).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn late_child_after_negative_lookup_survives_expiry_and_restart() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.lost_upload(&id).await;
    let task = late.queued();
    // The server commits after GET and before expiry. The 202 is lost.
    late.reply(202, task.clone());
    let result = ready(task);
    t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0")
        .await;
    t.f.w.recover().await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.poll(&id, 200, result.clone()).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert_eq!(a.get::<&str, _>("resource_id"), result["resource_id"]);
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    t.drain(&parent).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn model_refusal_allows_owner_to_retry_from_the_valid_parent() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let (child, h) = t.run(&id, "POST").await;
    let rejected = child.id.clone();
    child.reply(503, json!({"code":"model_not_installed"}));
    h.await.unwrap();
    assert_eq!(t.f.status(&id).await, "failed");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "rejected");
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    for (owner, round, action) in [
        (&*t.f.user, 1, "retry"),
        ("other", 2, "retry"),
        (&*t.f.user, 1, "cancel"),
    ] {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(control_job(
            &mut tx,
            owner,
            &id,
            action,
            ControlSource::FactoryAttempt(round)
        )
        .await
        .is_err());
        tx.rollback().await.unwrap();
    }
    t.retry(&id, 2).await;
    let (retry, h) = t.run(&id, "POST").await;
    assert_ne!(retry.id, rejected);
    assert_eq!(
        retry.upload.as_ref().unwrap()["spec"]["retry_of"],
        parent["task_id"]
    );
    let task = retry.queued();
    retry.reply(202, task.clone());
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    t.drain(&parent).await;
    t.poll(&id, 200, blocked(task)).await;
    assert_eq!(t.attempt(&id).await.get::<i64, _>("attempt_no"), 3);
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
    t.retry(&id, 3).await;
    assert_eq!(t.count("tts_factory_attempts").await, 4);
}

#[tokio::test]
async fn refusal_of_a_resend_cannot_replace_or_delete_a_preparing_child() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.lost_upload(&id).await;
    let (resend, h) = t.run(&id, "POST").await;
    assert_eq!(resend.id, late.id);
    resend.reply(503, json!({"code":"model_not_installed"}));
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
    let task = late.queued();
    late.reply(202, task.clone());
    t.poll(&id, 200, ready(task)).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.drain(&parent).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn paused_remote_completion_frees_source_for_another_account() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    t.f.control(&id, "pause").await;
    let next = t.other_owner().await;
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.poll(&id, 200, task.clone()).await;
    assert_eq!(t.f.status(&id).await, "paused");
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.poll(&id, 200, ready(task)).await;
    assert_eq!(t.f.status(&id).await, "paused");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.submit(&next).await;
    t.f.control(&id, "resume").await;
    assert_eq!(t.f.status(&id).await, "retry_wait");
    assert_eq!(t.f.w.claim().await.unwrap(), Some(id.clone()));
    t.server.empty();
}

#[tokio::test]
async fn terminal_failure_is_independent_of_delete_retries() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let mut failure = blocked(t.submit(&id).await);
    failure["error"]["reuse_until_ms"] = Value::Null;
    t.poll(&id, 200, failure.clone()).await;
    let next = t.add().await;
    let w = t.f.w.clone();
    let cleanup = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
    t.server.next("GET").await.reply(200, failure);
    t.server.next("DELETE").await.reply(503, Value::Null);
    cleanup.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    assert_eq!(t.f.w.claim().await.unwrap(), Some(next));
}

#[tokio::test]
async fn paused_resend_only_looks_up_and_settles_failure_after_expiry() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let late = t.lost_upload(&id).await;
    t.f.control(&id, "pause").await;
    let next = t.other_owner().await;
    let (lookup, h) = t.run(&id, "GET").await;
    // The absence observed before expiry is delivered after the deadline.
    let task = late.queued();
    late.reply(202, task.clone());
    t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0")
        .await;
    lookup.reply(404, json!({"code":"not_found"}));
    h.await.unwrap();
    t.f.w.recover().await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.f.status(&id).await, "paused");
    t.poll(&id, 200, blocked(task)).await;
    assert_eq!(t.f.status(&id).await, "paused");
    t.drain(&parent).await;
    t.submit(&next).await;
    t.f.control(&id, "resume").await;
    assert_eq!(t.f.status(&id).await, "failed");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "reusable");
    t.server.empty();
}

#[tokio::test]
async fn global_pause_allows_only_reconciliation_and_cancel_fences_late_reply() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let late = t.lost_upload(&id).await;
    let task = late.queued();
    late.reply(202, task.clone());
    t.add().await;
    t.sql("INSERT INTO user_queue_state(user_id,paused,updated_at_ms) SELECT id,1,1 FROM users")
        .await;
    let next = t.other_owner().await;
    let (lookup, h) = t.run(&id, "GET").await;
    t.f.control(&id, "cancel").await;
    let result = ready(task);
    lookup.reply(200, result.clone());
    h.await.unwrap();
    assert_eq!(t.f.status(&id).await, "canceled");
    assert!(t.f.w.claim().await.unwrap().is_none());
    let w = t.f.w.clone();
    let cleanup = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
    t.server.next("GET").await.reply(200, result);
    let delete = t.server.next("DELETE").await;
    // A slow or failed DELETE cannot keep the source after proof of termination.
    t.submit(&next).await;
    delete.reply(503, Value::Null);
    cleanup.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
}

async fn large_failure(t: &mut Trial) -> (String, Value) {
    let n = 100_000;
    let id = t.admit(&t.f.section(&"甲".repeat(n)).await).await.unwrap();
    let mut task = blocked(t.submit(&id).await);
    task["progress"] = json!({"percent":70,"approved":1,"total":n,"attempts":n});
    task["error"]["quality"] = json!({"total_chars":n,"failed_chars":n-1,"failed_segments":n-1,"failed_char_percent":99.999,"max_failed_char_percent":10.0});
    task["error"]["issues"] = Value::Array(
        (1..n)
            .map(|i| json!({"start_char":i,"end_char":i+1,"reasons":["signal"]}))
            .collect(),
    );
    assert!(task.to_string().len() > 4 << 20);
    (id, task)
}

#[tokio::test]
async fn large_report_keeps_quality_failure_and_reuse() {
    let mut t = Trial::new().await;
    let (id, task) = large_failure(&mut t).await;
    t.poll(&id, 200, task).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_QUALITY");
    assert_eq!(a.get::<&str, _>("phase"), "reusable");
    let preview: Value = serde_json::from_str(a.get("failure_preview")).unwrap();
    assert_eq!(preview["quality"]["failed_chars"], 99999);
    assert_eq!(preview["issue_count"], 99999);
    assert_eq!(preview["issues"].as_array().unwrap().len(), 8);
    assert_eq!(
        preview["issues"][0],
        json!({"start_char":1,"end_char":2,"reasons":["signal"]})
    );
    t.retry(&id, 1).await;
    assert_eq!(t.count("tts_factory_attempts WHERE current=0 AND failure_code='FACTORY_QUALITY' AND failure_preview IS NOT NULL").await,1);
}

#[tokio::test]
async fn large_report_can_be_verified_after_cancellation() {
    let mut t = Trial::new().await;
    let (id, task) = large_failure(&mut t).await;
    t.f.control(&id, "cancel").await;
    t.drain(&task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn expired_unconfirmed_child_requires_a_final_negative_lookup() {
    let mut t = Trial::new().await;
    let (id, parent) = t.child().await;
    let child = t.lost_upload(&id).await;
    t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0")
        .await;
    t.poll(&id, 503, Value::Null).await;
    t.f.w.recover().await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let (lookup, h) = t.run(&id, "GET").await;
    assert_eq!(lookup.id, child.id);
    lookup.reply(404, json!({"code":"not_found"}));
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "uncertain");
    t.f.w.recover().await.unwrap();
    t.drain(&parent).await;
    t.missing(&id, &child.queued()).await;
    assert_eq!(
        t.attempt(&id).await.get::<&str, _>("error_code"),
        "FACTORY_EXPIRED"
    );
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}
