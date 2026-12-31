use super::fixes::Http;
use super::*;
use crate::tts::factory::input::{Break, Reading};
use uuid::Uuid;
mod fences;
mod mixed;
mod mock;
mod publish;
mod recovery;
mod synthetic;
use mock::{blocked, ready, Call, Mock};

struct Trial {
    f: Fixture,
    server: Mock,
    http: Http,
    provider: String,
    model: String,
    reference: String,
}

impl Trial {
    async fn new() -> Self {
        let mut f = Fixture::new().await;
        let http = Http::with_http_hosts(&f, "127.0.0.1").await;
        let key = f._dir.path().join("synthetic-keyring");
        let ring = crate::crypto::MasterKeyRing::load(&key).unwrap();
        f.w.factory_keyring = Some(key);
        f.w.factory_http_hosts = "127.0.0.1".into();
        let server = Mock::start().await;
        let provider = Uuid::new_v4();
        let encrypted =
            tts::secrets::encrypt(&ring, provider, "factory", &Uuid::new_v4().to_string()).unwrap();
        let provider = provider.to_string();
        let pool = &f.w.pool;
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms)
            VALUES(?,'factory','测试',?,?,1,100,300,1,1)").bind(&provider).bind(&server.url).bind(encrypted).execute(pool).await.unwrap();
        tts::catalog::upsert(
            &mut pool.acquire().await.unwrap(),
            &provider,
            tts::factory::provider::catalog(),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE tts_models SET clone_enabled=1 WHERE provider_id=?")
            .bind(&provider)
            .execute(pool)
            .await
            .unwrap();
        let model = sqlx::query_scalar(
            "SELECT id FROM tts_models WHERE provider_id=? AND model_key='qwen3-tts'",
        )
        .bind(&provider)
        .fetch_one(pool)
        .await
        .unwrap();
        let reference = Self::private_voice(&f).await;
        Self {
            f,
            server,
            http,
            provider,
            model,
            reference,
        }
    }
    async fn private_voice(f: &Fixture) -> String {
        let reference = f.add_reference(4000, "测试逐字稿", "测试声音").await;
        let rel = format!("reference_voices/{}/{reference}.wav", f.user);
        let bytes = std::fs::read(
            f.w.files
                .resolve(&format!("reference_voices/{reference}.wav"))
                .unwrap(),
        )
        .unwrap();
        f.w.files.write_atomic(&rel, &bytes).unwrap();
        sqlx::query("UPDATE reference_voices SET file_path=? WHERE id=?")
            .bind(rel)
            .bind(&reference)
            .execute(&f.w.pool)
            .await
            .unwrap();
        reference
    }
    async fn add(&self) -> String {
        let s = self.f.section("甲乙丙丁").await;
        self.admit(&s).await.unwrap()
    }
    async fn admit(&self, s: &str) -> Result<String, ApiError> {
        self.admit_for(&self.f, &self.reference, s).await
    }
    async fn admit_for(&self, f: &Fixture, reference: &str, s: &str) -> Result<String, ApiError> {
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let revision: String =
            sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
                .bind(s)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        let id = factory::admit(
            &mut tx,
            &f.w.files,
            "127.0.0.1",
            &f.user,
            s,
            factory::Selection {
                revision_id: &revision,
                model_id: &self.model,
                reference_id: reference,
                reference_version: 1,
                readings: vec![Reading {
                    start_char: 0,
                    end_char: 1,
                    spoken: "甲".into(),
                    phonetic: None,
                }],
                breaks: vec![Break {
                    end_char: 3,
                    pause_ms: 200,
                }],
                options: serde_json::json!({}),
            },
        )
        .await?;
        tx.commit().await.unwrap();
        Ok(id)
    }
    async fn sql(&self, query: &str) {
        sqlx::raw_sql(query).execute(&self.f.w.pool).await.unwrap();
    }
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&self.f.w.pool)
            .await
            .unwrap()
    }
    async fn attempt(&self, id: &str) -> sqlx::sqlite::SqliteRow {
        sqlx::query("SELECT a.*,j.status,j.attempts,j.next_attempt_at_ms,j.lease_owner,j.chars_done,j.section_revision_id,j.error_code
            FROM tts_factory_attempts a JOIN tts_jobs j ON j.id=a.job_id WHERE current=1 AND job_id=?")
            .bind(id).fetch_one(&self.f.w.pool).await.unwrap()
    }
    async fn retry(&self, id: &str, attempt: i64) {
        let mut tx = self.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        control_job(
            &mut tx,
            &self.f.user,
            id,
            "retry",
            ControlSource::FactoryAttempt(attempt),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    async fn run(&mut self, id: &str, method: &str) -> (Call, tokio::task::JoinHandle<()>) {
        sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
            .bind(id)
            .execute(&self.f.w.pool)
            .await
            .unwrap();
        let worker = self.f.w.clone();
        let job = worker.claim().await.unwrap().unwrap();
        assert_eq!(job, id);
        let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
        (self.server.next(method).await, handle)
    }
    async fn submit(&mut self, id: &str) -> Value {
        let (call, handle) = self.run(id, "POST").await;
        let task = call.queued();
        call.reply(202, task.clone());
        handle.await.unwrap();
        assert_eq!(self.attempt(id).await.get::<&str, _>("phase"), "poll");
        task
    }
    async fn poll(&mut self, id: &str, status: u16, response: Value) {
        let (call, handle) = self.run(id, "GET").await;
        if let Some(task) = response["task_id"].as_str() {
            assert_eq!(call.id, task);
        }
        call.reply(status, response);
        handle.await.unwrap();
    }
    async fn drain(&mut self, task: &Value) {
        let worker = self.f.w.clone();
        let handle = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
        let call = self.server.next("GET").await;
        assert_eq!(call.id, task["task_id"]);
        call.reply(200, task.clone());
        let delete = self.server.next("DELETE").await;
        assert_eq!(delete.id, task["task_id"]);
        delete.reply(204, Value::Null);
        handle.await.unwrap();
    }
}

#[tokio::test]
async fn lost_post_then_missing_reuses_exact_upload_and_tracks_original_revision() {
    let mut t = Trial::new().await;
    let section = t.f.section("\u{feff}甲乙丙丁\r\n").await;
    let id = t.admit(&section).await.unwrap();
    assert_eq!(t.admit(&section).await.unwrap_err().code(), "JOB_EXISTS");
    let (first, handle) = t.run(&id, "POST").await;
    let wire = first.upload.clone().unwrap();
    assert_eq!(wire["spec"]["text"], "\u{feff}甲乙丙丁\r\n");
    assert!(wire["spec"].get("max_failed_char_percent").is_none());
    let original = wire["spec"]["revision_id"].clone();
    let task = first.queued();
    let a = t.attempt(&id).await;
    assert!(a.get::<Option<&str>, _>("request_sha256").is_none());
    assert_eq!(a.get::<&str, _>("expected_sha256"), task["request_sha256"]);
    handle.abort();
    let _ = handle.await;
    drop(first);
    t.sql("UPDATE tts_jobs SET lease_expires_at_ms=0;
        INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
            SELECT 'new',section_id,2,'换文',2,sha256,origin,created_by,2 FROM section_revisions;
        UPDATE sections SET current_revision_id='new'").await;
    t.f.w.id = Uuid::new_v4().to_string();
    t.f.w.recover().await.unwrap();
    t.poll(&id, 404, json!({"code":"not_found"})).await;
    let (second, run) = t.run(&id, "POST").await;
    assert_eq!(second.id, task["task_id"]);
    assert!(second.upload.as_ref() == Some(&wire));
    second.reply(200, task.clone());
    run.await.unwrap();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("request_sha256"), task["request_sha256"]);
    assert!(a.get::<i64, _>("next_attempt_at_ms") > crate::auth::now_ms() + 15000);
    assert!(a.get::<Option<&str>, _>("lease_owner").is_none());
    let next = t.add().await;
    assert!(t.f.w.claim().await.unwrap().is_none());
    let fake = t.f.add("其他来源").await;
    assert_eq!(t.f.w.claim().await.unwrap(), Some(fake));
    let mut running = task.clone();
    running["status"] = json!("running");
    running["phase"] = json!("repairing");
    running["progress"]["percent"] = json!(60);
    t.poll(&id, 200, running).await;
    assert_eq!(t.attempt(&id).await.get::<i64, _>("chars_done"), 4);
    let result = ready(task.clone());
    t.poll(&id, 200, result.clone()).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("section_revision_id"), original);
    assert_eq!(a.get::<&str, _>("resource_id"), result["resource_id"]);
    assert!(a.get::<Option<i64>, _>("next_attempt_at_ms").is_none());
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_job_chunks").await, 0);
    assert_eq!(t.f.w.claim().await.unwrap(), Some(next));
    let (_, job) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(job["options"], json!({"speed":1.0}));
    for hidden in [
        task["task_id"].as_str().unwrap(),
        task["request_sha256"].as_str().unwrap(),
        "测试逐字稿",
        "readings",
        "breaks",
    ] {
        assert!(!job.to_string().contains(hidden));
    }
}

#[tokio::test]
async fn reusable_parent_survives_throttle_and_crash_until_child_confirmation() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    let failed = blocked(task);
    t.poll(&id, 200, failed.clone()).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "reusable");
    for source in [
        ControlSource::Admin,
        ControlSource::Indirect,
        ControlSource::OwnerJob,
    ] {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(control_job(&mut tx, &t.f.user, &id, "retry", source)
            .await
            .is_err());
    }
    t.retry(&id, 1).await;
    let (call, h) = t.run(&id, "POST").await;
    assert_ne!(call.id, failed["task_id"]);
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["retry_of"],
        failed["task_id"]
    );
    let child = call.queued();
    call.reply(429, json!({"code":"queue_full"}));
    h.await.unwrap();
    assert!(
        t.attempt(&id).await.get::<i64, _>("next_attempt_at_ms") > crate::auth::now_ms() + 15000
    );
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.poll(&id, 404, json!({"code":"not_found"})).await;
    let (call, h) = t.run(&id, "POST").await;
    assert_eq!(call.queued(), child);
    h.abort();
    let _ = h.await;
    drop(call);
    t.sql("UPDATE tts_jobs SET lease_expires_at_ms=0; UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0").await;
    t.f.w.recover().await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.poll(&id, 200, child).await;
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    t.drain(&failed).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn confirmed_loss_and_conflicts_never_resubmit_or_delete() {
    let mut t = Trial::new().await;
    for status in [404, 410, 409, 200] {
        let id = t.add().await;
        let mut task = t.submit(&id).await;
        task["request_sha256"] = json!("0".repeat(64));
        let reply = match status {
            404 => json!({"code":"not_found"}),
            410 => json!({"code":"gone"}),
            409 => json!({"code":"id_conflict"}),
            _ => task,
        };
        t.poll(&id, status, reply).await;
        assert_eq!(t.f.status(&id).await, "failed");
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "conflict");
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
        t.f.control(&id, "cancel").await;
    }
    let id = t.add().await;
    let (call, h) = t.run(&id, "POST").await;
    call.reply(409, json!({"code":"id_conflict"}));
    h.await.unwrap();
    assert_eq!(t.f.status(&id).await, "failed");
    t.sql("DELETE FROM tts_jobs").await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn pause_pins_acceptance_and_lost_lease_cannot_replace_success() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let (call, h) = t.run(&id, "POST").await;
    let task = call.queued();
    t.f.control(&id, "pause").await;
    call.reply(202, task.clone());
    h.await.unwrap();
    let row = t.attempt(&id).await;
    assert_eq!(row.get::<&str, _>("status"), "paused");
    assert_eq!(row.get::<&str, _>("request_sha256"), task["request_sha256"]);
    t.f.control(&id, "resume").await;
    assert!(t.f.w.claim().await.unwrap().is_none());
    let (late, old) = t.run(&id, "GET").await;
    t.sql("UPDATE tts_jobs SET lease_expires_at_ms=0").await;
    t.f.w.recover().await.unwrap();
    t.f.w.id = Uuid::new_v4().to_string();
    let done = ready(task.clone());
    t.poll(&id, 200, done.clone()).await;
    late.reply(200, task);
    old.await.unwrap();
    assert_eq!(
        t.attempt(&id).await.get::<&str, _>("resource_id"),
        done["resource_id"]
    );
    t.f.control(&id, "pause").await;
    t.f.control(&id, "resume").await;
    assert_eq!(t.f.w.claim().await.unwrap(), Some(id.clone()));
    t.sql("UPDATE tts_models SET clone_enabled=0").await;
    assert_eq!(t.f.status(&id).await, "canceled");
    t.drain(&done).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn tombstone_precedes_late_post_and_survives_purge_and_lost_ack() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let (late, h) = t.run(&id, "POST").await;
    let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(
        control_job(&mut tx, "other", &id, "cancel", ControlSource::OwnerJob)
            .await
            .is_err()
    );
    apply_control(&mut tx, &t.f.user, &id, "cancel")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    t.sql("DELETE FROM books").await;
    assert_eq!(t.count("tts_factory_jobs").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    for status in [404, 410] {
        let w = t.f.w.clone();
        let cleanup = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
        let check = t.server.next("GET").await;
        assert_eq!(check.id, late.id);
        check.reply(
            status,
            json!({"code":if status == 404 { "not_found" } else { "gone" }}),
        );
        let delete = t.server.next("DELETE").await;
        assert_eq!(delete.id, late.id);
        if status == 404 {
            cleanup.abort();
            let _ = cleanup.await;
            delete.reply(204, Value::Null);
            assert_eq!(t.count("tts_factory_deletions").await, 1);
        } else {
            delete.reply(204, Value::Null);
            cleanup.await.unwrap();
        }
    }
    late.reply(410, json!({"code":"gone"}));
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.count("tts_jobs").await, 0);
}

