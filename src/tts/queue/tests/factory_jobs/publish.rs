use super::super::fixes::Http;
use super::mock;
use super::{synthetic, Trial};
use crate::tts::queue::{control_job, ControlSource};
use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::Row;

impl Trial {
    async fn create_factory_job(
        &mut self,
        section: &str,
        options: Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let revision: String =
            sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
                .bind(section)
                .fetch_one(&self.f.w.pool)
                .await
                .unwrap();
        self.http
            .call_key(
                "POST",
                &format!("/sections/{section}/generate"),
                key,
                &[],
                json!({
                    "model_id": self.model,
                    "reference_voice_id": self.reference,
                    "revision_id": revision,
                    "options": options,
                    "readings": synthetic::readings(),
                    "breaks": synthetic::breaks(),
                }),
            )
            .await
    }

    /// 用真实后台任务走完 POST 提交、排队进度和成品就绪流程。
    async fn deliver(
        &mut self,
        id: &str,
        warnings: bool,
    ) -> (Value, synthetic::Documents, Vec<u8>) {
        let (call, handle) = self.run(id, "POST").await;
        let upload = call.upload.clone().unwrap();
        let queued = call.queued();
        call.reply(202, queued.clone());
        handle.await.unwrap();
        let mp3 = synthetic::mp3(24_000);
        let text = upload["spec"]["text"].as_str().unwrap().to_owned();
        let (ready, docs) = synthetic::ready(queued.clone(), &upload, &text, &mp3, warnings);
        self.poll(id, 200, ready.clone()).await;
        (ready, docs, mp3)
    }

    async fn reply_ready_lookup(&mut self, task: &Value) {
        let call = self.server.next("GET").await;
        assert_eq!(call.part, None);
        assert_eq!(call.id, task["task_id"].as_str().unwrap());
        call.reply(200, task.clone());
    }

    async fn reply_resources(&mut self, task: &Value, mp3: &[u8], docs: &synthetic::Documents) {
        let rid = task["resource_id"].as_str().unwrap().to_owned();
        let audio = self.server.next("GET").await;
        assert_eq!(audio.part.as_deref(), Some("audio"));
        assert_eq!(audio.id, rid);
        audio.reply_bytes("audio/mpeg", mp3.to_vec());
        let timeline = self.server.next("GET").await;
        assert_eq!(timeline.part.as_deref(), Some("timeline"));
        assert_eq!(timeline.id, rid);
        timeline.reply_bytes("application/json", docs.timeline.as_bytes().to_vec());
        let quality = self.server.next("GET").await;
        assert_eq!(quality.part.as_deref(), Some("quality"));
        assert_eq!(quality.id, rid);
        quality.reply_bytes("application/json", docs.quality.as_bytes().to_vec());
    }

    async fn publish_ready(
        &mut self,
        id: &str,
        task: &Value,
        mp3: &[u8],
        docs: &synthetic::Documents,
    ) {
        sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
            .bind(id)
            .execute(&self.f.w.pool)
            .await
            .unwrap();
        let worker = self.f.w.clone();
        assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
        let job = id.to_owned();
        let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
        self.reply_ready_lookup(task).await;
        self.reply_resources(task, mp3, docs).await;
        handle.await.unwrap();
    }

    async fn publish_ready_with_auth(
        &mut self,
        id: &str,
        task: &Value,
        mp3: &[u8],
        docs: &synthetic::Documents,
        auth: [u8; 32],
    ) {
        sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
            .bind(id)
            .execute(&self.f.w.pool)
            .await
            .unwrap();
        let worker = self.f.w.clone();
        assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
        let job = id.to_owned();
        let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
        let lookup = self.server.next("GET").await;
        assert_eq!(lookup.part, None);
        assert_eq!(lookup.id, task["task_id"].as_str().unwrap());
        assert_eq!(lookup.auth_digest, auth);
        lookup.reply(200, task.clone());
        let rid = task["resource_id"].as_str().unwrap();
        let audio = self.server.next("GET").await;
        assert_eq!(audio.part.as_deref(), Some("audio"));
        assert_eq!(audio.id, rid);
        assert_eq!(audio.auth_digest, auth);
        audio.reply_bytes("audio/mpeg", mp3.to_vec());
        let timeline = self.server.next("GET").await;
        assert_eq!(timeline.part.as_deref(), Some("timeline"));
        assert_eq!(timeline.id, rid);
        assert_eq!(timeline.auth_digest, auth);
        timeline.reply_bytes("application/json", docs.timeline.as_bytes().to_vec());
        let quality = self.server.next("GET").await;
        assert_eq!(quality.part.as_deref(), Some("quality"));
        assert_eq!(quality.id, rid);
        assert_eq!(quality.auth_digest, auth);
        quality.reply_bytes("application/json", docs.quality.as_bytes().to_vec());
        handle.await.unwrap();
    }

    async fn cleanup_as(&mut self, task: &Value, auth: [u8; 32]) {
        let worker = self.f.w.clone();
        let handle = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
        let check = self.server.next("GET").await;
        assert_eq!(check.id, task["task_id"].as_str().unwrap());
        assert_eq!(check.auth_digest, auth);
        check.reply(200, task.clone());
        let delete = self.server.next("DELETE").await;
        assert_eq!(delete.id, task["task_id"].as_str().unwrap());
        assert_eq!(delete.auth_digest, auth);
        delete.reply(204, Value::Null);
        handle.await.unwrap();
    }

    async fn deliver_audio(
        &mut self,
        id: &str,
        mp3: &[u8],
        warnings: bool,
        samples: Option<u64>,
    ) -> (Value, synthetic::Documents) {
        let (call, handle) = self.run(id, "POST").await;
        let upload = call.upload.clone().unwrap();
        let queued = call.queued();
        call.reply(202, queued.clone());
        handle.await.unwrap();
        let text = upload["spec"]["text"].as_str().unwrap().to_owned();
        let (ready, docs) = match samples {
            Some(samples) => {
                synthetic::ready_for_samples(queued, &upload, &text, mp3, warnings, samples)
            }
            None => synthetic::ready(queued, &upload, &text, mp3, warnings),
        };
        self.poll(id, 200, ready.clone()).await;
        (ready, docs)
    }
}