#[tokio::test]
async fn removed_model_during_query_and_expiry_before_dispatch_cannot_publish_or_send() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let failed = blocked(t.submit(&id).await);
    t.poll(&id, 200, failed.clone()).await;
    t.retry(&id, 1).await;
    t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1 WHERE current=0")
        .await;
    t.f.run(&id).await;
    assert_eq!(t.f.status(&id).await, "failed");
    t.server.empty();
    t.f.w.recover().await.unwrap();
    t.drain(&failed).await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    let (call, h) = t.run(&id, "GET").await;
    t.sql("UPDATE tts_models SET present=0 WHERE model_key='qwen3-tts'")
        .await;
    let result = ready(task);
    call.reply(200, result.clone());
    h.await.unwrap();
    assert_eq!(t.f.status(&id).await, "canceled");
    t.drain(&result).await;
}

#[tokio::test]
async fn live_revocation_and_cascades_preserve_only_safe_cleanup() {
    let mut t = Trial::new().await;
    for sql in [
        "UPDATE users SET active=0; UPDATE users SET active=1",
        "UPDATE tts_providers SET enabled=0 WHERE kind='factory'; UPDATE tts_providers SET enabled=1",
        "UPDATE books SET trashed_at_ms=1; UPDATE books SET trashed_at_ms=NULL",
        "DELETE FROM sections",
        "DELETE FROM reference_voices",
    ] {
        let id=t.add().await;
        let (call,h)=t.run(&id,"POST").await;
        let task=call.queued();
        t.sql(sql).await;
        call.reply(202,task.clone());
        h.await.unwrap();
        assert_eq!(t.count("tts_factory_live").await,0);
        assert_eq!(t.count("tts_factory_deletions").await,1);
        t.drain(&task).await;
        assert_eq!(t.count("tts_factory_deletions").await,0);
    }
}

#[tokio::test]
async fn batch_controls_and_same_target_rotation_preserve_one_attempt() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let next = t.add().await;
    t.sql(
        "INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'unit',owner_id,book_id,'测试',1 FROM tts_jobs LIMIT 1;
           UPDATE tts_jobs SET batch_id='unit',batch_ordinal=queue_rank",
    )
    .await;
    let (call, h) = t.run(&id, "POST").await;
    let first = call.auth_digest;
    let task = call.queued();
    call.reply(202, task.clone());
    h.await.unwrap();
    let (status, view) = t
        .http
        .call("POST", "/batches/unit/pause", None, Value::Null)
        .await;
    assert_eq!(status, 200);
    assert_eq!(view["batches"][0]["job_ids"], json!([id, next]));
    assert_eq!(t.f.status(&id).await, "paused");
    let path = format!("/admin/tts/providers/{}", t.provider);
    let change = t.http.call(
        "PATCH",
        &path,
        Some("\"1\""),
        json!({"secret":Uuid::new_v4().to_string()}),
    );
    let probe = async {
        let call = t.server.next("GET").await;
        let auth = call.auth_digest;
        call.reply(404, Value::Null);
        auth
    };
    let ((status, _), auth) = tokio::join!(change, probe);
    assert_eq!(status, 200);
    assert!(auth != first);
    assert_eq!(
        t.http
            .call("POST", "/batches/unit/resume", None, Value::Null)
            .await
            .0,
        200
    );
    let (call, h) = t.run(&id, "GET").await;
    assert_eq!(call.id, task["task_id"]);
    assert!(call.auth_digest == auth);
    call.reply(200, task.clone());
    h.await.unwrap();
    assert_eq!(
        t.http
            .call("POST", "/batches/unit/cancel", None, Value::Null)
            .await
            .0,
        200
    );
    assert_eq!(t.f.status(&next).await, "canceled");
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    t.drain(&task).await;
}