#[tokio::test]
async fn factory_publication_end_to_end_and_quality_views() {
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let (status, job) = t
        .create_factory_job(&section, json!({}), "factory-e2e-1")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    assert_eq!(job["options"], json!({"speed":1.0}));
    let task_key = t
        .attempt(job["id"].as_str().unwrap())
        .await
        .get::<String, _>("task_id");
    for hidden in ["readings", "breaks", "测试逐字稿", task_key.as_str()] {
        assert!(!job.to_string().contains(hidden), "{hidden}");
    }
    let id = job["id"].as_str().unwrap().to_owned();
    let (ready, docs, mp3) = t.deliver(&id, true).await;
    assert_eq!(t.f.status(&id).await, "retry_wait");
    let attempt = t.attempt(&id).await;
    assert_eq!(attempt.get::<&str, _>("phase"), "ready");
    assert_eq!(t.count("audio_renditions").await, 0);
    // The ready remote result releases the source and is claimable.
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    let rendition: String =
        sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    assert_eq!(t.count("tts_quality").await, 0);
    assert_eq!(t.count("tts_auto_jobs").await, 0);
    let row = sqlx::query(
        "SELECT timeline_json,quality_json,verdict,warning_count,revision_id,task_id
         FROM tts_factory_reports WHERE rendition_id=?",
    )
    .bind(&rendition)
    .fetch_one(&t.f.w.pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("timeline_json"), docs.timeline);
    assert_eq!(row.get::<String, _>("quality_json"), docs.quality);
    assert_eq!(row.get::<&str, _>("verdict"), "passed_with_warnings");
    assert_eq!(row.get::<i64, _>("warning_count"), 1);
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(row.get::<&str, _>("revision_id"), revision);
    let alignment: (String, String, bool) = sqlx::query_as(
        "SELECT status,granularity,artifacts_ready FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&rendition)
    .fetch_one(&t.f.w.pool)
    .await
    .unwrap();
    assert_eq!(alignment, ("done".into(), "chunk".into(), true));
    // No remote DELETE before the local commit; cleanup runs afterwards.
    t.server.empty();
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 1);

    let (status, headers, bytes) = t
        .http
        .raw_get(&format!("/audio/{rendition}/file"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["etag"], format!("\"{rendition}\""));
    assert_eq!(bytes, mp3);
    let (status, partial, bytes) = t
        .http
        .raw_get(
            &format!("/audio/{rendition}/file"),
            &[("range", "bytes=0-99")],
        )
        .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        partial["content-range"],
        format!("bytes 0-99/{}", mp3.len())
    );
    assert_eq!(bytes, mp3[..100]);
    let (status, _timings, bytes) = t
        .http
        .raw_get(
            &format!("/audio/{rendition}/timings?format=stored-chunks-v1"),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let timings: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(timings["quality"], "chunk");
    assert_eq!(timings["chunks"][1]["start_char"], 3);
    let (status, _, bytes) = t
        .http
        .raw_get(&format!("/audio/{rendition}/timings"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    let timings: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(timings["granularity"], "chunk");
    assert_eq!(timings["chunks"][0]["range"], json!([0, 3]));
    assert_eq!(timings["chunks"][0]["start"], 0.0);
    assert_eq!(timings["chunks"][0]["end"], 0.5);
    let (status, _, body) = t
        .http
        .raw_get(&format!("/audio/{rendition}/quality"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    let quality: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(quality["verdict"], "passed_with_warnings");
    assert_eq!(quality["summary"]["failed_chars"], 3);
    assert_eq!(quality["warning_count"], 1);
    assert_eq!(quality["offset_unit"], "unicode_codepoint");
    assert_eq!(quality["utf16_unit"], "utf16_code_unit");
    let (status, _, body) = t
        .http
        .raw_get(&format!("/audio/{rendition}/quality/warnings"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    let warnings: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(warnings["total"], 1);
    assert_eq!(warnings["items"][0]["start_char"], 0);
    assert_eq!(warnings["items"][0]["end_char"], 3);
    assert_eq!(warnings["items"][0]["start_utf16"], 0);
    assert_eq!(warnings["items"][0]["end_utf16"], 3);
    assert_eq!(warnings["items"][0]["start_ms"], 0);
    assert_eq!(warnings["items"][0]["end_ms"], 500);
    assert_eq!(warnings["items"][0]["reasons"], json!(["pace"]));
    let (status, _, body) = t
        .http
        .raw_get(&format!("/audio/{rendition}/reports/quality"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, docs.quality.as_bytes());
    let (status, _, body) = t
        .http
        .raw_get(&format!("/audio/{rendition}/reports/timeline"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, docs.timeline.as_bytes());
    // Large warning sets paginate by ordinal without loading the raw report.
    let item = warnings["items"][0].clone();
    let mut page = Vec::new();
    for ordinal in 0..3 {
        let mut entry = item.clone();
        entry["ordinal"] = json!(ordinal);
        page.push(entry);
    }
    sqlx::query(
        "UPDATE tts_factory_reports SET warnings_json=?,warning_count=3 WHERE rendition_id=?",
    )
    .bind(Value::Array(page).to_string())
    .bind(&rendition)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    let (status, _, body) = t
        .http
        .raw_get(&format!("/audio/{rendition}/quality/warnings?limit=2"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    let page: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page["total"], 3);
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(page["next_after"], 1);
    let (status, _, body) = t
        .http
        .raw_get(
            &format!("/audio/{rendition}/quality/warnings?after=1&limit=2"),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["ordinal"], 2);
    assert_eq!(page["next_after"], Value::Null);
    let (status, _, body) = t
        .http
        .raw_get(&format!("/audio/{rendition}/alignment"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    let alignment: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(alignment["status"], "done");
    assert_eq!(alignment["granularity"], "chunk");
    // Factory timelines cannot be re-recognized.
    let (status, _) = t
        .http
        .call(
            "POST",
            &format!("/audio/{rendition}/alignment"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(t.count("tts_jobs WHERE check_source IS NOT NULL").await, 0);
}

#[tokio::test]
async fn factory_publication_rules_and_cross_user_access() {
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    // Public-preset and private-voice rules: another account's voice is 404.
    let (status, job) = t
        .create_factory_job(&section, json!({}), "factory-e2e-2")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (ready, docs, mp3) = t.deliver(&id, false).await;
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    t.drain(&ready).await;
    let rendition: String =
        sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let (_, audio) = t
        .http
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            None,
            Value::Null,
        )
        .await;
    let item = audio["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == rendition.as_str())
        .unwrap();
    assert_eq!(item["quality_verdict"], "passed");
    assert_eq!(item["warning_count"], 0);
    assert_eq!(item["quality_summary"]["total_chars"], 4);
    let (_, job_view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(job_view["status"], "completed");
    assert_eq!(job_view["attempt_no"], 1);
    assert_eq!(job_view["percent"], 100);
    assert_eq!(job_view["warning_count"], 0);
    assert_eq!(job_view["quality_verdict"], "passed");

    // A second account receives opaque 404s for both media and reports.
    let (status, _) = t
        .http
        .call(
            "POST",
            "/admin/users",
            None,
            json!({"username":"other","display_name":"其他","password":"synthetic-other-password","role":"user"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    sqlx::query("UPDATE users SET must_change_password=0 WHERE username='other'")
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let mut other_http = Http::with_http_hosts(&t.f, "127.0.0.1").await;
    other_http
        .login_as("other", "synthetic-other-password")
        .await;
    for path in [
        format!("/audio/{rendition}/file"),
        format!("/audio/{rendition}/quality"),
        format!("/audio/{rendition}/quality/warnings"),
        format!("/audio/{rendition}/reports/quality"),
    ] {
        let (status, _, _) = other_http.raw_get(&path, &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    // The second account's own book/chapter/section using the first account's
    // private voice must reach the voice ownership check and return 404.
    let other_id: String = sqlx::query_scalar("SELECT id FROM users WHERE username='other'")
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let other_book = uuid::Uuid::new_v4().to_string();
    let other_chapter = uuid::Uuid::new_v4().to_string();
    let other_section = uuid::Uuid::new_v4().to_string();
    let other_revision = uuid::Uuid::new_v4().to_string();
    let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,?,'其他用户的书',1,1)")
        .bind(&other_book)
        .bind(&other_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,'其他章',0,1,1)")
        .bind(&other_chapter)
        .bind(&other_book)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,?,0,'其他节',?,1,1)")
        .bind(&other_section)
        .bind(&other_chapter)
        .bind(&other_revision)
        .execute(&mut *tx)
        .await
        .unwrap();
    use sha2::Digest as _;
    sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES(?,?,1,?,?,?,'paste',?,1)")
        .bind(&other_revision)
        .bind(&other_section)
        .bind(synthetic::TEXT)
        .bind(synthetic::TEXT.chars().count() as i64)
        .bind(format!("{:x}", sha2::Sha256::digest(synthetic::TEXT.as_bytes())))
        .bind(&other_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let jobs_before = t.count("tts_jobs").await;
    let (status, error) = other_http
        .call_key(
            "POST",
            &format!("/sections/{other_section}/generate"),
            "foreign-voice-own-section",
            &[],
            json!({
                "model_id": t.model,
                "reference_voice_id": t.reference,
                "revision_id": other_revision,
                "readings": synthetic::readings(),
                "breaks": synthetic::breaks(),
            }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(error["error"]["code"], "REFERENCE_VOICE_NOT_FOUND");
    assert_eq!(t.count("tts_jobs").await, jobs_before);
}

#[tokio::test]
async fn factory_batch_preview_submit_cancel_and_validation() {
    let mut t = Trial::new().await;
    let first = t.f.section(synthetic::TEXT).await;
    let second = t.f.section(synthetic::TEXT).await;
    let book = t.f.book.clone();
    let input = json!({
        "scope":{"kind":"book"},
        "skip_existing":true,
        "model_id":t.model,
        "reference_voice_id":t.reference,
        "options":{"speed":1.1,"max_failed_char_percent":5.0},
    });
    let (status, preview) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch/preview"),
            "batch-preview-key",
            &[],
            input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["will_queue"], 2);
    assert_eq!(preview["total_chars"], 8);
    assert_eq!(preview["already_queued"], 0);
    assert_eq!(preview["eta_seconds"], Value::Null);
    // Invalid options and planner/quality grants are rejected for Factory.
    let mut bad = input.clone();
    bad["options"] = json!({"speed":2.0});
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch/preview"),
            "batch-preview-bad",
            &[],
            bad,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch"),
            "batch-planner",
            &[("x-tts-planner", "vs-zh-v1")],
            input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, submitted) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch"),
            "batch-submit-key",
            &[],
            input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{submitted}");
    assert_eq!(submitted["queued"], 2);
    let batch = submitted["batch_id"].as_str().unwrap().to_owned();
    let (status, replay) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch"),
            "batch-submit-key",
            &[],
            input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replay, submitted);
    let jobs: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT j.id,j.section_id,j.options_json FROM tts_jobs j
         WHERE j.batch_id=? ORDER BY j.batch_ordinal",
    )
    .bind(&batch)
    .fetch_all(&t.f.w.pool)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(
        jobs.iter().map(|(_, s, _)| s.as_str()).collect::<Vec<_>>(),
        vec![first.as_str(), second.as_str()]
    );
    for (_, _, options) in &jobs {
        let value: Value = serde_json::from_str(options).unwrap();
        assert_eq!(value, json!({"speed":1.1,"max_failed_char_percent":5.0}));
    }
    let (status, view) = t
        .http
        .call_key("GET", "/queue", "queue-view", &[], Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let member = view["active"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == jobs[0].0.as_str())
        .unwrap();
    assert_eq!(member["attempt_no"], 1);
    assert_eq!(member["percent"], 0);
    assert_eq!(member["phase"], "pending");
    assert_eq!(member["holds_slot"], false);
    assert_eq!(member["unconfirmed"], false);
    assert_eq!(member["needs_disposal"], false);
    assert!(!member.to_string().contains("readings"));
    assert!(!member.to_string().contains("breaks"));
    assert!(!member.to_string().contains("测试逐字稿"));
    // Batch pause/resume/cancel reuse the existing controls.
    let (status, _) = t
        .http
        .call(
            "POST",
            &format!("/batches/{batch}/pause"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(t.f.status(&jobs[0].0).await, "paused");
    let (status, _) = t
        .http
        .call(
            "POST",
            &format!("/batches/{batch}/resume"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(t.f.status(&jobs[0].0).await, "queued");
    let (status, _) = t
        .http
        .call(
            "POST",
            &format!("/batches/{batch}/cancel"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(t.f.status(&jobs[0].0).await, "canceled");
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    // An invalid section makes preview fail before creating anything.
    let invalid = t.f.section("甲乙[丙").await;
    let invalid_revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&invalid)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let mut scoped = input;
    scoped["scope"] = json!({"kind":"sections","section_ids":[first, invalid]});
    let (status, body) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch/preview"),
            "batch-invalid-text",
            &[],
            scoped,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "FACTORY_SECTION_INVALID");
    assert_eq!(body["error"]["diagnostic"]["field"], "text");
    assert_eq!(body["error"]["diagnostic"]["kind"], "text_reserved_marker");
    assert_eq!(body["error"]["diagnostic"]["section_id"], invalid);
    assert_eq!(body["error"]["diagnostic"]["revision_id"], invalid_revision);
    assert_eq!(body["error"]["diagnostic"]["start_char"], 2);
    assert_eq!(body["error"]["diagnostic"]["end_char"], 3);
    assert!(!body.to_string().contains("甲乙"));
    assert_eq!(t.count("tts_batches").await, 1);
}

#[tokio::test]
async fn factory_clone_models_and_request_validation() {
    let mut t = Trial::new().await;
    sqlx::query("UPDATE tts_providers SET health_status='ok' WHERE id=?")
        .bind(&t.provider)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let bad = t.f.add_reference(4000, "", "坏参考").await;
    sqlx::query("UPDATE reference_voices SET transcript='',language='en' WHERE id=?")
        .bind(&bad)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let (status, list) = t
        .http
        .call("GET", "/tts/clone-models", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model_id"] == t.model.as_str())
        .unwrap();
    assert_eq!(item["provider_kind"], "factory");
    assert_eq!(item["requires_transcript"], true);
    assert_eq!(item["online"], true);
    assert_eq!(item["default_options"], json!({"speed": 1.0}));
    assert_eq!(item["model_key"], "qwen3-tts");
    assert_eq!(item["languages"], json!(["zh"]));
    assert!(item["incompatible_reference_ids"]
        .as_array()
        .unwrap()
        .contains(&json!(bad)));
    assert!(!item["incompatible_reference_ids"]
        .as_array()
        .unwrap()
        .contains(&json!(t.reference)));
    let schema = &item["option_schema"]["fields"];
    assert_eq!(schema[0]["key"], "speed");
    assert_eq!(schema[0]["min"], 0.8);
    assert_eq!(schema[0]["max"], 1.3);
    assert_eq!(schema[1]["key"], "max_failed_char_percent");
    assert_eq!(schema[1]["min"], 0.0);
    assert_eq!(schema[1]["max"], 100.0);
    assert!(schema[1]["default"].is_null());
    let text = list.to_string();
    for hidden in ["base_url", "secret", "token", "127.0.0.1", "测试逐字稿"] {
        assert!(!text.contains(hidden), "{hidden}");
    }

    let section = t.f.section(synthetic::TEXT).await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let path = format!("/sections/{section}/generate");
    let body = json!({
        "model_id":t.model,
        "reference_voice_id":t.reference,
        "revision_id":revision,
        "readings":synthetic::readings(),
        "breaks":synthetic::breaks(),
    });
    for headers in [
        vec![("x-tts-planner", "vs-zh-v1")],
        vec![("x-quality-external-stt-and-charges-consent", "1")],
        vec![("x-reference-version", "999")],
    ] {
        let (status, _) = t
            .http
            .call_key("POST", &path, "dispatch-invalid", &headers, body.clone())
            .await;
        assert!(
            status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::PRECONDITION_FAILED
        );
        assert_eq!(t.count("tts_jobs").await, 0);
    }
    for mutation in [
        json!({"options":{"speed":2.0}}),
        json!({"options":{"max_failed_char_percent":null}}),
        json!({"options":{"unknown":true}}),
        json!({"readings":[{"start_char":0,"end_char":0,"spoken":"甲"}]}),
        json!({"breaks":[{"end_char":0,"pause_ms":100}]}),
        json!({"readings":null}),
        json!({"breaks":null}),
        json!({"readings":[["甲"]]}),
        json!({"breaks":[[1,100]]}),
    ] {
        let mut bad_body = body.clone();
        bad_body
            .as_object_mut()
            .unwrap()
            .extend(mutation.as_object().unwrap().clone());
        let (status, response) = t
            .http
            .call_key("POST", &path, "dispatch-invalid-body", &[], bad_body)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{response}");
        assert_eq!(t.count("tts_jobs").await, 0);
    }
    let (status, job) = t
        .http
        .call_key(
            "POST",
            &path,
            "dispatch-ok-key",
            &[("x-reference-version", "1")],
            body.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let (status, replay) = t
        .http
        .call_key(
            "POST",
            &path,
            "dispatch-ok-key",
            &[("x-reference-version", "1")],
            body.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replay, job);
    let mut different = body.clone();
    different["readings"] = json!([]);
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &path,
            "dispatch-ok-key",
            &[("x-reference-version", "1")],
            different,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(t.count("tts_jobs").await, 1);
    // A public preset or book default cannot store a private voice.
    let (status, _) = t
        .http
        .call_key(
            "PUT",
            &format!("/books/{}/tts-defaults", t.f.book),
            "defaults-factory",
            &[],
            json!({"model_id":t.model,"reference_voice_id":t.reference}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn factory_retry_round_and_oversize_history_disposal() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let failed = mock::blocked(t.submit(&id).await);
    t.poll(&id, 200, failed.clone()).await;
    let (status, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["status"], "failed");
    assert_eq!(view["attempt_no"], 1);
    assert_eq!(view["reuse_until_ms"], failed["error"]["reuse_until_ms"]);
    assert_eq!(view["failure_preview"]["code"], "quality_blocked");
    assert_eq!(view["failure_preview"]["issues"][0]["start_char"], 3);
    assert_eq!(
        view["failure_preview"]["issues"].as_array().unwrap().len(),
        1
    );
    let path = format!("/jobs/{id}/retry");
    for body in [
        Value::Null,
        json!({}),
        json!({"attempt_no":2}),
        json!({"attempt_no":0}),
        json!({"attempt_no":1,"extra":true}),
        json!({"attempt_no":1.0}),
    ] {
        let (status, _) = t
            .http
            .call_key("POST", &path, "retry-wrong-round", &[], body)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(t.attempt(&id).await.get::<i64, _>("attempt_no"), 1);
    }
    for (i, raw) in [
        "",
        "[1]",
        "[]",
        "[null]",
        "true",
        r#"{"attempt_no":1,"attempt_no":1}"#,
        r#"{"attempt_no":1,"extra":true}"#,
        r#"{"attempt_no":1.0}"#,
        r#"{"attempt_no":"1"}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let (status, response) = t
            .http
            .call_raw_body("POST", &path, &format!("retry-shape-{i}"), &[], raw)
            .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{raw}: {response}"
        );
        assert_eq!(t.attempt(&id).await.get::<i64, _>("attempt_no"), 1);
    }
    let wav =
        t.f.w
            .files
            .resolve(&format!(
                "reference_voices/{}/{}.wav",
                t.f.user, t.reference
            ))
            .unwrap();
    let original = std::fs::read(&wav).unwrap();
    let mut damaged = original.clone();
    damaged[44] ^= 1;
    std::fs::write(&wav, damaged).unwrap();
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &path,
            "retry-damaged-wav",
            &[],
            json!({"attempt_no":1}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(t.attempt(&id).await.get::<i64, _>("attempt_no"), 1);
    assert_eq!(t.count("tts_factory_attempts").await, 1);
    std::fs::write(&wav, &original).unwrap();
    let (status, retried) = t
        .http
        .call_key("POST", &path, "retry-valid", &[], json!({"attempt_no":1}))
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["attempt_no"], 2);
    assert_eq!(retried["status"], "queued");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "pending");
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    t.server.empty();

    let mut t = Trial::new().await;
    let oversized = t.add().await;
    let task = t.submit(&oversized).await;
    let mut result = mock::ready(task.clone());
    result["result"]["parts"]["audio"]["bytes"] = json!((32u64 << 30) + 1);
    let result_wire = result.clone();
    t.poll(&oversized, 200, result).await;
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{oversized}"), None, Value::Null)
        .await;
    assert_eq!(view["error_code"], "FACTORY_OVERSIZE");
    assert_eq!(view["needs_disposal"], true);
    assert_eq!(view["holds_slot"], false);
    assert!(t.f.w.claim().await.unwrap().is_none());
    let old = crate::auth::now_ms() - 31 * 86_400_000;
    sqlx::query("UPDATE tts_jobs SET finished_at_ms=? WHERE id=?")
        .bind(old)
        .bind(&oversized)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    t.f.w.cleanup().await.unwrap();
    let (status, history) = t
        .http
        .call("GET", "/jobs/history?status=failed", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let row = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == oversized.as_str())
        .expect("oversized result remains visible after thirty days");
    assert_eq!(row["needs_disposal"], true);
    assert_eq!(row["error_code"], "FACTORY_OVERSIZE");
    let (_, filters) = t.http.call("GET", "/jobs/filters", None, Value::Null).await;
    assert_eq!(filters["counts"]["failed"], 1);
    // Explicit cancel of the oversize result schedules and completes cleanup.
    let (status, canceled) = t
        .http
        .call(
            "POST",
            &format!("/jobs/{oversized}/cancel"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.drain(&result_wire).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_full_retry_restarts_failed_job_with_new_task_and_no_parent() {
    let mut t = Trial::new().await;
    let id = t.add().await;
    let old_task = t.submit(&id).await;
    let mut failed_task = old_task.clone();
    failed_task["status"] = json!("failed");
    failed_task["phase"] = json!("failed");
    failed_task["progress"] = json!({"percent":68,"approved":1,"total":2,"attempts":3});
    failed_task["error"] = json!({
        "code":"engine_error",
        "quality":null,
        "issues":[],
        "reuse_until_ms":null,
        "diagnostic":{"cause":"worker_exception","exception":"MemoryError","frames":["gpu.py main:251"]}
    });
    t.poll(&id, 200, failed_task).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("status"), "failed");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "retired");
    let rank: i64 = sqlx::query_scalar("SELECT queue_rank FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    for source in [ControlSource::Admin, ControlSource::Indirect] {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        assert!(control_job(&mut tx, &t.f.user, &id, "retry_full", source)
            .await
            .is_err());
    }
    let (status, retried) = t
        .http
        .call_key(
            "POST",
            &format!("/jobs/{id}/retry_full"),
            "factory-retry-full",
            &[],
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["status"], "queued");
    assert_eq!(retried["attempt_no"], 2);
    assert_eq!(retried["percent"], 0);
    assert_eq!(retried["chars_done"], 0);
    assert_eq!(retried["error_code"], Value::Null);
    assert_eq!(retried["error_message"], Value::Null);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT queue_rank FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap(),
        rank
    );
    let attempt = t.attempt(&id).await;
    assert_eq!(attempt.get::<i64, _>("attempt_no"), 2);
    assert_eq!(attempt.get::<&str, _>("phase"), "pending");
    assert_eq!(attempt.get::<Option<&str>, _>("retry_of"), None);
    assert_ne!(
        attempt.get::<String, _>("task_id"),
        old_task["task_id"].as_str().unwrap()
    );
    assert_eq!(
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT current FROM tts_factory_attempts WHERE task_id=?"
        )
        .bind(old_task["task_id"].as_str().unwrap())
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap(),
        Some(0)
    );
    let (call, handle) = t.run(&id, "POST").await;
    assert_ne!(call.id, old_task["task_id"].as_str().unwrap());
    let upload = call.upload.as_ref().unwrap();
    assert!(upload["spec"].get("retry_of").is_none() || upload["spec"]["retry_of"].is_null());
    let queued = call.queued();
    call.reply(202, queued);
    handle.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    t.server.empty();

    // A failed reusable round is retired with its remote cleanup scheduled;
    // the fresh round never reuses the parent task.
    let mut reusable = Trial::new().await;
    let id = reusable.add().await;
    let blocked = reusable.submit(&id).await;
    reusable.poll(&id, 200, mock::blocked(blocked)).await;
    assert_eq!(
        reusable.attempt(&id).await.get::<&str, _>("phase"),
        "reusable"
    );
    let (status, retried) = reusable
        .http
        .call_key(
            "POST",
            &format!("/jobs/{id}/retry_full"),
            "factory-retry-full-reusable",
            &[],
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["attempt_no"], 2);
    assert_eq!(
        reusable
            .count("tts_factory_deletions WHERE holds_slot=0")
            .await,
        1
    );
    let old_phase: String =
        sqlx::query_scalar("SELECT phase FROM tts_factory_attempts WHERE job_id=? AND current=0")
            .bind(&id)
            .fetch_one(&reusable.f.w.pool)
            .await
            .unwrap();
    assert_eq!(old_phase, "retired");
    assert_eq!(
        reusable
            .attempt(&id)
            .await
            .get::<Option<&str>, _>("retry_of"),
        None
    );
    reusable.server.empty();

    // A retained result that needs disposal must be cleaned up, never retried.
    let mut disposed = Trial::new().await;
    let id = disposed.add().await;
    let task = disposed.submit(&id).await;
    let mut result = mock::ready(task);
    result["result"]["parts"]["audio"]["bytes"] = json!((32u64 << 30) + 1);
    disposed.poll(&id, 200, result).await;
    let (status, body) = disposed
        .http
        .call_key(
            "POST",
            &format!("/jobs/{id}/retry_full"),
            "factory-retry-full-disposed",
            &[],
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(disposed.attempt(&id).await.get::<i64, _>("attempt_no"), 1);
    assert_eq!(
        disposed.attempt(&id).await.get::<&str, _>("status"),
        "failed"
    );
}

async fn ready_job(t: &mut Trial) -> (String, Value, synthetic::Documents, Vec<u8>) {
    let section = t.f.section(synthetic::TEXT).await;
    let (status, job) = t
        .create_factory_job(&section, json!({}), "publication-ready")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (ready, docs, mp3) = t.deliver(&id, false).await;
    (id, ready, docs, mp3)
}

#[tokio::test]
async fn factory_publication_controls_and_leases_at_http_boundaries() {
    // Pause before publication is observable; resume publishes with no new POST.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let (status, paused) = t
        .http
        .call("POST", &format!("/jobs/{id}/pause"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{paused}");
    assert_eq!(paused["status"], "paused");
    assert!(t.f.w.claim().await.unwrap().is_none());
    let (status, resumed) = t
        .http
        .call("POST", &format!("/jobs/{id}/resume"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    assert_eq!(resumed["status"], "retry_wait");
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    t.drain(&ready).await;
    assert_eq!(t.count("audio_renditions").await, 1);

    // Pause during download stops before promotion and keeps the ready result.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    let audio = t.server.next("GET").await;
    assert_eq!(audio.part.as_deref(), Some("audio"));
    let (status, _) = t
        .http
        .call("POST", &format!("/jobs/{id}/pause"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    audio.reply_bytes("audio/mpeg", mp3.clone());
    handle.await.unwrap();
    // The per-request guard stops before requesting timeline or quality.
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.f.status(&id).await, "paused");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    let (status, _) = t
        .http
        .call("POST", &format!("/jobs/{id}/resume"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    t.drain(&ready).await;

    // Cancel during download never publishes and schedules cleanup.
    let mut t = Trial::new().await;
    let (id, ready, _docs, mp3) = ready_job(&mut t).await;
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    let audio = t.server.next("GET").await;
    let (status, canceled) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    audio.reply_bytes("audio/mpeg", mp3.clone());
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // A stolen/expired lease aborts promotion; recovery can publish once.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    let audio = t.server.next("GET").await;
    sqlx::query("UPDATE tts_jobs SET lease_owner='stolen',lease_expires_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    audio.reply_bytes("audio/mpeg", mp3.clone());
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.f.w.recover().await.unwrap();
    assert_eq!(t.f.status(&id).await, "queued");
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;

    // Revocation during download cancels and cleans the confirmed remote task.
    let mut t = Trial::new().await;
    let (id, ready, _docs, mp3) = ready_job(&mut t).await;
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    let audio = t.server.next("GET").await;
    sqlx::query("UPDATE tts_models SET clone_enabled=0 WHERE id=?")
        .bind(&t.model)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    assert_eq!(t.f.status(&id).await, "canceled");
    audio.reply_bytes("audio/mpeg", mp3.clone());
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_damaged_wav_retry_and_cleanup_recovery() {
    // Damaged WAV keeps the accepted result ready until repaired.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let wav =
        t.f.w
            .files
            .resolve(&format!(
                "reference_voices/{}/{}.wav",
                t.f.user, t.reference
            ))
            .unwrap();
    let original = std::fs::read(&wav).unwrap();
    let mut damaged = original.clone();
    damaged[44] ^= 1;
    std::fs::write(&wav, damaged).unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    worker.execute(&id).await.unwrap();
    t.server.empty();
    assert_eq!(t.f.status(&id).await, "retry_wait");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    assert!(t
        .attempt(&id)
        .await
        .get::<Option<&str>, _>("failure_code")
        .is_none());
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["error_code"], "FACTORY_REFERENCE");
    assert!(view["next_attempt_at_ms"].as_i64().unwrap() > crate::auth::now_ms());
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    std::fs::write(&wav, &original).unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    // A failed DELETE is retried without re-publishing or losing local media.
    let worker = t.f.w.clone();
    let handle = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
    t.server.next("GET").await.reply(200, ready.clone());
    let delete = t.server.next("DELETE").await;
    assert_eq!(delete.id, ready["task_id"].as_str().unwrap());
    delete.reply(503, Value::Null);
    handle.await.unwrap();
    assert_eq!(t.count("tts_factory_deletions WHERE failures=1").await, 1);
    t.sql("UPDATE tts_factory_deletions SET due_ms=0").await;
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
}

#[tokio::test]
async fn factory_publication_transient_and_permanent_failures() {
    // Transient resource failure keeps the ready result and retries later.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    let audio = t.server.next("GET").await;
    assert_eq!(audio.part.as_deref(), Some("audio"));
    audio.reply(503, json!({"code":"resource_damaged"}));
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.f.status(&id).await, "retry_wait");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    assert!(t
        .attempt(&id)
        .await
        .get::<Option<&str>, _>("failure_code")
        .is_none());
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["error_code"], "FACTORY_UNAVAILABLE");
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // Permanently invalid media keeps the remote result for explicit disposal.
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let (status, job) = t
        .create_factory_job(&section, json!({}), "publication-invalid")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (call, handle) = t.run(&id, "POST").await;
    let upload = call.upload.clone().unwrap();
    let queued = call.queued();
    call.reply(202, queued.clone());
    handle.await.unwrap();
    let broken = b"not a valid mp3".to_vec();
    let (ready, docs) = synthetic::ready(queued, &upload, synthetic::TEXT, &broken, false);
    t.poll(&id, 200, ready.clone()).await;
    t.publish_ready(&id, &ready, &broken, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    let attempt = t.attempt(&id).await;
    assert_eq!(attempt.get::<&str, _>("phase"), "ready");
    assert_eq!(
        attempt.get::<Option<&str>, _>("failure_code"),
        Some("FACTORY_INVALID")
    );
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["status"], "failed");
    assert_eq!(view["needs_disposal"], true);
    assert_eq!(view["error_code"], "FACTORY_INVALID");
    assert!(t.f.w.claim().await.unwrap().is_none());
    let (status, _) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_crash_recovery_and_orphan_cleanup() {
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let section: String = sqlx::query_scalar("SELECT section_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let book = t.f.book.clone();
    // Simulate a worker that claimed publication and died holding the lease.
    sqlx::query(
        "UPDATE tts_jobs SET status='running',lease_owner='dead',lease_expires_at_ms=0 WHERE id=?",
    )
    .bind(&id)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    t.f.w.recover().await.unwrap();
    assert_eq!(t.f.status(&id).await, "queued");
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    let rendition: String =
        sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let rel: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
        .bind(&rendition)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    // Pre-commit crash debris is reclaimed; the committed triple stays.
    let orphan = format!("audio/{book}/{section}/00000000-0000-4000-8000-000000000001.mp3");
    t.f.w.files.write_atomic(&orphan, b"orphan-bytes").unwrap();
    let orphan_artifacts =
        format!("audio/{book}/{section}/00000000-0000-4000-8000-000000000002.mp3");
    t.f.w
        .files
        .write_atomic(&orphan_artifacts, b"orphan-audio")
        .unwrap();
    for suffix in crate::audio::alignment::SUFFIXES {
        t.f.w
            .files
            .write_atomic(&format!("{orphan_artifacts}{suffix}"), b"orphan-artifact")
            .unwrap();
    }
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.f.w.cleanup().await.unwrap();
    assert!(!t.f.w.files.resolve(&orphan).unwrap().exists());
    assert!(!t.f.w.files.resolve(&orphan_artifacts).unwrap().exists());
    for suffix in crate::audio::alignment::SUFFIXES {
        assert!(!t
            .f
            .w
            .files
            .resolve(&format!("{orphan_artifacts}{suffix}"))
            .unwrap()
            .exists());
    }
    assert!(t.f.w.files.resolve(&rel).unwrap().exists());
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    // A completed publication is never claimed or published again.
    assert!(t.f.w.claim().await.unwrap().is_none());
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn export_contract_fixtures_factory_queue() {
    let mut t = Trial::new().await;
    let (status, models) = t
        .http
        .call("GET", "/tts/clone-models", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let breeze = models["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["provider_kind"] == "factory" && m["model_key"] == "breeze-tts-2")
        .unwrap();
    t.model = breeze["model_id"].as_str().unwrap().to_owned();
    let section = t.f.section(synthetic::TEXT).await;
    let generate = format!("/sections/{section}/generate");
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let request = json!({
        "model_id":t.model,
        "reference_voice_id":t.reference,
        "revision_id":revision,
        "options":{"speed":1.1},
        "readings":synthetic::readings(),
        "breaks":synthetic::breaks(),
    });
    let mut wires = vec![json!({
        "path":"/tts/clone-models","method":"get","status":200,"request":null,"response":models
    })];
    let (status, job) = t
        .http
        .call_key(
            "POST",
            &generate,
            "factory-wire-generate",
            &[],
            request.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    wires.push(json!({"path":"/sections/{id}/generate","method":"post","status":201,"request":request,"response":job}));
    let id = job["id"].as_str().unwrap().to_owned();
    let (call, handle) = t.run(&id, "POST").await;
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["model"],
        "breeze-tts-2"
    );
    let queued = call.queued();
    call.reply(202, queued.clone());
    handle.await.unwrap();
    t.poll(&id, 200, mock::blocked(queued)).await;
    let (status, failed) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(failed["attempt_no"], 1);
    assert_eq!(
        failed["failure_preview"]["issues"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    wires.push(
        json!({"path":"/jobs/{id}","method":"get","status":200,"request":null,"response":failed}),
    );
    let retry_body = json!({"attempt_no":1});
    let (status, retried) = t
        .http
        .call_key(
            "POST",
            &format!("/jobs/{id}/retry"),
            "factory-wire-retry",
            &[],
            retry_body.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["attempt_no"], 2);
    wires.push(json!({"path":"/jobs/{id}/retry","method":"post","status":200,"request":retry_body,"response":retried}));
    let mut full = Trial::new().await;
    let full_section = full.f.section(synthetic::TEXT).await;
    let full_revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&full_section)
            .fetch_one(&full.f.w.pool)
            .await
            .unwrap();
    let (status, full_job) = full
        .http
        .call_key(
            "POST",
            &format!("/sections/{full_section}/generate"),
            "factory-wire-full-generate",
            &[],
            json!({
                "model_id":full.model,
                "reference_voice_id":full.reference,
                "revision_id":full_revision,
                "options":{"speed":1.1},
                "readings":synthetic::readings(),
                "breaks":synthetic::breaks(),
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{full_job}");
    let full_id = full_job["id"].as_str().unwrap().to_owned();
    let (call, handle) = full.run(&full_id, "POST").await;
    let queued = call.queued();
    call.reply(202, queued.clone());
    handle.await.unwrap();
    let mut failed_task = queued;
    failed_task["status"] = json!("failed");
    failed_task["phase"] = json!("failed");
    failed_task["progress"] = json!({"percent":68,"approved":1,"total":2,"attempts":3});
    failed_task["error"] = json!({
        "code":"engine_error","quality":null,"issues":[],"reuse_until_ms":null
    });
    full.poll(&full_id, 200, failed_task).await;
    let (status, full_retried) = full
        .http
        .call_key(
            "POST",
            &format!("/jobs/{full_id}/retry_full"),
            "factory-wire-retry-full",
            &[],
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{full_retried}");
    assert_eq!(full_retried["attempt_no"], 2);
    assert_eq!(full_retried["status"], "queued");
    wires.push(json!({
        "path":"/jobs/{id}/retry_full","method":"post","status":200,
        "request":null,"response":full_retried
    }));
    full.server.empty();
    let invalid = t.f.section("甲乙[丙").await;
    let invalid_revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&invalid)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let invalid_request = json!({
        "model_id":t.model,
        "reference_voice_id":t.reference,
        "revision_id":invalid_revision,
        "options":{"speed":1.1}
    });
    let (status, invalid_error) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{invalid}/generate"),
            "factory-wire-invalid",
            &[],
            invalid_request.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{invalid_error}");
    assert_eq!(invalid_error["error"]["code"], "FACTORY_SECTION_INVALID");
    wires.push(json!({
        "path":"/sections/{id}/generate","method":"post","status":422,
        "request":invalid_request,"response":invalid_error
    }));
    t.server.empty();
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        std::fs::write(
            std::path::Path::new(&path)
                .parent()
                .unwrap()
                .join("factory-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn factory_rendition_keeps_frozen_revision_and_manual_selection() {
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let revision1: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let (status, job1) = t
        .create_factory_job(&section, json!({}), "revision-job-1")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job1}");
    let id1 = job1["id"].as_str().unwrap().to_owned();
    let (ready1, docs1, mp3_1) = t.deliver(&id1, false).await;
    let revision2 = edit_section(&t, &section, &revision1, "戊己庚辛").await;
    assert_ne!(revision1, revision2);
    // The old accepted job still publishes onto its frozen revision.
    t.publish_ready(&id1, &ready1, &mp3_1, &docs1).await;
    t.server.empty();
    t.drain(&ready1).await;
    let rend1: String = sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
        .bind(&id1)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let (bound, current): (String, String) = sqlx::query_as(
        "SELECT a.section_revision_id,s.current_revision_id FROM audio_renditions a JOIN sections s ON s.id=a.section_id WHERE a.id=?",
    )
    .bind(&rend1)
    .fetch_one(&t.f.w.pool)
    .await
    .unwrap();
    assert_eq!(bound, revision1);
    assert_eq!(current, revision2);
    let (_, audio) = t
        .http
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(audio["items"][0]["id"], rend1.as_str());
    assert_eq!(audio["items"][0]["is_current_revision"], false);
    assert_eq!(audio["effective_rendition_id"], Value::Null);
    assert_eq!(audio["selected_rendition_id"], Value::Null);

    let (status, job2) = t
        .create_factory_job(&section, json!({}), "revision-job-2")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job2}");
    let id2 = job2["id"].as_str().unwrap().to_owned();
    let (ready2, docs2, mp3_2) = t.deliver(&id2, false).await;
    t.publish_ready(&id2, &ready2, &mp3_2, &docs2).await;
    t.server.empty();
    t.drain(&ready2).await;
    let rend2: String = sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
        .bind(&id2)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let (_, audio) = t
        .http
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(audio["effective_rendition_id"], rend2.as_str());
    // An explicit user selection survives later publications on the current revision.
    let (status, selected) = t
        .http
        .call_key(
            "PUT",
            &format!("/sections/{section}/audio/selection"),
            "select-old-rendition",
            &[],
            json!({"rendition_id": rend1}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(selected["selected_rendition_id"], rend1.as_str());
    let (status, job3) = t
        .create_factory_job(&section, json!({}), "revision-job-3")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job3}");
    let id3 = job3["id"].as_str().unwrap().to_owned();
    let (ready3, docs3, mp3_3) = t.deliver(&id3, false).await;
    t.publish_ready(&id3, &ready3, &mp3_3, &docs3).await;
    t.server.empty();
    t.drain(&ready3).await;
    let (_, audio) = t
        .http
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(audio["items"].as_array().unwrap().len(), 3);
    assert_eq!(audio["selected_rendition_id"], rend1.as_str());
    assert_eq!(audio["effective_rendition_id"], rend1.as_str());
    // Editing the text again does not consume or replace historical audio.
    let _revision3 = edit_section(&t, &section, &revision2, "新正文").await;
    let (_, audio) = t
        .http
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(audio["items"].as_array().unwrap().len(), 3);
    assert_eq!(audio["selected_rendition_id"], rend1.as_str());
    assert_eq!(audio["effective_rendition_id"], rend1.as_str());
}

async fn edit_section(t: &Trial, section: &str, base: &str, text: &str) -> String {
    use sha2::Digest as _;
    let revision = uuid::Uuid::new_v4().to_string();
    let now = crate::auth::now_ms();
    let inserted = sqlx::query(
        "INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         SELECT ?,s.id,r.number+1,?,?,?,'edit',r.created_by,?
         FROM sections s JOIN section_revisions r ON r.id=s.current_revision_id
         WHERE s.id=? AND r.id=?",
    )
    .bind(&revision)
    .bind(text)
    .bind(text.chars().count() as i64)
    .bind(format!("{:x}", sha2::Sha256::digest(text.as_bytes())))
    .bind(now)
    .bind(section)
    .bind(base)
    .execute(&t.f.w.pool)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(inserted, 1);
    sqlx::query(
        "UPDATE sections SET current_revision_id=?,version=version+1,updated_at_ms=? WHERE id=?",
    )
    .bind(&revision)
    .bind(now)
    .bind(section)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    revision
}

#[tokio::test]
async fn factory_publication_exact_gapless_samples_and_short_audio_rejection() {
    let mut t = Trial::new().await;
    for (i, samples) in [24_000u64, 22_848, 24_001].into_iter().enumerate() {
        let section = t.f.section(synthetic::TEXT).await;
        let (status, job) = t
            .create_factory_job(&section, json!({}), &format!("exact-samples-{i}"))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        let id = job["id"].as_str().unwrap().to_owned();
        let mp3 = synthetic::mp3(samples);
        let (ready, docs) = t.deliver_audio(&id, &mp3, false, Some(samples)).await;
        t.publish_ready(&id, &ready, &mp3, &docs).await;
        t.server.empty();
        assert_eq!(t.count("audio_renditions").await, i as i64 + 1);
        assert_eq!(t.count("tts_factory_reports").await, i as i64 + 1);
        t.drain(&ready).await;
        assert_eq!(t.count("tts_factory_deletions").await, 0);
    }

    // The 62ms-short file, a truncated real MP3 and an oversized sample count
    // all fail the exact gapless length contract while keeping remote data.
    let full = synthetic::mp3(24_000);
    let mut truncated = full.clone();
    truncated.truncate(truncated.len() - 1_000);
    let short = synthetic::mp3(22_848);
    let long = synthetic::mp3(24_001);
    for (i, mp3) in [short.as_slice(), truncated.as_slice(), long.as_slice()]
        .into_iter()
        .enumerate()
    {
        let section = t.f.section(synthetic::TEXT).await;
        let (status, job) = t
            .create_factory_job(&section, json!({}), &format!("bad-length-{i}"))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        let id = job["id"].as_str().unwrap().to_owned();
        let (ready, docs) = t.deliver_audio(&id, mp3, false, None).await;
        t.publish_ready(&id, &ready, mp3, &docs).await;
        t.server.empty();
        assert_eq!(t.count("audio_renditions").await, 3);
        let attempt = t.attempt(&id).await;
        assert_eq!(attempt.get::<&str, _>("phase"), "ready");
        assert_eq!(
            attempt.get::<Option<&str>, _>("failure_code"),
            Some("FACTORY_INVALID")
        );
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        let (_, view) = t
            .http
            .call("GET", &format!("/jobs/{id}"), None, Value::Null)
            .await;
        assert_eq!(view["needs_disposal"], true);
        assert_eq!(t.f.w.claim().await.unwrap(), None);
        let (status, _) = t
            .http
            .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK);
        t.drain(&ready).await;
        assert_eq!(t.count("tts_factory_deletions").await, 0);
    }
}

#[tokio::test]
async fn factory_publication_binds_staged_bytes_and_rolls_back_promotion_failures() {
    use std::io::{Seek, SeekFrom, Write};
    use std::os::unix::fs::PermissionsExt;
    // Equal-length overwrite of the already-copied first block through the
    // original writable download handle: only the independent private copy is
    // promoted, so the published bytes remain the verified original.
    let samples = 240_000u64;
    let mp3 = synthetic::mp3(samples);
    assert!(mp3.len() > 64 * 1024);
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let (status, job) = t
        .create_factory_job(&section, json!({}), "private-first-block")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (ready, docs) = t.deliver_audio(&id, &mp3, false, Some(samples)).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
    gate.arm();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job_id = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job_id).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    gate.entered().await;
    let mut source = None;
    let mut private = None;
    for entry in std::fs::read_dir(t.f.w.files.stage_dir()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".owner" {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("mp3") {
            source = Some(path);
        } else {
            private = Some(path);
        }
    }
    let source = source.expect("download temp");
    let private = private.expect("private copy");
    let private_meta = std::fs::metadata(&private).unwrap();
    assert_eq!(private_meta.permissions().mode() & 0o777, 0o600);
    assert!(private_meta.len() < mp3.len() as u64);
    let mut old = std::fs::OpenOptions::new()
        .write(true)
        .open(&source)
        .unwrap();
    old.seek(SeekFrom::Start(0)).unwrap();
    old.write_all(&[mp3[0] ^ 1]).unwrap();
    old.sync_all().unwrap();
    drop(old);
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    let rendition: String =
        sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let (rel, sha): (String, String) =
        sqlx::query_as("SELECT file_path,media_sha256 FROM audio_renditions WHERE id=?")
            .bind(&rendition)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(
        std::fs::read(t.f.w.files.resolve(&rel).unwrap()).unwrap(),
        mp3
    );
    use sha2::Digest as _;
    assert_eq!(sha, format!("{:x}", sha2::Sha256::digest(&mp3)));
    let leftovers: Vec<_> = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    t.drain(&ready).await;

    // Overwriting a not-yet-copied later block during the same copy makes the
    // copied digest mismatch the Factory digest. Reject it, retain the remote
    // result and leave no staging or library debris.
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let (status, job) = t
        .create_factory_job(&section, json!({}), "private-late-block")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (ready, docs) = t.deliver_audio(&id, &mp3, false, Some(samples)).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
    gate.arm();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job_id = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job_id).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    gate.entered().await;
    let staged = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("mp3"))
        .expect("download temp");
    // The first copy chunk is 64 KiB; corrupt a byte that has not been read yet.
    let late = 70_000u64;
    assert!((late as usize) < mp3.len());
    let mut old = std::fs::OpenOptions::new()
        .write(true)
        .open(&staged)
        .unwrap();
    old.seek(SeekFrom::Start(late)).unwrap();
    old.write_all(&[mp3[late as usize] ^ 1]).unwrap();
    old.sync_all().unwrap();
    drop(old);
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let attempt = t.attempt(&id).await;
    assert_eq!(attempt.get::<&str, _>("phase"), "ready");
    assert!(attempt.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(attempt.get::<&str, _>("status"), "retry_wait");
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["error_code"], "FACTORY_STORAGE");
    let leftovers: Vec<_> = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    // A fresh verified download publishes normally.
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;

    // A failure between the durable media rename and the SQL commit removes
    // promoted media and leaves the ready result republishable.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let section: String = sqlx::query_scalar("SELECT section_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER synthetic_factory_rollback BEFORE INSERT ON tts_factory_reports
         BEGIN SELECT RAISE(ABORT,'synthetic report failure'); END",
    )
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    assert!(handle.await.unwrap().is_err());
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let dir =
        t.f.w
            .files
            .resolve(&format!("audio/{}/{}", t.f.book, section))
            .unwrap();
    if dir.exists() {
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
    let leftovers: Vec<_> = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    assert!(t
        .attempt(&id)
        .await
        .get::<Option<&str>, _>("failure_code")
        .is_none());
    sqlx::query("DROP TRIGGER synthetic_factory_rollback")
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    t.f.w.recover().await.unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // A filesystem promotion failure also keeps the remote result and leaves
    // no partial library file; repairing the path allows a clean retry.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let section: String = sqlx::query_scalar("SELECT section_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let target =
        t.f.w
            .files
            .resolve(&format!("audio/{}/{}", t.f.book, section))
            .unwrap();
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, b"blocking file").unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    let leftovers: Vec<_> = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(t.attempt(&id).await.get::<&str, _>("status"), "retry_wait");
    let (_, view) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(view["error_code"], "FACTORY_STORAGE");
    std::fs::remove_file(&target).unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_lease_expiry_is_evaluated_at_sql_execution() {
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    // Set the lease relative to the report's inserted time, then burn enough
    // SQLite time that the final commit predicate must fail if it uses the
    // current clock instead of a timestamp captured before the inserts.
    sqlx::query(
        "CREATE TRIGGER expire_factory_lease BEFORE INSERT ON tts_factory_reports
         BEGIN
           UPDATE tts_jobs SET lease_expires_at_ms=NEW.created_at_ms+100 WHERE id=NEW.job_id;
           SELECT count(*) FROM (WITH RECURSIVE c(x) AS
             (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x<3000000) SELECT x FROM c);
         END",
    )
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    assert!(handle.await.unwrap().is_err());
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    sqlx::query("DROP TRIGGER expire_factory_lease")
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    t.f.w.recover().await.unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    let section: String = sqlx::query_scalar("SELECT section_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let dir =
        t.f.w
            .files
            .resolve(&format!("audio/{}/{}", t.f.book, section))
            .unwrap();
    assert!(std::fs::read_dir(&dir).unwrap().count() > 0);
    t.drain(&ready).await;
}

#[tokio::test]
async fn factory_publication_works_for_all_models_and_backup_restore() {
    for model_key in ["qwen3-tts", "cosyvoice3", "breeze-tts-2"] {
        let mut t = Trial::new().await;
        t.model =
            sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? AND model_key=?")
                .bind(&t.provider)
                .bind(model_key)
                .fetch_one(&t.f.w.pool)
                .await
                .unwrap();
        let section = t.f.section(synthetic::TEXT).await;
        let (status, job) = t
            .create_factory_job(&section, json!({}), &format!("model-{model_key}"))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        let id = job["id"].as_str().unwrap().to_owned();
        let (ready, docs, mp3) = t.deliver(&id, true).await;
        t.publish_ready(&id, &ready, &mp3, &docs).await;
        t.server.empty();
        let rendition: String =
            sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&t.f.w.pool)
                .await
                .unwrap();
        let stored: (String, String) =
            sqlx::query_as("SELECT model_key,provider_kind FROM audio_renditions WHERE id=?")
                .bind(&rendition)
                .fetch_one(&t.f.w.pool)
                .await
                .unwrap();
        assert_eq!(stored, (model_key.to_owned(), "factory".to_owned()));
        if matches!(model_key, "cosyvoice3" | "breeze-tts-2") {
            let root = t.f._dir.path().join("backups");
            sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(crate::auth::now_ms())
                .execute(&t.f.w.pool)
                .await
                .unwrap();
            crate::backup::tick(&t.f.w.pool, &t.f.w.files, &root)
                .await
                .unwrap();
            let file: String =
                sqlx::query_scalar("SELECT file_name FROM backups WHERE status='ready'")
                    .fetch_one(&t.f.w.pool)
                    .await
                    .unwrap();
            let state = tempfile::tempdir().unwrap();
            let media = tempfile::tempdir().unwrap();
            crate::backup::restore(&root.join(file), state.path(), media.path())
                .await
                .unwrap();
            let restored = crate::db::open_checked(&state.path().join("app.sqlite"))
                .await
                .unwrap();
            let raw: (String, String, String) = sqlx::query_as(
                "SELECT timeline_json,quality_json,verdict FROM tts_factory_reports WHERE rendition_id=?",
            )
            .bind(&rendition)
            .fetch_one(&restored)
            .await
            .unwrap();
            assert_eq!(raw.0, docs.timeline);
            assert_eq!(raw.1, docs.quality);
            assert_eq!(raw.2, "passed_with_warnings");
            let rel: String =
                sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
                    .bind(&rendition)
                    .fetch_one(&restored)
                    .await
                    .unwrap();
            assert_eq!(std::fs::read(media.path().join(&rel)).unwrap(), mp3);
            let phase: String = sqlx::query_scalar(
                "SELECT phase FROM tts_factory_attempts WHERE job_id=? AND current=1",
            )
            .bind(&id)
            .fetch_one(&restored)
            .await
            .unwrap();
            assert_eq!(phase, "restored");
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_factory_deletions")
                    .fetch_one(&restored)
                    .await
                    .unwrap(),
                0
            );
        }
        t.drain(&ready).await;
    }
}

#[tokio::test]
async fn factory_generation_identity_unifies_single_batch_and_retry() {
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let rules = |breaks: Value| {
        json!({
            "model_id": t.model,
            "reference_voice_id": t.reference,
            "revision_id": revision,
            "readings": synthetic::readings(),
            "breaks": breaks,
        })
    };
    let ordered = rules(json!([
        {"end_char":1,"pause_ms":50},
        {"end_char":3,"pause_ms":100},
    ]));
    let (status, first) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-single-1",
            &[],
            ordered.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    // Same request with reordered breaks has the same canonical identity.
    let reversed = rules(json!([
        {"end_char":3,"pause_ms":100},
        {"end_char":1,"pause_ms":50},
    ]));
    let (status, duplicate) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-single-2",
            &[],
            reversed,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{duplicate}");
    assert_eq!(duplicate["error"]["job_id"], first["id"]);
    // A rule-free batch generation has a distinct identity and is not
    // misreported as already queued while the custom-rules job is active.
    let batch_input = json!({
        "scope":{"kind":"sections","section_ids":[section]},
        "skip_existing":false,
        "model_id":t.model,
        "reference_voice_id":t.reference,
        "options":{},
    });
    let (status, preview) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{}/generate-batch/preview", t.f.book),
            "identity-preview-1",
            &[],
            batch_input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["will_queue"], 1);
    assert_eq!(preview["already_queued"], 0);
    let (status, batch) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{}/generate-batch", t.f.book),
            "identity-batch-1",
            &[],
            batch_input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{batch}");
    assert_eq!(batch["queued"], 1);
    // A rule-free single request now matches the active batch member. Its
    // omitted speed and explicit default speed are the same generation.
    let plain = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": revision,
        "options": {},
    });
    let (status, conflict) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-single-3",
            &[],
            plain.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(batch_input["options"], plain["options"]);
    let mut explicit = plain.clone();
    explicit["options"] = json!({"speed":1.0});
    let (status, conflict) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-single-4",
            &[],
            explicit,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");

    // Retry compares the whole identity: a different-rule active sibling does
    // not block the retry, but an identical active sibling does.
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let custom = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": revision,
        "readings": synthetic::readings(),
        "breaks": synthetic::breaks(),
    });
    let (status, failed_job) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-failed",
            &[],
            custom.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{failed_job}");
    let failed_id = failed_job["id"].as_str().unwrap().to_owned();
    let task = mock::blocked(t.submit(&failed_id).await);
    t.poll(&failed_id, 200, task).await;
    assert_eq!(t.f.status(&failed_id).await, "failed");
    let plain = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": revision,
        "options": {},
    });
    let (status, sibling) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-sibling",
            &[],
            plain,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{sibling}");
    let retry = format!("/jobs/{failed_id}/retry");
    let (status, retried) = t
        .http
        .call_key(
            "POST",
            &retry,
            "identity-retry-allowed",
            &[],
            json!({"attempt_no":1}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["attempt_no"], 2);

    // Same failed job shape with an identical active sibling is blocked.
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let custom = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": revision,
        "readings": synthetic::readings(),
        "breaks": synthetic::breaks(),
    });
    let (status, first) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-fail-2",
            &[],
            custom.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let failed_id = first["id"].as_str().unwrap().to_owned();
    let task = mock::blocked(t.submit(&failed_id).await);
    t.poll(&failed_id, 200, task).await;
    let (status, active) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-active-same",
            &[],
            custom.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{active}");
    let active_id = active["id"].as_str().unwrap().to_owned();
    let (status, duplicate) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "identity-active-again",
            &[],
            custom.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{duplicate}");
    assert_eq!(duplicate["error"]["job_id"], active_id);
    let (status, conflict) = t
        .http
        .call_key(
            "POST",
            &format!("/jobs/{failed_id}/retry"),
            "identity-retry-blocked",
            &[],
            json!({"attempt_no":1}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["error"]["job_id"], active_id);
    assert_eq!(t.attempt(&failed_id).await.get::<i64, _>("attempt_no"), 1);
}

#[tokio::test]
async fn factory_rules_require_observed_revision_and_replay_binds_it() {
    let mut t = Trial::new().await;
    let section = t.f.section("甲乙").await;
    let revision1: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let mut body = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "readings": [{"start_char":0,"end_char":1,"spoken":"甲"}],
        "breaks": [{"end_char":2,"pause_ms":100}],
    });
    let path = format!("/sections/{section}/generate");
    let (status, missing) = t
        .http
        .call_key("POST", &path, "revision-missing", &[], body.clone())
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{missing}");
    assert_eq!(t.count("tts_jobs").await, 0);
    for (i, rules) in [
        json!({"readings":null}),
        json!({"breaks":null}),
        json!({"readings":[]}),
        json!({"breaks":[]}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut no_revision = json!({
            "model_id": t.model,
            "reference_voice_id": t.reference,
        });
        no_revision
            .as_object_mut()
            .unwrap()
            .extend(rules.as_object().unwrap().clone());
        let (status, response) = t
            .http
            .call_key(
                "POST",
                &path,
                &format!("revision-missing-rules-{i}"),
                &[],
                no_revision,
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{response}");
        assert_eq!(t.count("tts_jobs").await, 0);
    }
    body["revision_id"] = json!(revision1);
    let (status, first) = t
        .http
        .call_key("POST", &path, "revision-bound", &[], body.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(t.count("tts_jobs").await, 1);
    let revision2 = edit_section(&t, &section, &revision1, "丙丁").await;
    // Same idempotency key and body replays the original frozen result.
    let (status, replay) = t
        .http
        .call_key("POST", &path, "revision-bound", &[], body.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replay, first);
    // A new request quoting the stale revision is rejected before admission.
    let (status, stale) = t
        .http
        .call_key("POST", &path, "revision-stale", &[], body.clone())
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{stale}");
    assert_eq!(stale["error"]["code"], "VERSION_MISMATCH");
    assert_eq!(t.count("tts_jobs").await, 1);
    // Same idempotency key with a different revision conflicts.
    let mut changed = body.clone();
    changed["revision_id"] = json!(revision2);
    let (status, conflict) = t
        .http
        .call_key("POST", &path, "revision-bound", &[], changed)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{conflict}");
    assert_eq!(conflict["error"]["code"], "IDEMPOTENCY_KEY_REUSED");
    // Rule-free requests may omit the observed revision, but still bind it
    // when supplied.
    let section2 = t.f.section("戊己").await;
    let rev: String = sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
        .bind(&section2)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let plain = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": rev,
    });
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section2}/generate"),
            "revision-plain",
            &[],
            plain,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    edit_section(&t, &section2, &rev, "庚辛").await;
    let plain_stale = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": rev,
    });
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section2}/generate"),
            "revision-plain-stale",
            &[],
            plain_stale,
        )
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
}

#[tokio::test]
async fn factory_rendition_cannot_use_old_check_or_stt_entries() {
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let (status, job) = t
        .create_factory_job(&section, json!({}), "check-blocked-job")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (ready, docs, mp3) = t.deliver(&id, false).await;
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    let rendition: String =
        sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let revision: String =
        sqlx::query_scalar("SELECT section_revision_id FROM audio_renditions WHERE id=?")
            .bind(&rendition)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    sqlx::query(
        "UPDATE stt_settings SET enabled=1,generation_quality=1,model='offline',
         endpoint_url='http://quality-stt.invalid/v1/audio/transcriptions',health_status='auth_failed'",
    )
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    let (status, body) = t
        .http
        .call_key(
            "POST",
            &format!("/jobs/audio/{rendition}/check"),
            "factory-check-key",
            &[("x-quality-external-stt-and-charges-consent", "1")],
            json!({"revision_id":revision,"confirm_audio_and_charges":true}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_FAILED");
    assert_eq!(t.count("tts_jobs WHERE check_source IS NOT NULL").await, 0);
    assert_eq!(
        t.count("idempotency_keys WHERE key='factory-check-key'")
            .await,
        0
    );
    // Even a pre-existing queued check job on a Factory rendition sends no
    // STT/TTS work and settles locally as changed.
    let check_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,
         provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,
         check_source,chars_total,chars_done,planner_json,studio_policy)
         SELECT ?,a.created_by,'section',a.book_id,a.section_id,a.section_revision_id,
            a.provider_id,a.model_key,'',a.options_json,'queued',999,1,1,a.id,
            r.char_count,r.char_count,NULL,0
         FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id
         WHERE a.id=?",
    )
    .bind(&check_id)
    .bind(&rendition)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO tts_quality(job_id,stt_version) VALUES(?,1)")
        .bind(&check_id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(
        worker.claim().await.unwrap().as_deref(),
        Some(check_id.as_str())
    );
    worker.execute(&check_id).await.unwrap();
    t.server.empty();
    let row: (String, Option<String>) =
        sqlx::query_as("SELECT status,error_code FROM tts_jobs WHERE id=?")
            .bind(&check_id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(row.0, "failed");
    assert_eq!(row.1.as_deref(), Some("QUALITY_CHANGED"));
    let state: String = sqlx::query_scalar("SELECT state FROM tts_quality WHERE job_id=?")
        .bind(&check_id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    assert_eq!(state, "invalidated");
    // The direct re-alignment entry remains blocked as well.
    let (status, _) = t
        .http
        .call(
            "POST",
            &format!("/audio/{rendition}/alignment"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    t.drain(&ready).await;
}

#[tokio::test]
async fn ready_publication_is_not_blocked_by_cleanup_holding_the_remote_slot() {
    let mut t = Trial::new().await;
    let (ready_id, ready, _docs, _mp3) = ready_job(&mut t).await;
    t.f.control(&ready_id, "pause").await;
    assert_eq!(t.f.status(&ready_id).await, "paused");
    let flying = t.add().await;
    let task = t.submit(&flying).await;
    let pending = t.add().await;
    t.f.control(&flying, "cancel").await;
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=1").await, 1);
    let worker = t.f.w.clone();
    let cleanup = tokio::spawn(async move { worker.factory_cleanup().await.unwrap() });
    t.server.next("GET").await.reply(200, task.clone());
    let delete = t.server.next("DELETE").await;
    assert_eq!(delete.id, task["task_id"]);
    delete.reply(503, Value::Null);
    cleanup.await.unwrap();
    assert_eq!(
        t.count("tts_factory_deletions WHERE holds_slot=1 AND failures=1")
            .await,
        1
    );
    // Pending remote work stays fenced by the failed cleanup slot.
    assert!(t.f.w.claim().await.unwrap().is_none());
    // Ready publication owns no remote slot and resumes despite the outbox.
    t.f.control(&ready_id, "resume").await;
    assert_eq!(t.f.status(&ready_id).await, "retry_wait");
    assert_eq!(
        t.f.w.claim().await.unwrap().as_deref(),
        Some(ready_id.as_str())
    );
    // The claimed ready publication leaves pending remote work blocked.
    assert!(t.f.w.claim().await.unwrap().is_none());
    let _ = (ready, pending);
}

#[tokio::test]
async fn generate_route_allows_large_factory_rules_and_retry_rejects_extra_fields() {
    let mut t = Trial::new().await;
    let n = 3_000usize;
    let section = t.f.section(&"甲".repeat(n)).await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let breaks: Vec<Value> = (1..=n)
        .map(|end_char| json!({"end_char":end_char,"pause_ms":(end_char % 2) as u32 * 10}))
        .collect();
    let body = json!({
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "revision_id": revision,
        "breaks": breaks,
    });
    assert!(body.to_string().len() > 64 * 1024);
    assert!(body.to_string().len() < 16 * 1024 * 1024);
    let (status, job) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "large-rules-key",
            &[],
            body,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap();
    let (status, _) = t
        .http
        .call_key(
            "POST",
            &format!("/jobs/{id}/retry"),
            "retry-extra-field",
            &[],
            json!({"attempt_no":1,"extra":true}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // A JSON body beyond the dedicated generate route cap is still rejected
    // with the shared payload-too-large envelope before parsing.
    let (status, error) = t
        .http
        .oversized_request(
            "POST",
            &format!("/sections/{section}/generate"),
            "oversized-generate",
            17 * 1024 * 1024 + 1,
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{error}");
    assert_eq!(error["error"]["code"], "PAYLOAD_TOO_LARGE");

    // A body below the 17 MiB route cap whose serialized Factory config
    // crosses 16 MiB (through the transcript field) reports the specific
    // configuration error instead of a generic validation failure.
    let long_ref =
        t.f.add_reference(4000, &"甲".repeat(2000), "长逐字稿")
            .await;
    let rel = format!("reference_voices/{}/{long_ref}.wav", t.f.user);
    let bytes = std::fs::read(
        t.f.w
            .files
            .resolve(&format!("reference_voices/{long_ref}.wav"))
            .unwrap(),
    )
    .unwrap();
    t.f.w.files.write_atomic(&rel, &bytes).unwrap();
    sqlx::query("UPDATE reference_voices SET file_path=? WHERE id=?")
        .bind(&rel)
        .bind(&long_ref)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let section2 = t.f.section("甲").await;
    let revision2: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section2)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let mut large = json!({
        "model_id": t.model,
        "reference_voice_id": long_ref,
        "revision_id": revision2,
        "readings": [{"start_char":0,"end_char":1,"spoken":"a"}],
    });
    let base_len = large.to_string().len();
    let target: usize = 16 * 1024 * 1024 - 3_000;
    let extra = target.saturating_sub(base_len) + 1;
    large["readings"][0]["spoken"] = json!("a".repeat(extra));
    assert!(large.to_string().len() > 16 * 1024 * 1024 - 4_000);
    assert!(large.to_string().len() < 16 * 1024 * 1024);
    let (status, error) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section2}/generate"),
            "config-too-large-key",
            &[],
            large,
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{error}");
    assert_eq!(error["error"]["code"], "FACTORY_CONFIG_TOO_LARGE");
    assert_eq!(t.count("tts_jobs").await, 1);
}

#[tokio::test]
async fn factory_publication_rechecks_boundaries_before_each_later_request() {
    // Cancel during the task lookup: no resource GET may be issued.
    let mut t = Trial::new().await;
    let (id, ready, _docs, _mp3) = ready_job(&mut t).await;
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    let lookup = t.server.next("GET").await;
    assert_eq!(lookup.part, None);
    let (status, _) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    lookup.reply(200, ready.clone());
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.drain(&ready).await;

    // Cancel after the audio and timeline downloads: quality is not fetched.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    let audio = t.server.next("GET").await;
    assert_eq!(audio.part.as_deref(), Some("audio"));
    audio.reply_bytes("audio/mpeg", mp3.clone());
    let timeline = t.server.next("GET").await;
    assert_eq!(timeline.part.as_deref(), Some("timeline"));
    let (status, _) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    timeline.reply_bytes("application/json", docs.timeline.as_bytes().to_vec());
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.drain(&ready).await;
}

#[tokio::test]
async fn factory_publication_blocking_copy_keeps_heartbeat_and_database_writable() {
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
    t.f.w.heartbeat_interval = std::time::Duration::from_millis(20);
    gate.arm();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    let owner = worker.id.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("copy stub reached");
    // This lease would expire without renewal while the blocking copy is paused.
    sqlx::query(
        "UPDATE tts_jobs SET lease_expires_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)+150 WHERE id=?",
    )
    .bind(&id)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    // Larger than the short lease and several heartbeat periods. The worker is
    // blocked in a copy scan but holds no SQLite writer transaction.
    tokio::time::sleep(std::time::Duration::from_millis(240)).await;
    let (lease_owner, lease_until): (String, i64) =
        sqlx::query_as("SELECT lease_owner,lease_expires_at_ms FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(lease_owner, owner);
    assert!(
        lease_until > crate::auth::now_ms() + 50_000,
        "heartbeat did not renew the lease during a blocking copy scan"
    );
    tokio::time::timeout(std::time::Duration::from_millis(500), async {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query("UPDATE tts_jobs SET updated_at_ms=updated_at_ms WHERE id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    })
    .await
    .expect("database remained writable during the blocking copy scan");
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;

    // Cancellation during the blocking copy is honored before artifacts or
    // media are prepared, and the confirmed remote result is scheduled for
    // cleanup without leaving a private copy behind.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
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
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("copy stub reached");
    let (status, canceled) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    let leftovers: Vec<_> = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    t.drain(&ready).await;
}

#[tokio::test]
async fn factory_publication_waits_for_media_lock_and_leaves_no_staging_debris() {
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
    gate.arm();
    // Hold the exclusive media guard while the worker prepares its private copy.
    let guard = t.f.w.files.deletion_guard().unwrap().unwrap();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("copy stub reached");
    gate.release();
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(!handle.is_finished());
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    drop(guard);
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    let leftovers: Vec<_> = std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    t.drain(&ready).await;
}

#[tokio::test]
async fn factory_publication_requests_recheck_lease_and_control_after_target_read() {
    // A lease expiring while the mounted CA/target is read must stop before the
    // next task lookup GET.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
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
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    t.f.w.recover().await.unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    t.drain(&ready).await;

    // A cancel arriving while the CA/target is read also stops before GET and
    // schedules remote cleanup for the confirmed ready result.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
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
    let (status, canceled) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    let _ = (docs, mp3);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_report_verification_keeps_database_writable_and_heartbeat_active() {
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.verify_gate = Some(gate.clone());
    t.f.w.heartbeat_interval = std::time::Duration::from_millis(20);
    gate.arm();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    let owner = worker.id.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("report preprocessing stub reached");
    sqlx::query(
        "UPDATE tts_jobs SET lease_expires_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)+150 WHERE id=?",
    )
    .bind(&id)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(240)).await;
    let (lease_owner, lease_until): (String, i64) =
        sqlx::query_as("SELECT lease_owner,lease_expires_at_ms FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(lease_owner, owner);
    assert!(lease_until > crate::auth::now_ms() + 50_000);
    tokio::time::timeout(std::time::Duration::from_millis(500), async {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query("UPDATE tts_jobs SET updated_at_ms=updated_at_ms WHERE id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    })
    .await
    .expect("database remained writable during report verification");
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;
}

fn stage_debris(t: &Trial) -> Vec<String> {
    std::fs::read_dir(t.f.w.files.stage_dir())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".owner")
        .collect()
}

#[tokio::test]
async fn factory_publication_same_target_rotation_reclaims_ready_result() {
    // Rotation while the private copy is in progress keeps the ready result
    // and lets the new credential publish it without any earlier DELETE.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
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
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("copy stub reached");
    let auth = t.rotate_secret_current().await;
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(a.get::<i64, _>("publish_failures"), 0);
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(stage_debris(&t).is_empty());
    t.publish_ready_with_auth(&id, &ready, &mp3, &docs, auth)
        .await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    t.cleanup_as(&ready, auth).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // Rotation after all preparation, while the publisher waits for the media
    // lock, also releases the ready attempt instead of committing with the
    // retired credential.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.copy_gate = Some(gate.clone());
    gate.arm();
    let guard = t.f.w.files.deletion_guard().unwrap().unwrap();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    t.reply_resources(&ready, &mp3, &docs).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("copy stub reached");
    gate.release();
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(!handle.is_finished());
    let auth = t.rotate_secret_current().await;
    drop(guard);
    handle.await.unwrap();
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(stage_debris(&t).is_empty());
    t.publish_ready_with_auth(&id, &ready, &mp3, &docs, auth)
        .await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    t.cleanup_as(&ready, auth).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // An old lookup reply that arrives after rotation is discarded before the
    // first resource GET and publication resumes under the new credential.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    let lookup = t.server.next("GET").await;
    assert_eq!(lookup.part, None);
    let old_auth = lookup.auth_digest;
    let auth = t.rotate_secret_current().await;
    assert_ne!(auth, old_auth);
    lookup.reply(200, ready.clone());
    handle.await.unwrap();
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(stage_debris(&t).is_empty());
    t.publish_ready_with_auth(&id, &ready, &mp3, &docs, auth)
        .await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    t.cleanup_as(&ready, auth).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_old_credential_failure_preserves_ready_and_cancel_cleanup() {
    for cancel in [false, true] {
        let mut t = Trial::new().await;
        let (id, ready, docs, mp3) = ready_job(&mut t).await;
        let worker = t.f.w.clone();
        assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
        let job = id.clone();
        let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
        let lookup = t.server.next("GET").await;
        let old_auth = lookup.auth_digest;
        let auth = t.rotate_secret_current().await;
        assert_ne!(auth, old_auth);
        lookup.reply(401, json!({"code":"unauthorized"}));
        handle.await.unwrap();
        t.server.empty();
        let a = t.attempt(&id).await;
        assert_eq!(a.get::<&str, _>("status"), "retry_wait");
        assert_eq!(a.get::<&str, _>("phase"), "ready");
        assert!(a.get::<Option<&str>, _>("failure_code").is_none());
        assert_eq!(a.get::<i64, _>("publish_failures"), 0);
        assert_eq!(t.count("audio_renditions").await, 0);
        assert_eq!(t.count("tts_factory_reports").await, 0);
        assert_eq!(t.count("tts_factory_deletions").await, 0);
        let (_, view) = t
            .http
            .call("GET", &format!("/jobs/{id}"), None, Value::Null)
            .await;
        assert!(view["error_code"].is_null());
        if cancel {
            let (status, canceled) = t
                .http
                .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
                .await;
            assert_eq!(status, StatusCode::OK, "{canceled}");
            assert_eq!(canceled["status"], "canceled");
            assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
            assert_eq!(t.count("audio_renditions").await, 0);
            t.cleanup_as(&ready, auth).await;
            assert_eq!(t.count("tts_factory_deletions").await, 0);
        } else {
            t.publish_ready_with_auth(&id, &ready, &mp3, &docs, auth)
                .await;
            t.server.empty();
            assert_eq!(t.count("audio_renditions").await, 1);
            assert_eq!(t.count("tts_factory_reports").await, 1);
            t.cleanup_as(&ready, auth).await;
            assert_eq!(t.count("tts_factory_deletions").await, 0);
        }
    }
}

#[tokio::test]
async fn factory_publication_slow_staging_creation_rechecks_cancel_and_lease() {
    // Cancellation during slow staging creation stops before the audio GET.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.stage_gate = Some(gate.clone());
    gate.arm();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("staging stub reached");
    let (status, canceled) = t
        .http
        .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{canceled}");
    assert_eq!(canceled["status"], "canceled");
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions WHERE holds_slot=0").await, 1);
    assert!(stage_debris(&t).is_empty());
    let _ = (docs, mp3);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    // A lease lost during slow staging creation stops before the audio GET
    // and remains recoverable for a later publication.
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.stage_gate = Some(gate.clone());
    t.f.w.heartbeat_interval = std::time::Duration::from_secs(60);
    gate.arm();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("staging stub reached");
    sqlx::query(
        "UPDATE tts_jobs SET lease_expires_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)+80 WHERE id=?",
    )
    .bind(&id)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(140)).await;
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "ready");
    assert!(stage_debris(&t).is_empty());
    t.f.w.id = uuid::Uuid::new_v4().to_string();
    t.f.w.recover().await.unwrap();
    t.publish_ready(&id, &ready, &mp3, &docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_slow_staging_creation_keeps_heartbeat_and_rotation() {
    let mut t = Trial::new().await;
    let (id, ready, docs, mp3) = ready_job(&mut t).await;
    let gate = std::sync::Arc::new(crate::tts::worker::TestGate::new());
    t.f.w.stage_gate = Some(gate.clone());
    t.f.w.heartbeat_interval = std::time::Duration::from_millis(20);
    gate.arm();
    let worker = t.f.w.clone();
    let owner = worker.id.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), gate.entered())
        .await
        .expect("staging stub reached");
    sqlx::query(
        "UPDATE tts_jobs SET lease_expires_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)+150 WHERE id=?",
    )
    .bind(&id)
    .execute(&t.f.w.pool)
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(240)).await;
    let (lease_owner, lease_until): (String, i64) =
        sqlx::query_as("SELECT lease_owner,lease_expires_at_ms FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    assert_eq!(lease_owner, owner);
    assert!(
        lease_until > crate::auth::now_ms() + 50_000,
        "heartbeat did not renew the lease during slow staging creation"
    );
    tokio::time::timeout(std::time::Duration::from_millis(500), async {
        let mut tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query("UPDATE tts_jobs SET updated_at_ms=updated_at_ms WHERE id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    })
    .await
    .expect("database remained writable during slow staging creation");
    let auth = t.rotate_secret_current().await;
    gate.release();
    handle.await.unwrap();
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert!(a.get::<Option<&str>, _>("failure_code").is_none());
    assert_eq!(a.get::<i64, _>("publish_failures"), 0);
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(stage_debris(&t).is_empty());
    t.publish_ready_with_auth(&id, &ready, &mp3, &docs, auth)
        .await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    t.cleanup_as(&ready, auth).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_publication_precheck_covers_both_audio_copies_and_resumes_after_space_released() {
    let mut t = Trial::new().await;
    let (id, ready, _docs, mp3) = ready_job(&mut t).await;
    let parts = &ready["result"]["parts"];
    let audio = parts["audio"]["bytes"].as_u64().unwrap();
    let timeline = parts["timeline"]["bytes"].as_u64().unwrap();
    let quality = parts["quality"]["bytes"].as_u64().unwrap();
    let single = audio + timeline + quality;
    let peak = single + audio;
    assert!(single < peak);
    let free = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(peak - 1));
    t.f.w.available_override = Some(free.clone());
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
    let job = id.clone();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    t.reply_ready_lookup(&ready).await;
    handle.await.unwrap();
    // Space enough for one stream but not both copies: no resource GET and no
    // remote deletion.
    t.server.empty();
    let a = t.attempt(&id).await;
    assert_eq!(a.get::<&str, _>("status"), "retry_wait");
    assert_eq!(a.get::<&str, _>("phase"), "ready");
    assert_eq!(
        a.get::<Option<&str>, _>("error_code"),
        Some("FACTORY_STORAGE")
    );
    assert_eq!(t.count("audio_renditions").await, 0);
    assert_eq!(t.count("tts_factory_reports").await, 0);
    assert_eq!(t.count("tts_factory_deletions").await, 0);
    assert!(stage_debris(&t).is_empty());
    // Releasing exactly enough space resumes the same ready result.
    free.store(peak, std::sync::atomic::Ordering::Relaxed);
    t.publish_ready(&id, &ready, &mp3, &_docs).await;
    t.server.empty();
    assert_eq!(t.count("audio_renditions").await, 1);
    assert_eq!(t.count("tts_factory_reports").await, 1);
    t.drain(&ready).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);
}

#[tokio::test]
async fn factory_reading_phonetic_null_matches_omission_and_historical_rows() {
    let mut t = Trial::new().await;
    let section = t.f.section(synthetic::TEXT).await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let path = format!("/sections/{section}/generate");
    let (status, job) = t
        .http
        .call_key(
            "POST",
            &path,
            "phonetic-null",
            &[],
            json!({
                "model_id":t.model,
                "reference_voice_id":t.reference,
                "revision_id":revision,
                "readings":[{"start_char":0,"end_char":1,"spoken":"甲","phonetic":null}],
                "breaks":[],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let stored: String = sqlx::query_scalar("SELECT readings FROM tts_factory_jobs WHERE job_id=?")
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&stored).unwrap(),
        json!([{"start_char":0,"end_char":1,"spoken":"甲"}])
    );
    // Historical rows written with an explicit null must still rebuild with
    // the same canonical config hash and upload.
    sqlx::query("UPDATE tts_factory_jobs SET readings=? WHERE job_id=?")
        .bind(json!([{"start_char":0,"end_char":1,"spoken":"甲","phonetic":null}]).to_string())
        .bind(&id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let task = t.submit(&id).await;
    assert_eq!(t.attempt(&id).await.get::<&str, _>("phase"), "poll");
    t.f.control(&id, "cancel").await;
    t.drain(&task).await;
    assert_eq!(t.count("tts_factory_deletions").await, 0);

    let section = t.f.section("戊己").await;
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
            .bind(&section)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    let path = format!("/sections/{section}/generate");
    let (status, omitted) = t
        .http
        .call_key(
            "POST",
            &path,
            "phonetic-omitted",
            &[],
            json!({
                "model_id":t.model,
                "reference_voice_id":t.reference,
                "revision_id":revision,
                "readings":[{"start_char":0,"end_char":1,"spoken":"戊"}],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{omitted}");
    let before = t.count("tts_jobs").await;
    for (i, phonetic) in [json!(1), json!("")].into_iter().enumerate() {
        let (status, _) = t
            .http
            .call_key(
                "POST",
                &path,
                &format!("phonetic-invalid-{i}"),
                &[],
                json!({
                    "model_id":t.model,
                    "reference_voice_id":t.reference,
                    "revision_id":revision,
                    "readings":[{"start_char":0,"end_char":1,"spoken":"戊","phonetic":phonetic}],
                }),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(t.count("tts_jobs").await, before);
    }
}

#[tokio::test]
async fn factory_batch_2163_auto_split_preflight_order_and_mixed_retry() {
    let mut t = Trial::new().await;
    let book: String = sqlx::query_scalar("SELECT id FROM books LIMIT 1")
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let chapter: String = sqlx::query_scalar("SELECT id FROM chapters WHERE book_id=? LIMIT 1")
        .bind(&book)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    // Bulk-create 2,163 sections cleanly in one transaction so deferred FKs resolve.
    let mut seed_tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM sections WHERE chapter_id=?")
        .bind(&chapter)
        .execute(&mut *seed_tx)
        .await
        .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<2162)
         INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         SELECT printf('fac-s-%04d',n.x),?,printf('第%d节',n.x+1),n.x,printf('fac-r-%04d',n.x),1,1 FROM n",
    )
    .bind(&chapter)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<2162)
         INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         SELECT printf('fac-r-%04d',n.x),printf('fac-s-%04d',n.x),1,'甲乙丙丁',4,?,'paste',?,1 FROM n",
    )
    .bind("0".repeat(64))
    .bind(&t.f.user)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    seed_tx.commit().await.unwrap();
    let input = json!({
        "scope": {"kind": "book"},
        "skip_existing": true,
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "options": {"speed": 1.0}
    });
    // 1. Invalid Factory text at section #2,050 fails in preflight with ZERO dirty rows.
    sqlx::query("UPDATE section_revisions SET text='甲乙[丙' WHERE id='fac-r-2050'")
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let (status, bad) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch"),
            "fac-2163-preflight-fail",
            &[],
            input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(bad["error"]["code"], "FACTORY_SECTION_INVALID");
    assert_eq!(bad["error"]["diagnostic"]["section_id"], "fac-s-2050");
    assert_eq!(bad["error"]["diagnostic"]["revision_id"], "fac-r-2050");
    assert_eq!(t.count("tts_batches").await, 0);
    assert_eq!(t.count("tts_jobs").await, 0);

    // 2. Fix section #2,050: preview returns 2,163, single POST auto-splits 2,000 + 163.
    sqlx::query("UPDATE section_revisions SET text='甲乙丙丁' WHERE id='fac-r-2050'")
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let (status, preview) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch/preview"),
            "fac-2163-preview",
            &[],
            input.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["will_queue"], 2163);

    let chunk_sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let record = chunk_sizes.clone();
    let _hook = crate::tts::queue::batches::test_hooks::install(
        "fac-2163-submit",
        std::sync::Arc::new(move |ev| {
            record.lock().unwrap().push(ev.inserted_in_tx);
            Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::Continue })
        }),
    );
    let (status, submitted) = t
        .http
        .call_key(
            "POST",
            &format!("/books/{book}/generate-batch"),
            "fac-2163-submit",
            &[],
            input,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{submitted}");
    assert_eq!(submitted["queued"], 2163);
    assert_eq!(submitted["chunks"], 2);
    assert_eq!(*chunk_sizes.lock().unwrap(), vec![2000, 163]);
    assert_eq!(t.count("tts_batches").await, 1);
    assert_eq!(t.count("tts_jobs").await, 2163);
    let batch = submitted["batch_id"].as_str().unwrap().to_owned();
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT id, batch_ordinal, queue_rank FROM tts_jobs WHERE batch_id=? ORDER BY batch_ordinal",
    )
    .bind(&batch)
    .fetch_all(&t.f.w.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2163);
    for (i, (_, ord, rank)) in rows.iter().enumerate() {
        assert_eq!(*ord, i as i64);
        assert_eq!(*rank, rows[0].2 + i as i64);
    }

    // 3. Large queue reorder (>64 KiB payload) succeeds with 200 OK instead of 413.
    let standalone = t.f.add("独立前置任务").await;
    let (_, q_before) = t.http.call("GET", "/queue", None, Value::Null).await;
    let order_version = q_before["order_version"].as_str().unwrap().to_owned();
    let mut new_order = vec![standalone.clone()];
    new_order.extend(rows.iter().map(|(id, _, _)| id.clone()));
    let order_body = json!({
        "scope": "units",
        "expected_order": order_version,
        "job_ids": new_order,
    });
    assert!(order_body.to_string().len() > 64 * 1024);
    let (status, q_after) = t.http.call("PUT", "/queue/order", None, order_body).await;
    assert_eq!(status, StatusCode::OK, "{q_after}");
    assert_eq!(q_after["active"][0]["id"], standalone);
    assert_eq!(q_after["active"][1]["id"], rows[0].0);

    // 4. Unified /batches/{id}/retry handles mixed Factory failures across >24h retention.
    let now = crate::auth::now_ms();
    let old_finished = now - 3 * 86_400_000;
    sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=? WHERE batch_id=?")
        .bind(old_finished)
        .bind(&batch)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let j_reusable = &rows[0].0;
    let j_expired = &rows[1].0;
    let j_retired = &rows[2].0;
    let j_oversize = &rows[3].0;
    let j_dup = &rows[4].0;
    for id in [j_reusable, j_expired, j_retired, j_oversize, j_dup] {
        sqlx::query("UPDATE tts_jobs SET status='failed',error_code='FACTORY_QUALITY',error_message='失败',finished_at_ms=? WHERE id=?")
            .bind(old_finished)
            .bind(id)
            .execute(&t.f.w.pool)
            .await
            .unwrap();
    }
    let parent_reusable: String =
        sqlx::query_scalar("SELECT task_id FROM tts_factory_attempts WHERE job_id=? AND current=1")
            .bind(j_reusable)
            .fetch_one(&t.f.w.pool)
            .await
            .unwrap();
    sqlx::query("UPDATE tts_factory_attempts SET phase='reusable',expected_sha256='req-sha',request_sha256='req-sha',reuse_until_ms=?,reclaim_after_ms=? WHERE job_id=? AND current=1")
        .bind(now + 3_600_000).bind(now + 3_600_000).bind(j_reusable)
        .execute(&t.f.w.pool).await.unwrap();
    sqlx::query("UPDATE tts_factory_attempts SET phase='reusable',expected_sha256='req-sha',request_sha256='req-sha',reuse_until_ms=?,reclaim_after_ms=? WHERE job_id=? AND current=1")
        .bind(now - 1000).bind(now - 1000).bind(j_expired)
        .execute(&t.f.w.pool).await.unwrap();
    sqlx::query("UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=? AND current=1")
        .bind(j_retired)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_factory_attempts SET phase='ready',expected_sha256='req-sha',request_sha256='req-sha',resource_id='res-1',failure_code='FACTORY_OVERSIZE' WHERE job_id=? AND current=1")
        .bind(j_oversize).execute(&t.f.w.pool).await.unwrap();
    sqlx::query("UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=? AND current=1")
        .bind(j_dup)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    // Create an active duplicate Factory job for j_dup's section so j_dup must be skipped.
    let (status, _) = t
        .http
        .call_key(
            "POST",
            "/sections/fac-s-0004/generate",
            "dup-single-fac",
            &[],
            json!({
                "model_id": t.model,
                "reference_voice_id": t.reference,
                "options": {"speed": 1.0}
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, retried) = t
        .http
        .call(
            "POST",
            &format!("/batches/{batch}/retry"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(t.f.status(j_reusable).await, "queued");
    assert_eq!(t.f.status(j_expired).await, "queued");
    assert_eq!(t.f.status(j_retired).await, "queued");
    assert_eq!(t.f.status(j_oversize).await, "failed");
    assert_eq!(t.f.status(j_dup).await, "failed");
    // Reusable failure took Tier 1 (retry_of preserved); expired & retired took Tier 2 (retry_full, retry_of NULL).
    let a_reusable = t.attempt(j_reusable).await;
    assert_eq!(a_reusable.get::<i64, _>("attempt_no"), 2);
    assert_eq!(
        a_reusable.get::<Option<String>, _>("retry_of").as_deref(),
        Some(parent_reusable.as_str())
    );
    let a_expired = t.attempt(j_expired).await;
    assert_eq!(a_expired.get::<i64, _>("attempt_no"), 2);
    assert!(a_expired.get::<Option<String>, _>("retry_of").is_none());
    let a_retired = t.attempt(j_retired).await;
    assert_eq!(a_retired.get::<i64, _>("attempt_no"), 2);
    assert!(a_retired.get::<Option<String>, _>("retry_of").is_none());
    assert_eq!(retried["batches"][0]["id"], batch);
    assert_eq!(retried["batches"][0]["active_count"], 3);
    assert_eq!(retried["batches"][0]["failed"], 2);
}

#[tokio::test]
async fn factory_batch_mid_flight_2050_invalid_frozen_recovery_and_partial_error_replay() {
    // Part A: Editing section #2050 to a new Factory-invalid revision after chunk 1
    // still completes chunk 2 cleanly using the frozen revision from tx1.
    let mut t = Trial::new().await;
    let book: String = sqlx::query_scalar("SELECT id FROM books LIMIT 1")
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let chapter: String = sqlx::query_scalar("SELECT id FROM chapters WHERE book_id=? LIMIT 1")
        .bind(&book)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
    let mut seed_tx = t.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM sections WHERE chapter_id=?")
        .bind(&chapter)
        .execute(&mut *seed_tx)
        .await
        .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<2162)
         INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         SELECT printf('fac2-s-%04d',n.x),?,printf('第%d节',n.x+1),n.x,printf('fac2-r-%04d',n.x),1,1 FROM n",
    )
    .bind(&chapter)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<2162)
         INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         SELECT printf('fac2-r-%04d',n.x),printf('fac2-s-%04d',n.x),1,'甲乙丙丁',4,?,'paste',?,1 FROM n",
    )
    .bind("0".repeat(64))
    .bind(&t.f.user)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    seed_tx.commit().await.unwrap();

    let input = json!({
        "scope": {"kind": "book"},
        "skip_existing": false,
        "model_id": t.model,
        "reference_voice_id": t.reference,
        "options": {"speed": 1.0}
    });
    let pool_a = t.f.w.pool.clone();
    let user_a = t.f.user.clone();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install(
            "fac-2050-new-rev-invalid",
            std::sync::Arc::new(move |ev| {
                let pool = pool_a.clone();
                let user = user_a.clone();
                Box::pin(async move {
                    if ev.chunk_index == 0 {
                        sqlx::query(
                            "INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
                             VALUES('fac2-r-2050-bad','fac2-s-2050',2,'甲乙[丙',4,?,'paste',?,2)",
                        )
                        .bind("1".repeat(64))
                        .bind(&user)
                        .execute(&pool)
                        .await
                        .unwrap();
                        sqlx::query("UPDATE sections SET current_revision_id='fac2-r-2050-bad' WHERE id='fac2-s-2050'")
                            .execute(&pool)
                            .await
                            .unwrap();
                    }
                    crate::tts::queue::batches::test_hooks::HookAction::Continue
                })
            }),
        );
        let (status, ok_body) = t
            .http
            .call_key(
                "POST",
                &format!("/books/{book}/generate-batch"),
                "fac-2050-new-rev-invalid",
                &[],
                input.clone(),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{ok_body}");
        assert_eq!(ok_body["queued"], 2163);
        assert_eq!(ok_body["chunks"], 2);
        let rev_2050: String = sqlx::query_scalar(
            "SELECT section_revision_id FROM tts_jobs WHERE batch_id=? AND section_id='fac2-s-2050'",
        )
        .bind(ok_body["batch_id"].as_str().unwrap())
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
        assert_eq!(rev_2050, "fac2-r-2050");
    }

    // Part B: Unrecoverable deterministic 422 on chunk 2 (mutating the frozen revision
    // row itself after chunk 1 commits) finalizes chunk 1, persists a replayable 422
    // containing batch_id, and replaying with skip_existing=false NEVER duplicates jobs.
    let mut t2 = Trial::new().await;
    let book2: String = sqlx::query_scalar("SELECT id FROM books LIMIT 1")
        .fetch_one(&t2.f.w.pool)
        .await
        .unwrap();
    let chapter2: String = sqlx::query_scalar("SELECT id FROM chapters WHERE book_id=? LIMIT 1")
        .bind(&book2)
        .fetch_one(&t2.f.w.pool)
        .await
        .unwrap();
    let mut seed_tx2 = t2.f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM sections WHERE chapter_id=?")
        .bind(&chapter2)
        .execute(&mut *seed_tx2)
        .await
        .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<2162)
         INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         SELECT printf('fac3-s-%04d',n.x),?,printf('第%d节',n.x+1),n.x,printf('fac3-r-%04d',n.x),1,1 FROM n",
    )
    .bind(&chapter2)
    .execute(&mut *seed_tx2)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<2162)
         INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         SELECT printf('fac3-r-%04d',n.x),printf('fac3-s-%04d',n.x),1,'甲乙丙丁',4,?,'paste',?,1 FROM n",
    )
    .bind("0".repeat(64))
    .bind(&t2.f.user)
    .execute(&mut *seed_tx2)
    .await
    .unwrap();
    seed_tx2.commit().await.unwrap();

    let input2 = json!({
        "scope": {"kind": "book"},
        "skip_existing": false,
        "model_id": t2.model,
        "reference_voice_id": t2.reference,
        "options": {"speed": 1.0}
    });
    let pool_b = t2.f.w.pool.clone();
    let key_b = "fac-2050-corrupt-partial";
    let (status, err_body) = {
        let _hook = crate::tts::queue::batches::test_hooks::install(
            key_b,
            std::sync::Arc::new(move |ev| {
                let pool = pool_b.clone();
                Box::pin(async move {
                    if ev.chunk_index == 0 {
                        sqlx::query(
                            "UPDATE section_revisions SET text='甲乙[丙' WHERE id='fac3-r-2050'",
                        )
                        .execute(&pool)
                        .await
                        .unwrap();
                    }
                    crate::tts::queue::batches::test_hooks::HookAction::Continue
                })
            }),
        );
        t2.http
            .call_key(
                "POST",
                &format!("/books/{book2}/generate-batch"),
                key_b,
                &[],
                input2.clone(),
            )
            .await
    };
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{err_body}");
    assert_eq!(err_body["error"]["code"], "FACTORY_SECTION_INVALID");
    assert_eq!(err_body["error"]["diagnostic"]["section_id"], "fac3-s-2050");
    let partial_batch_id = err_body["error"]["batch_id"]
        .as_str()
        .expect("partial 422 must include committed batch_id")
        .to_owned();
    assert_eq!(t2.count("tts_batches").await, 1);
    assert_eq!(t2.count("tts_jobs").await, 2000);
    let state: String = sqlx::query_scalar("SELECT admission_state FROM tts_batches WHERE id=?")
        .bind(&partial_batch_id)
        .fetch_one(&t2.f.w.pool)
        .await
        .unwrap();
    assert_eq!(state, "committed");
    // Replaying with the same key and skip_existing=false MUST replay the persisted 422
    // with batch_id and create ZERO duplicate jobs, even if chunk 1 jobs already finished.
    sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=1 WHERE batch_id=?")
        .bind(&partial_batch_id)
        .execute(&t2.f.w.pool)
        .await
        .unwrap();
    let (replay_status, replay_body) = t2
        .http
        .call_key(
            "POST",
            &format!("/books/{book2}/generate-batch"),
            key_b,
            &[],
            input2.clone(),
        )
        .await;
    assert_eq!(
        replay_status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{replay_body}"
    );
    assert_eq!(replay_body, err_body);
    assert_eq!(t2.count("tts_batches").await, 1);
    assert_eq!(t2.count("tts_jobs").await, 2000);
    // Reusing the same key with a different request body is rejected with IDEMPOTENCY_KEY_REUSED.
    let mut changed = input2;
    changed["skip_existing"] = json!(true);
    let (reused_status, reused_body) = t2
        .http
        .call_key(
            "POST",
            &format!("/books/{book2}/generate-batch"),
            key_b,
            &[],
            changed,
        )
        .await;
    assert_eq!(
        reused_status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{reused_body}"
    );
    assert_eq!(reused_body["error"]["code"], "IDEMPOTENCY_KEY_REUSED");
}

#[tokio::test]
async fn factory_batch_pending_control_fences_claimed_post_and_final_publication() {
    use crate::tts::worker::{PublicationCheckpoints, TestGate};
    use std::sync::Arc;
    for (action, expected) in [("cancel", "canceled"), ("pause", "paused")] {
        for publishing in [false, true] {
            let mut t = Trial::new().await;
            let gate = Arc::new(TestGate::new());
            let checkpoint = Arc::new(PublicationCheckpoints::default());
            let (id, ready) = if publishing {
                let (id, ready, docs, mp3) = ready_job(&mut t).await;
                t.f.w.publication_checkpoints = Some(checkpoint.clone());
                (id, Some((ready, docs, mp3)))
            } else {
                gate.arm();
                t.f.w.boundary_gate = Some(gate.clone());
                (t.add().await, None)
            };
            let batch = t.f.seed_control_tail(&id).await;
            let worker = t.f.w.clone();
            assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id.as_str()));
            let job = id.clone();
            let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
            tokio::time::timeout(std::time::Duration::from_secs(15), async {
                if let Some((ready, docs, mp3)) = &ready {
                    t.reply_ready_lookup(ready).await;
                    t.reply_resources(ready, mp3, docs).await;
                    checkpoint.before.notified().await;
                } else {
                    gate.entered().await;
                }
            })
            .await
            .unwrap();
            t.f.interrupt_control(&mut t.http, &batch, action).await;
            assert_eq!(t.f.status(&id).await, "running");
            checkpoint.enter.notify_one();
            gate.release();
            tokio::time::timeout(std::time::Duration::from_secs(8), handle)
                .await
                .unwrap()
                .unwrap();
            t.server.empty();
            assert_eq!(t.f.status(&id).await, expected);
            if !publishing {
                assert_eq!(t.attempt(&id).await.get::<i64, _>("dispatch"), 0);
            }
            assert_eq!(t.count("tts_factory_reports").await, 0);
            assert_eq!(t.count("audio_renditions").await, 0);
            assert!(stage_debris(&t).is_empty());
            t.f.w.recover().await.unwrap();
            assert_eq!(t.f.status(&id).await, expected);
        }
    }
}