impl Trial {
    async fn rotate_secret(&mut self, old_auth: [u8; 32]) -> [u8; 32] {
        let auth = self.rotate_secret_current().await;
        assert!(auth != old_auth);
        auth
    }

    async fn rotate_secret_current(&mut self) -> [u8; 32] {
        let path = format!("/admin/tts/providers/{}", self.provider);
        let change = self.http.call(
            "PATCH",
            &path,
            Some("\"1\""),
            json!({"secret":Uuid::new_v4().to_string()}),
        );
        let probe = async {
            let call = self.server.next("GET").await;
            let auth = call.auth_digest;
            call.reply(404, Value::Null);
            auth
        };
        let ((status, _), auth) = tokio::join!(change, probe);
        assert_eq!(status, 200);
        auth
    }
}

async fn job_row(t: &Trial, id: &str) -> sqlx::sqlite::SqliteRow {
    sqlx::query(
        "SELECT j.status,j.control,j.error_code,j.error_message,j.finished_at_ms,j.attempts,
                f.provider_version,a.phase,a.failure_code,a.failure_preview,a.attempt_no
         FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
         JOIN tts_factory_attempts a ON a.job_id=j.id AND a.current=1
         WHERE j.id=?",
    )
    .bind(id)
    .fetch_one(&t.f.w.pool)
    .await
    .unwrap()
}

fn engine_error(mut task: Value) -> Value {
    task["status"] = json!("failed");
    task["phase"] = json!("failed");
    task["progress"] = json!({"percent":70,"approved":1,"total":2,"attempts":5});
    task["error"] = json!({"code":"engine_error","issues":[],"quality":null,"reuse_until_ms":null});
    task
}

#[tokio::test]
async fn paused_settled_failure_resumes_locally_without_blocking_batch_after_rotation() {
    let mut t = Trial::new().await;
    let a = t.add().await;
    let b = t.add().await;
    t.sql(
        "INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'unit',owner_id,book_id,'测试',1 FROM tts_jobs LIMIT 1;
           UPDATE tts_jobs SET batch_id='unit',batch_ordinal=queue_rank",
    )
    .await;
    let (call, h) = t.run(&a, "POST").await;
    let old_auth = call.auth_digest;
    let queued = call.queued();
    call.reply(202, queued.clone());
    h.await.unwrap();
    assert_eq!(
        t.http
            .call("POST", "/batches/unit/pause", None, Value::Null)
            .await
            .0,
        200
    );
    assert_eq!(t.f.status(&a).await, "paused");
    assert_eq!(t.f.status(&b).await, "paused");
    assert_eq!(t.attempt(&a).await.get::<&str, _>("phase"), "poll");
    assert_eq!(t.attempt(&b).await.get::<&str, _>("phase"), "pending");

    // A read-only GET settles A as a terminal failure while the batch is paused.
    let (lookup, h) = t.run(&a, "GET").await;
    assert_eq!(lookup.id, queued["task_id"]);
    lookup.reply(200, engine_error(queued.clone()));
    h.await.unwrap();
    let before = job_row(&t, &a).await;
    assert_eq!(before.get::<&str, _>("status"), "paused");
    assert_eq!(before.get::<&str, _>("phase"), "retired");
    assert_eq!(before.get::<&str, _>("error_code"), "FACTORY_UNAVAILABLE");
    assert_eq!(before.get::<&str, _>("failure_code"), "FACTORY_UNAVAILABLE");
    assert!(before.get::<Option<String>, _>("error_message").is_some());
    assert!(before.get::<Option<String>, _>("failure_preview").is_some());
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);

    // A same-origin rotation preserves only the live pending job B.
    let auth = t.rotate_secret(old_auth).await;
    let provider_version: i64 = sqlx::query_scalar("SELECT version FROM tts_providers WHERE id=?")
        .bind(&t.provider)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        before.get::<i64, _>("provider_version"),
        provider_version - 1
    );
    assert_eq!(
        job_row(&t, &b).await.get::<i64, _>("provider_version"),
        provider_version
    );
    let authorized = |id: String| {
        let pool = t.f.w.pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=?)",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert!(!authorized(a.clone()).await);
    assert!(authorized(b.clone()).await);

    // Cross-user and stale-round controls still fail without changing state.
    for (owner, source) in [
        ("other".to_string(), ControlSource::OwnerJob),
        (t.f.user.clone(), ControlSource::FactoryAttempt(2)),
    ] {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(control_job(&mut tx, &owner, &a, "resume", source)
            .await
            .is_err());
        tx.rollback().await.unwrap();
    }
    let unchanged = job_row(&t, &a).await;
    assert_eq!(unchanged.get::<&str, _>("status"), "paused");
    assert!(unchanged.get::<Option<i64>, _>("finished_at_ms").is_none());

    // Resuming the batch settles only A locally, with no network or new grant.
    assert_eq!(
        t.http
            .call("POST", "/batches/unit/resume", None, Value::Null)
            .await
            .0,
        200
    );
    t.server.empty();
    let after = job_row(&t, &a).await;
    assert_eq!(after.get::<&str, _>("status"), "failed");
    assert_eq!(after.get::<&str, _>("phase"), "retired");
    assert_eq!(after.get::<&str, _>("error_code"), "FACTORY_UNAVAILABLE");
    assert_eq!(after.get::<&str, _>("failure_code"), "FACTORY_UNAVAILABLE");
    assert_eq!(
        after.get::<Option<String>, _>("error_message"),
        before.get::<Option<String>, _>("error_message")
    );
    assert_eq!(
        after.get::<Option<String>, _>("failure_preview"),
        before.get::<Option<String>, _>("failure_preview")
    );
    assert_eq!(
        after.get::<i64, _>("attempts"),
        before.get::<i64, _>("attempts")
    );
    assert_eq!(
        after.get::<i64, _>("provider_version"),
        before.get::<i64, _>("provider_version")
    );
    assert_eq!(
        after.get::<i64, _>("attempt_no"),
        before.get::<i64, _>("attempt_no")
    );
    assert_eq!(after.get::<Option<&str>, _>("control"), None);
    assert!(after.get::<Option<i64>, _>("finished_at_ms").is_some());
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    assert_eq!(t.f.status(&b).await, "queued");

    // B continues on the rotated credential; A never calls the source again.
    let (call, h) = t.run(&b, "POST").await;
    assert_eq!(call.auth_digest, auth);
    let b_task = call.queued();
    call.reply(202, b_task.clone());
    h.await.unwrap();
    assert_eq!(t.attempt(&b).await.get::<&str, _>("phase"), "poll");
    assert_eq!(t.f.status(&a).await, "failed");
    t.server.empty();

    // Cancellation keeps the failure non-resurrectable and does not duplicate cleanup.
    t.f.control(&a, "cancel").await;
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(
        control_job(&mut tx, &t.f.user, &a, "resume", ControlSource::OwnerJob)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(t.f.status(&a).await, "canceled");

    // A late success for the retired task is deleted, never published.
    let late = ready(queued);
    let worker = t.f.w.clone();
    let cleanup = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
    let check = t.server.next("GET").await;
    let task_id = check.id.clone();
    assert_eq!(task_id, late["task_id"]);
    check.reply(200, late);
    let delete = t.server.next("DELETE").await;
    assert_eq!(delete.id, task_id);
    delete.reply(204, Value::Null);
    cleanup.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.f.status(&a).await, "canceled");

    t.f.control(&b, "cancel").await;
    t.drain(&b_task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn paused_conflict_and_rejected_failures_resume_locally_after_rotation() {
    for case in ["conflict", "rejected"] {
        let mut t = Trial::new().await;
        let id = t.add().await;
        let (old_auth, task) = if case == "conflict" {
            let (call, h) = t.run(&id, "POST").await;
            let old_auth = call.auth_digest;
            let task = call.queued();
            call.reply(202, task.clone());
            h.await.unwrap();
            t.f.control(&id, "pause").await;
            let (lookup, h) = t.run(&id, "GET").await;
            assert_eq!(lookup.id, task["task_id"]);
            lookup.reply(409, json!({"code":"id_conflict"}));
            h.await.unwrap();
            let a = t.attempt(&id).await;
            assert_eq!(a.get::<&str, _>("status"), "paused");
            assert_eq!(a.get::<&str, _>("phase"), "conflict");
            assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_CONFLICT");
            (old_auth, task)
        } else {
            for _ in 0..4 {
                let task = t.refused(&id, 429, "queue_full").await;
                t.missing(&id, &task).await;
            }
            let (call, h) = t.run(&id, "POST").await;
            let old_auth = call.auth_digest;
            let task = call.queued();
            t.f.control(&id, "pause").await;
            call.reply(429, json!({"code":"queue_full"}));
            h.await.unwrap();
            let a = t.attempt(&id).await;
            assert_eq!(a.get::<&str, _>("status"), "paused");
            assert_eq!(a.get::<&str, _>("phase"), "rejected");
            assert_eq!(a.get::<&str, _>("error_code"), "FACTORY_UNAVAILABLE");
            assert_eq!(a.get::<i64, _>("attempts"), 5);
            (old_auth, task)
        };
        let _ = task;
        let before = job_row(&t, &id).await;
        let _ = t.rotate_secret(old_auth).await;
        let authorized: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=?)",
        )
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
        assert!(!authorized, "{case}");

        t.f.control(&id, "resume").await;
        t.server.empty();
        let after = job_row(&t, &id).await;
        assert_eq!(after.get::<&str, _>("status"), "failed", "{case}");
        assert_eq!(
            after.get::<&str, _>("phase"),
            before.get::<&str, _>("phase"),
            "{case}"
        );
        assert_eq!(
            after.get::<&str, _>("error_code"),
            before.get::<&str, _>("error_code"),
            "{case}"
        );
        assert_eq!(
            after.get::<&str, _>("failure_code"),
            before.get::<&str, _>("failure_code"),
            "{case}"
        );
        assert_eq!(
            after.get::<Option<String>, _>("failure_preview"),
            before.get::<Option<String>, _>("failure_preview"),
            "{case}"
        );
        assert_eq!(
            after.get::<i64, _>("provider_version"),
            before.get::<i64, _>("provider_version"),
            "{case}"
        );
        assert!(after.get::<Option<i64>, _>("finished_at_ms").is_some());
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
        let unchanged = job_row(&t, &id).await;
        assert_eq!(unchanged.get::<&str, _>("status"), "failed");
        assert_eq!(
            unchanged.get::<i64, _>("attempt_no"),
            before.get::<i64, _>("attempt_no")
        );
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        t.server.empty();
    }
}

#[tokio::test]
async fn revoked_paused_factory_job_cannot_resume_or_send_after_reauthorizing_account() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    t.f.control(&id, "pause").await;
    assert_eq!(t.f.status(&id).await, "paused");
    t.sql("UPDATE users SET active=0").await;
    assert_eq!(t.f.status(&id).await, "canceled");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "retired");
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    t.sql("UPDATE users SET active=1").await;
    let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(
        control_job(&mut tx, &t.f.user, &id, "resume", ControlSource::OwnerJob)
            .await
            .is_err()
    );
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
    assert_eq!(t.f.status(&id).await, "canceled");
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.drain(&task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn pending_delete_blocks_retarget_but_allows_rotation_and_suppresses_wrong_identity() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let mut task = t.submit(&id).await;
    let path = format!("/admin/tts/providers/{}", t.provider);
    let mut other = Mock::start().await;
    for step in 0..2 {
        if step == 1 {
            t.f.control(&id, "cancel").await;
        }
        for patch in [
            json!({"base_url":other.url,"secret":Uuid::new_v4().to_string()}),
            json!({"settings":{"use_custom_ca":true},"secret":Uuid::new_v4().to_string()}),
        ] {
            assert_eq!(
                t.http.call("PATCH", &path, Some("\"1\""), patch).await.0,
                409
            );
        }
        assert_eq!(
            t.http
                .call("DELETE", &path, Some("\"1\""), Value::Null)
                .await
                .0,
            409
        );
    }
    other.empty();
    let mut http = t.http;
    let rotate = tokio::spawn(async move {
        http.call(
            "PATCH",
            &path,
            Some("\"1\""),
            json!({"secret":Uuid::new_v4().to_string()}),
        )
        .await
        .0
    });
    let probe = t.server.next("GET").await;
    assert_ne!(probe.id, task["task_id"]);
    probe.reply(404, Value::Null);
    assert_eq!(rotate.await.unwrap(), 200);
    let w = t.f.w.clone();
    let cleanup = tokio::spawn(async move { w.factory_cleanup().await.unwrap() });
    let call = t.server.next("GET").await;
    assert_eq!(call.id, task["task_id"]);
    task["request_sha256"] = json!("1".repeat(64));
    call.reply(200, task);
    cleanup.await.unwrap();
    t.server.empty();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_factory_deletions")
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn same_target_rotation_preserves_inflight_attempt_and_recovers_with_new_credential() {
    // Rotation during target/CA validation before the first POST: the stale
    // snapshot must not POST, fail or schedule cleanup.
    let mut t = Trial::new().await;
    let id = t.add().await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.boundary_gate = Some(gate.clone());
    gate.arm();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("boundary reached");
    let auth = t.rotate_secret_current().await;
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "pending");
    assert_eq!(a.get::<i64, _>("attempts"), 0);
    assert!(a.get::<Option<&str>, _>("expected_sha256").is_none());
    assert!(a.get::<Option<&str>, _>("request_sha256").is_none());
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let (post, h) = t.run(&id, "POST").await;
    assert_eq!(post.auth_digest, auth);
    let task = post.queued();
    post.reply(202, task.clone());
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    t.f.control(&id, "cancel").await;
    let ready_task = ready(task);
    t.drain(&ready_task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // An accepted POST whose reply arrives after rotation is discarded before
    // any verdict; the new credential reconciles the same task with GET.
    let mut t = Trial::new().await;
    let id = t.add().await;
    let (post, h) = t.run(&id, "POST").await;
    let old_auth = post.auth_digest;
    let queued = post.queued();
    let auth = t.rotate_secret_current().await;
    assert_ne!(auth, old_auth);
    post.reply(202, queued.clone());
    h.await.unwrap();
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "uncertain");
    assert!(a.get::<Option<&str>, _>("request_sha256").is_none());
    assert_eq!(
        a.get::<Option<&str>, _>("expected_sha256"),
        queued["request_sha256"].as_str()
    );
    assert_eq!(a.get::<i64, _>("attempts"), 1);
    assert_eq!(a.get::<i64, _>("failures"), 0);
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let (lookup, h) = t.run(&id, "GET").await;
    assert_eq!(lookup.auth_digest, auth);
    assert_eq!(lookup.id, queued["task_id"].as_str().unwrap());
    lookup.reply(200, queued.clone());
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    let ready_task = ready(queued.clone());
    t.poll(&id, 200, ready_task.clone()).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.f.control(&id, "cancel").await;
    t.drain(&ready_task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // A poll reply (including a late 401 from the old credential) preserves
    // the confirmed task hash, removes no records and resumes with the new
    // credential.
    for status in [200u16, 401] {
        let mut t = Trial::new().await;
        let id = t.add().await;
        let task = t.submit(&id).await;
        let (lookup, h) = t.run(&id, "GET").await;
        let old_auth = lookup.auth_digest;
        let auth = t.rotate_secret_current().await;
        assert_ne!(auth, old_auth);
        if status == 200 {
            let mut running = task.clone();
            running["status"] = json!("running");
            running["phase"] = json!("repairing");
            running["progress"]["percent"] = json!(55);
            lookup.reply(200, running);
        } else {
            lookup.reply(401, json!({"code":"unauthorized"}));
        }
        h.await.unwrap();
        t.server.empty();
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("status"), "retry_wait", "{status}");
        assert_eq!(a.get::<&str, _>("phase"), "poll", "{status}");
        assert_eq!(
            a.get::<Option<&str>, _>("request_sha256"),
            task["request_sha256"].as_str(),
            "{status}"
        );
        assert_eq!(a.get::<i64, _>("failures"), 0, "{status}");
        assert!(
            a.get::<Option<&str>, _>("failure_code").is_none(),
            "{status}"
        );
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        let (next, h) = t.run(&id, "GET").await;
        assert_eq!(next.auth_digest, auth, "{status}");
        assert_eq!(next.id, task["task_id"].as_str().unwrap());
        let ready_task = ready(task.clone());
        next.reply(200, ready_task.clone());
        h.await.unwrap();
        assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
        t.f.control(&id, "cancel").await;
        t.drain(&ready_task).await;
        assert_eq!(t.count("tts_factory_deletions").await, 0);
    }
}

#[tokio::test]
async fn same_target_rotation_preserves_reusable_parent_and_cleanup_outbox() {
    // A reusable parent stays authorized across rotation and a retry uploads
    // with the new credential and the same frozen parent identity.
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    let failed = mock::blocked(task.clone());
    t.poll(&id, 200, failed).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "reusable");
    let auth = t.rotate_secret_current().await;
    let authorized: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_factory_authorized WHERE job_id=?)")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert!(authorized);
    t.retry(&id, 1).await;
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<i64, _>("attempt_no"), 2);
    assert_eq!(a.get::<&str, _>("phase"), "pending");
    assert_eq!(
        a.get::<Option<&str>, _>("retry_of"),
        task["task_id"].as_str()
    );
    let (call, h) = t.run(&id, "POST").await;
    assert_eq!(call.auth_digest, auth);
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["retry_of"],
        json!(task["task_id"])
    );
    let child = call.queued();
    call.reply(202, child);
    h.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.server.empty();

    // A pending cleanup request that used the previous secret keeps its
    // outbox row without backoff penalty, then deletes with the new one.
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    t.f.control(&id, "cancel").await;
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    let worker = t.f.w.clone();
    let h = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
    let check = t.server.next("GET").await;
    assert_eq!(check.id, task["task_id"].as_str().unwrap());
    let old_auth = check.auth_digest;
    let auth = t.rotate_secret_current().await;
    assert_ne!(auth, old_auth);
    check.reply(401, json!({"code":"unauthorized"}));
    h.await.unwrap();
    t.server.empty();
    assert_eq!(
        t.count("tts_factory_deletions WHERE failures=0 AND due_ms=0")
            .await,
        1
    );
    let worker = t.f.w.clone();
    let h = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
    let check = t.server.next("GET").await;
    assert_eq!(check.auth_digest, auth);
    check.reply(200, task.clone());
    let delete = t.server.next("DELETE").await;
    assert_eq!(delete.auth_digest, auth);
    delete.reply(204, Value::Null);
    h.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn expired_or_rejected_reuse_and_history_cleanup() {
    let mut t = Trial::new().await;
    for reject in [false, true] {
        let id = t.add().await;
        let failed = blocked(t.submit(&id).await);
        t.poll(&id, 200, failed.clone()).await;
        if reject {
            t.retry(&id, 1).await;
            let (call, h) = t.run(&id, "POST").await;
            call.reply(409, json!({"code":"retry_unavailable"}));
            h.await.unwrap();
            assert_eq!(t.count("tts_factory_deletions").await, 0);
            t.sql("UPDATE tts_jobs SET finished_at_ms=1 WHERE status='failed'")
                .await;
            t.f.w.cleanup().await.unwrap();
        } else {
            t.sql("UPDATE tts_factory_attempts SET reuse_until_ms=1,reclaim_after_ms=1")
                .await;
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
            t.f.w.recover().await.unwrap();
        }
        assert_eq!(t.count("tts_factory_deletions").await, 1);
        t.drain(&failed).await;
    }
}

#[tokio::test]
async fn restore_quarantines_ready_unknown_failed_and_cleanup_without_network() {
    let mut t = Trial::new().await;
    let ready_job = t.add().await;
    let success = ready(t.submit(&ready_job).await);
    t.poll(&ready_job, 200, success).await;
    let failed = t.add().await;
    let failure = blocked(t.submit(&failed).await);
    t.poll(&failed, 200, failure).await;
    let canceled = t.add().await;
    let discard = ready(t.submit(&canceled).await);
    t.poll(&canceled, 200, discard).await;
    t.f.control(&canceled, "cancel").await;
    let unknown = t.add().await;
    let (lost, h) = t.run(&unknown, "POST").await;
    h.abort();
    let _ = h.await;
    drop(lost);
    t.add().await;
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    let root = t.f._dir.path().join("backups");
    sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
        .bind(Uuid::new_v4().to_string())
        .bind(crate::auth::now_ms())
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    crate::backup::tick(&t.f.w.pool, &t.f.w.files, &root)
        .await
        .unwrap();
    let file: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE status='ready'")
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let state = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    crate::backup::restore(&root.join(file), state.path(), media.path())
        .await
        .unwrap();
    let mut worker = t.f.w.clone();
    worker.pool = db::open_checked(&state.path().join("app.sqlite"))
        .await
        .unwrap();
    worker.files = Arc::new(Files::open(media.path()).unwrap());
    worker.recover().await.unwrap();
    assert!(worker.claim().await.unwrap().is_none());
    let mut tx = worker.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(control_job(
        &mut tx,
        &t.f.user,
        &failed,
        "retry",
        ControlSource::FactoryAttempt(1)
    )
    .await
    .is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM tts_factory_attempts WHERE phase='restored'"
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap(),
        5
    );
    sqlx::query("DELETE FROM books")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_factory_deletions")
            .fetch_one(&worker.pool)
            .await
            .unwrap(),
        0
    );
    worker.factory_cleanup().await.unwrap();
    worker.health().await.unwrap();
    t.server.empty();
}

#[tokio::test]
async fn health_resumes_cosy_and_rechecks_audio_and_binding_before_post() {
    let mut t = Trial::new().await;
    t.model = sqlx::query_scalar(
        "SELECT id FROM tts_models WHERE provider_id=? AND model_key='cosyvoice3'",
    )
    .bind(&t.provider)
    .fetch_one(&t.f.w.pool)
    .await
    .unwrap();
    t.sql("UPDATE tts_providers SET health_status='offline' WHERE kind='factory';
      UPDATE tts_models SET default_options_json='{\"speed\":1.125,\"max_failed_char_percent\":0.0}' WHERE model_key='cosyvoice3'").await;
    let id = t.add().await;
    assert!(t.f.w.claim().await.unwrap().is_none());
    let w = t.f.w.clone();
    let h = tokio::spawn(async move { w.health().await.unwrap() });
    let call = t.server.next("GET").await;
    assert_ne!(call.id, t.attempt(&id).await.get::<&str, _>("task_id"));
    call.reply(404, Value::Null);
    h.await.unwrap();
    let (call, h) = t.run(&id, "POST").await;
    let spec = &call.upload.as_ref().unwrap()["spec"];
    assert_eq!(spec["model"], "cosyvoice3");
    assert_eq!(spec["max_failed_char_percent"], 0.0);
    let task = call.queued();
    call.reply(202, task.clone());
    h.await.unwrap();
    assert_eq!(
        t.attempt(&id).await.get::<&str, _>("request_sha256"),
        task["request_sha256"]
    );
    t.f.control(&id, "cancel").await;
    let second = t.add().await;
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.drain(&task).await;
    let path =
        t.f.w
            .files
            .resolve(&format!(
                "reference_voices/{}/{}.wav",
                t.f.user, t.reference
            ))
            .unwrap();
    let mut wav = std::fs::read(&path).unwrap();
    wav[44] ^= 1;
    std::fs::write(path, wav).unwrap();
    t.f.run(&second).await;
    assert_eq!(t.f.status(&second).await, "failed");
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();
}

#[tokio::test]
async fn stale_target_and_cancel_recovery_never_expose_an_old_key() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let task = t.submit(&id).await;
    sqlx::query(
        "UPDATE tts_jobs SET status='running',control='cancel',lease_expires_at_ms=0 WHERE id=?",
    )
    .bind(&id)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    t.f.w.recover().await.unwrap();
    assert_eq!(t.f.status(&id).await, "canceled");
    let mut other = Mock::start().await;
    sqlx::query("UPDATE tts_providers SET base_url=? WHERE kind='factory'")
        .bind(&other.url)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    t.f.w.factory_cleanup().await.unwrap();
    other.empty();
    assert_eq!(t.count("tts_factory_deletions").await, 1);
    sqlx::query("UPDATE tts_providers SET base_url=? WHERE kind='factory'")
        .bind(&t.server.url)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    t.sql("UPDATE tts_factory_deletions SET due_ms=0,ca_sha256='changed'")
        .await;
    t.f.w.factory_cleanup().await.unwrap();
    t.server.empty();
    t.sql("UPDATE tts_factory_deletions SET due_ms=0,ca_sha256=''")
        .await;
    t.drain(&task).await;
}

#[tokio::test]
async fn invalid_input_limits_are_per_part_before_queue_write() {
    let t = Trial::new().await;
    // Each individual mark and the revision are valid. Only the serialized
    // JSON crosses the per-part byte limit.
    let n = 55_000;
    let section = t.f.section(&"甲".repeat(n)).await;
    let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let readings = (0..n)
        .map(|start_char| Reading {
            start_char,
            end_char: start_char + 1,
            spoken: "甲".repeat(90),
            phonetic: None,
        })
        .collect();
    let selection = factory::Selection {
        revision_id: &revision,
        model_id: &t.model,
        reference_id: &t.reference,
        reference_version: 1,
        readings,
        breaks: vec![],
        options: serde_json::json!({}),
    };
    assert!(factory::admit(
        &mut tx,
        &t.f.w.files,
        "127.0.0.1",
        &t.f.user,
        &section,
        selection
    )
    .await
    .is_err());
    tx.commit().await.unwrap();
    assert_eq!(t.count("tts_factory_jobs").await, 0);
    assert_eq!(t.count("tts_jobs").await, 0);
}

#[tokio::test]
async fn target_read_boundary_rechecks_lease_and_cancel_before_post_and_get() {
    for cancel in [false, true] {
        let mut t = Trial::new().await;
        let id = t.add().await;
        let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
        t.f.w.boundary_gate = Some(gate.clone());
        gate.arm();
        sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
            .bind(&id)
            .execute(&t.f.w.pool)
            .await
            .unwrap();
        let worker = t.f.w.clone();
        assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
        let job = id.clone();
        let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
        tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
            .await
            .expect("target boundary reached");
        t.server.empty();
        if cancel {
            t.f.control(&id, "cancel").await;
            assert_eq!(t.f.status(&id).await, "canceled");
        } else {
            t.sql("UPDATE tts_jobs SET lease_expires_at_ms=0").await;
        }
        gate.release();
        handle.await.unwrap();
        t.server.empty();
        let attempt = t.attempt(&id).await;
        assert_eq!(attempt.get::<i64, _>("dispatch"), 0);
        if cancel {
            assert_eq!(attempt.get::<&str, _>("phase"), "retired");
            assert_eq!(t.count("tts_factory_deletions").await, 0);
        } else {
            assert_eq!(attempt.get::<&str, _>("phase"), "pending");
            assert_eq!(t.f.status(&id).await, "running");
            t.f.w.recover().await.unwrap();
            assert_eq!(t.f.status(&id).await, "queued");
        }
    }

    // A read-only reconciliation GET must also be withheld when the lease
    // expires during target/CA preparation.
    let mut t = Trial::new().await;
    let (id, _parent) = t.child().await;
    let late = t.lost_upload(&id).await;
    let _ = late;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "resend");
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.boundary_gate = Some(gate.clone());
    gate.arm();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("target boundary reached");
    t.server.empty();
    t.sql("UPDATE tts_jobs SET lease_expires_at_ms=0").await;
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "resend");
}
