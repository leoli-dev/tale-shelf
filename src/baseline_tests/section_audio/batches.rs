use super::*;
use crate::baseline_tests::queue_contracts::call;
use sqlx::Row;
fn group_jobs(view: &Value) -> Vec<&Value> {
    view["batches"][0]["job_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| {
            ["active", "recent", "batch_history"]
                .iter()
                .flat_map(|key| view[key].as_array().unwrap())
                .find(|job| job["id"] == *id)
                .unwrap()
        })
        .collect()
}

#[tokio::test]
async fn batch_duplicate_candidate_pages_preserve_exact_normalized_match() {
    let a = AudioFixture::new().await;
    let job = a.generate("candidate-seed").await;
    sqlx::query("UPDATE tts_jobs SET id='zz-exact-match' WHERE id=?")
        .bind(job["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<260) INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) SELECT printf('candidate-%03d',n.x),j.owner_id,j.kind,j.book_id,j.section_id,j.section_revision_id,j.provider_id,j.model_key,j.voice_key,json_set(j.options_json,'$.speed',0.5+n.x/1000.0),'queued',n.x,1,1 FROM n CROSS JOIN tts_jobs j WHERE j.id='zz-exact-match'")
        .execute(&a.f.pool).await.unwrap();
    let mut input = a.batch_input().await;
    input["skip_existing"] = json!(false);
    let preview = a.preview(input).await;
    assert_eq!(preview["will_queue"], 0);
    assert_eq!(preview["already_queued"], 1);
    assert_eq!(preview["skipped"], 0);
    assert_eq!(preview["total_chars"], 0);
}
#[tokio::test]
async fn batch_json_limits_and_content_type_are_enforced_before_admission() {
    let a = AudioFixture::new().await;
    for suffix in ["generate-batch", "generate-batch/preview"] {
        for (content_type, body, expected) in [
            (
                Some("application/json"),
                " ".repeat(256 * 1024 + 1),
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
            (
                None,
                a.batch_input().await.to_string(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ),
        ] {
            let mut request = Request::builder()
                .method("POST")
                .uri(format!("/api/v1/books/{}/{suffix}", a.b))
                .header("cookie", &a.c)
                .header("x-csrf-token", &a.t)
                .header("origin", "https://localhost")
                .header("idempotency-key", "bounded-json");
            if let Some(content_type) = content_type {
                request = request.header("content-type", content_type);
            }
            let response =
                a.f.app
                    .clone()
                    .oneshot(request.body(Body::from(body)).unwrap())
                    .await
                    .unwrap();
            assert_eq!(response.status(), expected);
        }
    }
    assert_eq!(a.count("tts_jobs").await, 0);
    assert_eq!(a.count("tts_batches").await, 0);
}
#[tokio::test]
async fn batch_large_book_bounded_eligible_text_and_index_plans() {
    let a = AudioFixture::new().await;
    let ids = a.add_sections(4096).await;
    let large = "正文".repeat(250_000);
    for id in ids.iter().take(16).chain(ids.last()) {
        sqlx::query("UPDATE section_revisions SET text=?,char_count=500000 WHERE section_id=?")
            .bind(&large)
            .bind(id)
            .execute(&a.f.pool)
            .await
            .unwrap();
    }
    let audio = a.audio(&a.r, 1).await;
    sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) SELECT s.id, a.book_id,s.id,s.current_revision_id,a.provider_kind,a.provider_label,a.model_key,a.model_display_name,a.voice_key,a.voice_display_name,a.options_json,'audio/synthetic-'||s.id||'.mp3',a.byte_size,a.duration_ms,a.chunk_map_json,a.created_by,1 FROM sections s CROSS JOIN audio_renditions a WHERE a.id=? AND s.id IN (SELECT value FROM json_each(?))")
        .bind(audio).bind(serde_json::to_string(&ids[..16]).unwrap()).execute(&a.f.pool).await.unwrap();
    let preview = a.preview(a.batch_input().await).await;
    assert_eq!(preview["skipped"], 17);
    assert_eq!(preview["will_queue"], 4080);
    assert_eq!(preview["total_chars"], 500_000 + 4079 * 4);
    let chunk_sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let recorded = chunk_sizes.clone();
    let _hook = crate::tts::queue::batches::test_hooks::install(
        "large-auto-split",
        std::sync::Arc::new(move |ev| {
            recorded.lock().unwrap().push(ev.inserted_in_tx);
            Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::Continue })
        }),
    );
    let (status, submitted) = a.batch(a.batch_input().await, "large-auto-split").await;
    assert_eq!(status, StatusCode::CREATED, "{submitted}");
    assert_eq!(submitted["queued"], 4080);
    assert_eq!(submitted["skipped"], 17);
    assert_eq!(submitted["already_queued"], 0);
    assert_eq!(submitted["chunks"], 3);
    assert_eq!(*chunk_sizes.lock().unwrap(), vec![2000, 2000, 80]);
    assert_eq!(a.count("tts_jobs").await, 4080);
    assert_eq!(a.count("tts_batches").await, 1);
    for (name, sql, expected) in [
        ("explicit IDs", "EXPLAIN QUERY PLAN SELECT s.id FROM json_each('[\"section\"]') selected CROSS JOIN sections s ON s.id=selected.value JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id='book' AND (c.position,c.id,s.position,s.id)>(-1,'',-1,'') ORDER BY c.position,c.id,s.position,s.id LIMIT 128", "sqlite_autoindex_sections_1"),
        ("audio", "EXPLAIN QUERY PLAN SELECT 1 FROM audio_renditions WHERE section_id='s' AND section_revision_id='r'", "audio_renditions_revision"),
        ("duplicate", "EXPLAIN QUERY PLAN SELECT id,options_json FROM tts_jobs WHERE owner_id='u' AND section_revision_id IN (SELECT value FROM json_each('[]')) AND provider_id='p' AND model_key='m' AND voice_key='v' AND status IN ('queued','running','paused','retry_wait') AND (section_revision_id,id)>('','') ORDER BY section_revision_id,id LIMIT 128", "tts_jobs_exact_active"),
        ("visible metadata", "EXPLAIN QUERY PLAN SELECT b.id,b.label,b.created_at_ms FROM json_each('[]') visible CROSS JOIN tts_batches b ON b.id=visible.value WHERE b.owner_id='u' ORDER BY b.created_at_ms,b.id", "sqlite_autoindex_tts_batches_1"),
    ] {
        let plan = sqlx::query(sql).fetch_all(&a.f.pool).await.unwrap().iter().map(|r|r.get::<String,_>("detail")).collect::<Vec<_>>().join("; ");
        println!("{name}: {plan}");
        assert!(plan.contains(expected), "{name}: {plan}");
    }
}
#[tokio::test]
async fn batch_maintenance_retains_mixed_ages_retry_accounting_audio_and_replay() {
    let a = AudioFixture::new().await;
    a.add_sections(1).await;
    let input = a.batch_input().await;
    let (_, admission) = a.batch(input.clone(), "retained-replay").await;
    let batch = admission["batch_id"].as_str().unwrap();
    let jobs = a.batch_jobs(batch).await;
    let first = jobs[0]["id"].as_str().unwrap();
    let second = jobs[1]["id"].as_str().unwrap();
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(first));
    worker.execute(first).await.unwrap();
    let audio = a.list().await;
    let rendition = audio["effective_rendition_id"].as_str().unwrap();
    sqlx::query("UPDATE tts_jobs SET finished_at_ms=1 WHERE id=?")
        .bind(first)
        .execute(&a.f.pool)
        .await
        .unwrap();
    a.call("POST", &format!("/batches/{batch}/pause"), Value::Null)
        .await;
    // The standalone policy is unchanged, even with an active batch.
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,finished_at_ms) SELECT 'old-standalone',owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,'completed',999,1,1,1 FROM tts_jobs WHERE id=?")
        .bind(first).execute(&a.f.pool).await.unwrap();
    worker.cleanup().await.unwrap();
    assert_eq!(a.count("tts_jobs").await, 2);
    assert_eq!(a.batch(input, "retained-replay").await.1, admission);
    assert_eq!(
        a.call("GET", "/queue", Value::Null).await.1["batches"][0]["job_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    a.call("POST", &format!("/batches/{batch}/cancel"), Value::Null)
        .await;
    worker.cleanup().await.unwrap();
    let view = a.call("GET", "/queue", Value::Null).await.1;
    assert_eq!(group_jobs(&view)[0]["status"], "completed");
    assert_eq!(group_jobs(&view)[1]["status"], "canceled");
    // A retry reactivates all retained members, including the old completion.
    a.call("POST", &format!("/jobs/{second}/retry"), Value::Null)
        .await;
    worker.cleanup().await.unwrap();
    assert_eq!(a.count("tts_jobs").await, 2);
    a.call("POST", &format!("/batches/{batch}/cancel"), Value::Null)
        .await;
    sqlx::query("UPDATE tts_jobs SET finished_at_ms=1 WHERE batch_id=?")
        .bind(batch)
        .execute(&a.f.pool)
        .await
        .unwrap();
    // One far-future group cannot starve unrelated expired rows or orphans.
    sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES('future-orphan',?,?,'空批次',9223372036854775807)")
        .bind(&a.u).bind(&a.b).execute(&a.f.pool).await.unwrap();
    worker.cleanup().await.unwrap();
    assert_eq!(a.count("tts_jobs").await, 0);
    assert_eq!(a.count("tts_batches").await, 0);
    assert_eq!(a.count("audio_renditions").await, 1);
    let file: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
        .bind(rendition)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert!(a.f.files.resolve(&file).unwrap().exists());
}

#[tokio::test]
async fn batch_preview_deferred_authenticated_snapshot_allows_independent_writer() {
    let a = AudioFixture::new().await;
    let state = crate::library::LibraryState {
        auth: auth::AuthState::new(a.f.pool.clone(), "https://localhost").unwrap(),
        files: a.f.files.clone(),
    };
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("origin", "https://localhost".parse().unwrap());
    headers.insert("cookie", a.c.parse().unwrap());
    headers.insert("x-csrf-token", a.t.parse().unwrap());
    let (mut reader, owner) = crate::library::begin_preview(&state, &headers)
        .await
        .unwrap();
    assert_eq!(owner, a.u);
    let original: String = sqlx::query_scalar("SELECT title FROM books WHERE id=?")
        .bind(&a.b)
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    let mut writer = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        a.f.pool.begin_with("BEGIN IMMEDIATE"),
    )
    .await
    .unwrap()
    .unwrap();
    sqlx::query("UPDATE books SET title='并发写入' WHERE id=?")
        .bind(&a.b)
        .execute(&mut *writer)
        .await
        .unwrap();
    writer.commit().await.unwrap();
    let held: String = sqlx::query_scalar("SELECT title FROM books WHERE id=?")
        .bind(&a.b)
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    assert_eq!(held, original);
    reader.rollback().await.unwrap();
    let path = format!("/books/{}/generate-batch/preview", a.b);
    assert_eq!(
        a.f.call("POST", &path, "", "", None, a.batch_input().await)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        a.f.call("POST", &path, &a.c, "", None, a.batch_input().await)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(a.preview(a.batch_input().await).await["will_queue"], 1);
}

#[tokio::test]
async fn batch_member_ordinal_survives_standalone_order_live_and_terminal_first() {
    for terminal in [false, true] {
        let a = AudioFixture::new().await;
        a.add_sections(1).await;
        let (_, admission) = a.batch(a.batch_input().await, "stable-members").await;
        let jobs = a.batch_jobs(admission["batch_id"].as_str().unwrap()).await;
        let first = jobs[0]["id"].as_str().unwrap();
        let second = jobs[1]["id"].as_str().unwrap();
        sqlx::query("UPDATE tts_jobs SET status=?,finished_at_ms=?,queue_rank=100 WHERE id=?")
            .bind(if terminal { "completed" } else { "running" })
            .bind(if terminal {
                Some(crate::auth::now_ms())
            } else {
                None
            })
            .bind(first)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let mut c = a.f.pool.acquire().await.unwrap();
        crate::tts::queue::set_order(&mut c, &a.u, &[second.to_owned()])
            .await
            .unwrap();
        let view = crate::tts::queue::views::queue(&mut c, &a.u).await.unwrap();
        assert_eq!(view["batches"][0]["job_ids"][0], first);
        assert_eq!(view["batches"][0]["job_ids"][1], second);
    }
}

#[tokio::test]
async fn batch_final_publication_pause_resume_checkpoint_releases_lease() {
    let a = AudioFixture::new().await;
    let (_, admission) = a
        .batch(a.batch_input().await, "publication-interleave")
        .await;
    let batch = admission["batch_id"].as_str().unwrap().to_owned();
    let jobs = a.batch_jobs(&batch).await;
    let id = jobs[0]["id"].as_str().unwrap().to_owned();
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let checkpoint = std::sync::Arc::new(crate::tts::worker::PublicationCheckpoints::default());
    worker.publication_checkpoints = Some(checkpoint.clone());
    worker.claim().await.unwrap();
    let w = worker.clone();
    let job = id.clone();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        checkpoint.before.notified(),
    )
    .await
    .unwrap();
    a.call("POST", &format!("/batches/{batch}/pause"), Value::Null)
        .await;
    checkpoint.enter.notify_one();
    checkpoint.locked.notified().await;
    // Resume is requested after final control observation, while the final
    // writer is held. It must wait for the pause's state/lease transition.
    let app = a.f.app.clone();
    let cookie = a.c.clone();
    let csrf = a.t.clone();
    let resume = tokio::spawn(async move {
        app.oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/batches/{batch}/resume"))
                .header("cookie", cookie)
                .header("x-csrf-token", csrf)
                .header("origin", "https://localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
    });
    tokio::task::yield_now().await;
    assert!(!resume.is_finished());
    checkpoint.apply.notify_one();
    task.await.unwrap();
    assert_eq!(resume.await.unwrap(), StatusCode::OK);
    let state: (String, Option<String>) =
        sqlx::query_as("SELECT status,lease_owner FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(state, ("queued".to_owned(), None));
    worker.publication_checkpoints = None;
    assert_eq!(worker.claim().await.unwrap(), Some(id.clone()));
    worker.execute(&id).await.unwrap();
    assert_eq!(
        a.call("GET", &format!("/jobs/{id}"), Value::Null).await.1["status"],
        "completed"
    );
    assert_eq!(a.count("audio_renditions").await, 1);
}
impl AudioFixture {
    async fn batch_input(&self) -> Value {
        {
            let mut input = self.selection(&self.m, "fake-low", json!({})).await;
            input["scope"] = json!({"kind":"book"});
            input["skip_existing"] = json!(true);
            input
        }
    }
    async fn batch(&self, input: Value, key: &str) -> (StatusCode, Value) {
        call(
            &self.f,
            &self.c,
            &self.t,
            "POST",
            &format!("/books/{}/generate-batch", self.b),
            Some(key),
            input,
        )
        .await
    }
    async fn preview(&self, input: Value) -> Value {
        let (s, v) = self
            .call(
                "POST",
                &format!("/books/{}/generate-batch/preview", self.b),
                input,
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
    async fn add_sections(&self, n: usize) -> Vec<String> {
        let chapter: String = sqlx::query_scalar("SELECT chapter_id FROM sections WHERE id=?")
            .bind(&self.s)
            .fetch_one(&self.f.pool)
            .await
            .unwrap();
        let mut tx = self.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let start: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(position),0)+1 FROM sections WHERE chapter_id=?",
        )
        .bind(&chapter)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let mut ids = Vec::new();
        for i in 0..n {
            let id = uuid::Uuid::new_v4().to_string();
            let rev = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                r#"
        INSERT INTO sections(id, chapter_id, position, title, current_revision_id, created_at_ms,
        updated_at_ms) VALUES(?,?,?,'批量测试节',?,1,1)
        "#,
            )
            .bind(&id)
            .bind(&chapter)
            .bind(start + i as i64)
            .bind(&rev)
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query(r#"
        INSERT INTO section_revisions(id, section_id, number, text, char_count, sha256, origin, created_by,
        created_at_ms) VALUES(?,?,1,'批量正文',4,?,'paste',?,1)
        "#)
            .bind(rev)
            .bind(&id)
            .bind("0".repeat(64))
            .bind(&self.u)
            .execute(&mut *tx)
            .await
            .unwrap();
            ids.push(id);
        }
        tx.commit().await.unwrap();
        ids
    }
    async fn batch_jobs(&self, id: &str) -> Vec<Value> {
        sqlx::query("SELECT * FROM tts_jobs WHERE batch_id=? ORDER BY queue_rank").bind(id).fetch_all(&self.f.pool).await.unwrap().iter().map(|r|json!({"id":r.get::<String,_>("id"),"section":r.get::<String,_>("section_id"),"revision":r.get::<String,_>("section_revision_id"),"rank":r.get::<i64,_>("queue_rank")})).collect()
    }
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&self.f.pool)
            .await
            .unwrap()
    }
}
#[tokio::test]
async fn batch_preview_counts_and_skip_existing() {
    let a = AudioFixture::new().await;
    let ids = a.add_sections(2).await;
    let job = a.generate("batch-existing").await;
    a.audio(&a.r, 1).await;
    // Audio exclusion wins even when the section also has an exact active job.
    let p = a.preview(a.batch_input().await).await;
    assert_eq!(
        p,
        json!({"will_queue":2,"skipped":1,"already_queued":0,"total_chars":8,"eta_seconds":null})
    );
    let mut input = a.batch_input().await;
    input["skip_existing"] = json!(false);
    let p = a.preview(input.clone()).await;
    assert_eq!(p["already_queued"], 1);
    assert_eq!(p["skipped"], 0);
    input["preset_id"] = a.selection(&a.m, "fake-high", json!({})).await["preset_id"].clone();
    assert_eq!(a.preview(input).await["will_queue"], 3);
    for status in ["queued", "running", "paused", "retry_wait"] {
        sqlx::query("UPDATE tts_jobs SET status=? WHERE id=?")
            .bind(status)
            .bind(job["id"].as_str().unwrap())
            .execute(&a.f.pool)
            .await
            .unwrap();
        let mut input = a.batch_input().await;
        input["skip_existing"] = json!(false);
        input["preset_id"] =
            a.selection(&a.m, "fake-low", json!({"speed":1.0})).await["preset_id"].clone();
        assert_eq!(a.preview(input).await["already_queued"], 1);
    }
    let current = a.edit().await;
    let p = a.preview(a.batch_input().await).await;
    assert_eq!(p["will_queue"], 3);
    assert_eq!(p["skipped"], 0);
    assert_eq!(p["already_queued"], 0);
    let mut input = a.batch_input().await;
    input["scope"] = json!({"kind":"sections","section_ids":[ids[1],a.s]});
    let (s, v) = a.batch(input, "batch-revisions").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let jobs = a.batch_jobs(v["batch_id"].as_str().unwrap()).await;
    assert_eq!(jobs[0]["revision"], current);
}
#[tokio::test]
async fn batch_creates_jobs_in_directory_order() {
    let a = AudioFixture::new().await;
    let ids = a.add_sections(3).await;
    let legacy = a.generate("single-tail").await;
    let mut input = a.batch_input().await;
    input["scope"] = json!({"kind":"sections","section_ids":[ids[2],ids[0],ids[1]]});
    let (s, v) = a.batch(input, "batch-order").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let jobs = a.batch_jobs(v["batch_id"].as_str().unwrap()).await;
    assert_eq!(
        jobs.iter()
            .map(|j| j["section"].as_str().unwrap().to_string())
            .collect::<Vec<_>>(),
        ids
    );
    let rank: i64 = sqlx::query_scalar("SELECT queue_rank FROM tts_jobs WHERE id=?")
        .bind(legacy["id"].as_str().unwrap())
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert!(jobs[0]["rank"].as_i64().unwrap() > rank);
    assert!(jobs
        .windows(2)
        .all(|j| j[1]["rank"].as_i64().unwrap() == j[0]["rank"].as_i64().unwrap() + 1));
    assert!(legacy["batch_id"].is_null());
    let before = a
        .call("GET", &format!("/books/{}/tts-defaults", a.b), Value::Null)
        .await
        .1;
    assert!(before["preset_id"].is_null());
    assert_eq!(before["is_explicit"], false);
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    for expected in std::iter::once(legacy["id"].as_str().unwrap())
        .chain(jobs.iter().map(|j| j["id"].as_str().unwrap()))
    {
        assert_eq!(worker.claim().await.unwrap().as_deref(), Some(expected));
        worker.execute(expected).await.unwrap();
    }
    assert_eq!(a.count("audio_renditions").await, 4);
    let audio = a.list().await;
    assert!(audio["effective_rendition_id"].is_string());
    let after = a
        .call("GET", &format!("/books/{}/tts-defaults", a.b), Value::Null)
        .await
        .1;
    assert_eq!(before, after);
}
#[tokio::test]
async fn batch_idempotency_and_submit_recomputes() {
    let a = AudioFixture::new().await;
    let input = a.batch_input().await;
    assert_eq!(a.preview(input.clone()).await["will_queue"], 1);
    a.generate("race-single").await;
    let (s, v) = a.batch(input.clone(), "empty-after-preview").await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"]["code"], "BATCH_NOTHING_TO_QUEUE");
    assert_eq!(a.count("tts_batches").await, 0);
    assert_eq!(a.count("idempotency_keys").await, 1);
    a.add_sections(1).await;
    let ((s, v), (s2, v2)) = tokio::join!(
        a.batch(input.clone(), "batch-replay"),
        a.batch(input.clone(), "batch-replay")
    );
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(s2, s);
    assert_eq!(v, v2);
    assert_eq!(v["queued"], 1);
    assert_eq!(v["already_queued"], 1);
    assert_eq!(a.count("tts_batches").await, 1);
    let mut changed = input.clone();
    changed["skip_existing"] = json!(false);
    assert_eq!(
        a.batch(changed, "batch-replay").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // Replay returns its original result even after the batch's members finish/cancel.
    a.call(
        "POST",
        &format!("/batches/{}/cancel", v["batch_id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(a.batch(input, "batch-replay").await.1, v);
}
#[tokio::test]
async fn batch_distinct_keys_serialize_and_partial_insert_rolls_back() {
    let a = AudioFixture::new().await;
    a.add_sections(2).await;
    let input = a.batch_input().await;
    let (x, y) = tokio::join!(
        a.batch(input.clone(), "race-key-one"),
        a.batch(input.clone(), "race-key-two")
    );
    assert!([x.0, y.0].contains(&StatusCode::CREATED));
    assert!([x.0, y.0].contains(&StatusCode::CONFLICT));
    assert_eq!(a.count("tts_jobs").await, 3);
    assert_eq!(a.count("tts_batches").await, 1);
    sqlx::query("DELETE FROM tts_jobs")
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM tts_batches")
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query(r#"
        CREATE TRIGGER synthetic_fail_second BEFORE INSERT ON tts_jobs WHEN (SELECT count(*) FROM tts_jobs)=1
        BEGIN SELECT RAISE(ABORT,'synthetic failure'); END
        "#)
    .execute(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(
        a.batch(input, "atomic-failure").await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(a.count("tts_jobs").await, 0);
    assert_eq!(a.count("tts_batches").await, 0);
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key='atomic-failure'")
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(n, 0);
}
#[tokio::test]
async fn batch_2000_standalone_order_compact_authoritative_response() {
    let a = AudioFixture::new().await;
    let sections = a.add_sections(1999).await;
    let generation = a.selection(&a.m, "fake-high", json!({})).await;
    let (s, first) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/sections/{}/generate", a.s),
        Some("first-ordinary"),
        generation.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, batch) = a
        .batch(a.batch_input().await, "full-between-ordinary")
        .await;
    assert_eq!(s, StatusCode::CREATED, "{batch}");
    assert_eq!(batch["queued"], 2000);
    let (s, second) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/sections/{}/generate", sections.last().unwrap()),
        Some("second-ordinary"),
        generation,
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let ids = json!([second["id"], first["id"]]);
    let (s, _) = a.call("PUT", "/queue/order", json!({"job_ids":ids})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY); // legacy exact permutation
                                                     // Paused batch members remain slots even though they are not claimable.
    sqlx::query("UPDATE tts_jobs SET status='paused' WHERE batch_id=? AND batch_ordinal%2=0")
        .bind(batch["batch_id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let members = a.batch_jobs(batch["batch_id"].as_str().unwrap()).await;
    let input = json!({"scope":"standalone","job_ids":ids}).to_string();
    assert_eq!(input.len(), 112);
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/queue/order")
                    .header("origin", "https://localhost")
                    .header("cookie", &a.c)
                    .header("x-csrf-token", &a.t)
                    .header("content-type", "application/json")
                    .body(Body::from(input))
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let view: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 8 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(view["active"].as_array().unwrap().len(), 2002);
    assert_eq!(view["active"][0]["id"], second["id"]);
    assert_eq!(view["active"][2001]["id"], first["id"]);
    assert_eq!(
        view["batches"][0]["job_ids"].as_array().unwrap().len(),
        2000
    );
    assert_eq!(
        a.batch_jobs(batch["batch_id"].as_str().unwrap()).await,
        members
    );
    let mut c = a.f.pool.acquire().await.unwrap();
    assert_eq!(
        crate::tts::queue::views::queue(&mut c, &a.u).await.unwrap(),
        view
    );
}

#[tokio::test]
async fn batch_limit_2000() {
    let a = AudioFixture::new().await;
    let ids = a.add_sections(2000).await;
    assert_eq!(a.preview(a.batch_input().await).await["will_queue"], 2001);
    // Exactly 2,000 sections commits in 1 transaction.
    let mut input = a.batch_input().await;
    input["scope"] = json!({"kind":"sections","section_ids":ids});
    let (s, v) = a.batch(input, "exactly-2000").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["queued"], 2000);
    assert_eq!(v["chunks"], 1);
    assert_eq!(a.count("tts_batches").await, 1);
    assert_eq!(a.count("tts_jobs").await, 2000);
    // Historical orphan metadata must not multiply member projection work.
    sqlx::query("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000) INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'history-'||x,?,?,'旧批次',x FROM n")
        .bind(&a.u).bind(&a.b).execute(&a.f.pool).await.unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,finished_at_ms,batch_id) SELECT 'old-job-'||b.id,j.owner_id,j.kind,j.book_id,j.section_id,j.section_revision_id,j.provider_id,j.model_key,j.voice_key,j.options_json,'completed',0,1,1,1,b.id FROM tts_batches b CROSS JOIN (SELECT * FROM tts_jobs LIMIT 1) j WHERE b.id LIKE 'history-%'").execute(&a.f.pool).await.unwrap();
    let mut connection = a.f.pool.acquire().await.unwrap();
    let started = std::time::Instant::now();
    let queue = crate::tts::queue::views::queue(&mut connection, &a.u)
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(queue["batches"].as_array().unwrap().len(), 1);
    assert_eq!(
        queue["batches"][0]["job_ids"].as_array().unwrap().len(),
        2000
    );
    assert_eq!(queue["active"][1999]["position"], 2000);
    println!(
        "batch polling: 2000 members, 10000 historical groups, {} ms, {} response bytes",
        elapsed.as_millis(),
        queue.to_string().len()
    );
    assert!(elapsed < std::time::Duration::from_secs(10));
    // 2,001 sections auto-splits into 2 transactions (2,000 + 1) under one logical batch.
    let b = AudioFixture::new().await;
    b.add_sections(2000).await;
    let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let recorded = sizes.clone();
    let _hook = crate::tts::queue::batches::test_hooks::install(
        "split-2001",
        std::sync::Arc::new(move |ev| {
            recorded.lock().unwrap().push(ev.inserted_in_tx);
            Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::Continue })
        }),
    );
    let (s, v) = b.batch(b.batch_input().await, "split-2001").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["queued"], 2001);
    assert_eq!(v["chunks"], 2);
    assert_eq!(*sizes.lock().unwrap(), vec![2000, 1]);
    assert_eq!(b.count("tts_batches").await, 1);
    assert_eq!(b.count("tts_jobs").await, 2001);
    let ordinals: Vec<i64> = sqlx::query_scalar(
        "SELECT batch_ordinal FROM tts_jobs WHERE batch_id=? ORDER BY batch_ordinal",
    )
    .bind(v["batch_id"].as_str().unwrap())
    .fetch_all(&b.f.pool)
    .await
    .unwrap();
    assert_eq!(ordinals, (0..2001i64).collect::<Vec<_>>());
}
#[tokio::test]
async fn export_contract_fixtures_batches_and_owner_scoping() {
    let a = AudioFixture::new().await;
    let input = a.batch_input().await;
    let preview = a.preview(input.clone()).await;
    let (s, v) = a.batch(input.clone(), "batch-wire").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let batch = v["batch_id"].as_str().unwrap();
    let mut wires = vec![
        json!({"path":"/books/{id}/generate-batch/preview","method":"post","status":200,"request":input,"response":preview}),
        json!({"path":"/books/{id}/generate-batch","method":"post","status":201,"request":input,"response":v}),
    ];
    sqlx::query(
        "UPDATE tts_batches SET pending_control='pause', admission_state='admitting' WHERE id=?",
    )
    .bind(batch)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let (status, conflict) = a
        .call("POST", &format!("/batches/{batch}/retry"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    wires.push(json!({"path":"/batches/{id}/retry","method":"post","status":409,"request":null,"response":conflict}));
    let request =
        json!({"job_ids":a.call("GET","/queue",Value::Null).await.1["batches"][0]["job_ids"]});
    let (status, conflict) = a.call("PUT", "/queue/order", request.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    wires.push(json!({"path":"/queue/order","method":"put","status":409,"request":request,"response":conflict}));
    sqlx::query(
        "UPDATE tts_batches SET pending_control=NULL, admission_state='committed' WHERE id=?",
    )
    .bind(batch)
    .execute(&a.f.pool)
    .await
    .unwrap();
    for action in ["pause", "resume", "cancel"] {
        let (s, b) = a
            .call("POST", &format!("/batches/{batch}/{action}"), Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        wires.push(json!({"path":format!("/batches/{{id}}/{action}"),"method":"post","status":200,"request":null,"response":b}));
    }
    let group = a.call("GET", "/queue", Value::Null).await.1["batches"][0].clone();
    assert_eq!(group["status"], "canceled");
    // Export /batches/{id}/retry wire against a failed member in the batch.
    sqlx::query("UPDATE tts_jobs SET status='failed',error_code='TTS_ERROR',error_message='失败',finished_at_ms=? WHERE batch_id=?")
        .bind(crate::auth::now_ms())
        .bind(batch)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (s, retried) = a
        .call("POST", &format!("/batches/{batch}/retry"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK, "{retried}");
    assert_eq!(retried["batches"][0]["status"], "queued");
    wires.push(json!({"path":"/batches/{id}/retry","method":"post","status":200,"request":null,"response":retried}));
    let (s, _) = a
        .call("POST", &format!("/batches/{batch}/cancel"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s,_,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-partner-password"})).await;
    assert_eq!(s, StatusCode::CREATED);
    sqlx::query("UPDATE users SET must_change_password=0 WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (session, c) = a.f.login("partner", "synthetic-partner-password").await;
    let t = session["csrf_token"].as_str().unwrap();
    for suffix in ["/preview", ""] {
        let (s, b) = call(
            &a.f,
            &c,
            t,
            "POST",
            &format!("/books/{}/generate-batch{suffix}", a.b),
            Some("foreign-batch-key"),
            input.clone(),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    }
    for action in ["pause", "resume", "cancel", "retry"] {
        assert_eq!(
            call(
                &a.f,
                &c,
                t,
                "POST",
                &format!("/batches/{batch}/{action}"),
                None,
                Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    let (_, queue) = call(&a.f, &c, t, "GET", "/queue", None, Value::Null).await;
    assert_eq!(queue["batches"], json!([]));
    assert_eq!(queue["active"], json!([]));
    assert_eq!(queue["recent"], json!([]));
    let mut invalid = input.clone();
    invalid["scope"] = json!({"kind":"sections","section_ids":[a.s,"foreign-section"]});
    assert_eq!(
        a.batch(invalid, "mixed-scope-key").await.0,
        StatusCode::NOT_FOUND
    );
    let mut invalid = input.clone();
    invalid["scope"] = json!({"kind":"sections","section_ids":[a.s,a.s]});
    assert_eq!(
        a.batch(invalid, "duplicate-scope-key").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(parent.join("batch-dto.json"),serde_json::to_vec_pretty(&json!({"BatchInput":input,"BatchPreview":preview,"BatchSubmitted":v,"BatchGroup":group})).unwrap()).unwrap();
        std::fs::write(
            parent.join("batch-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn batch_pause_resume_cancel_at_real_chunk_boundaries() {
    let a = AudioFixture::new().await;
    a.add_sections(1).await;
    sqlx::query("UPDATE section_revisions SET text=?,char_count=320 WHERE id=?")
        .bind("批量边界合成正文".repeat(40))
        .bind(&a.r)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let slow: String = sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='fake-slow'")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let mut input = a.batch_input().await;
    input["preset_id"] = a.selection(&slow, "fake-low", json!({})).await["preset_id"].clone();
    let (_, v) = a.batch(input, "real-boundary").await;
    let batch = v["batch_id"].as_str().unwrap();
    let jobs = a.batch_jobs(batch).await;
    let id = jobs[0]["id"].as_str().unwrap();
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
    let w = worker.clone();
    let job = id.to_owned();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let n = crate::tts::adapters::fake::calls(
                &"批量边界合成正文"
                    .repeat(40)
                    .chars()
                    .take(100)
                    .collect::<String>(),
            );
            if n > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (s, _) = a
        .call("POST", &format!("/batches/{batch}/pause"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    let row = sqlx::query("SELECT status,control FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "running");
    assert_eq!(row.get::<String, _>("control"), "pause");
    assert!(worker.claim().await.unwrap().is_none());
    tokio::time::timeout(std::time::Duration::from_secs(15), task)
        .await
        .unwrap()
        .unwrap();
    let row = sqlx::query("SELECT status,chunks_done,chunks_total FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "paused");
    assert_eq!(row.get::<i64, _>("chunks_done"), 1);
    assert!(row.get::<i64, _>("chunks_total") > 1);
    a.call("POST", &format!("/batches/{batch}/resume"), Value::Null)
        .await;
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
    // Resume before a requested pause reaches a boundary clears pending pause only.
    a.call("POST", &format!("/batches/{batch}/pause"), Value::Null)
        .await;
    a.call("POST", &format!("/batches/{batch}/resume"), Value::Null)
        .await;
    let control: Option<String> = sqlx::query_scalar("SELECT control FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert!(control.is_none());
    a.call("POST", &format!("/batches/{batch}/cancel"), Value::Null)
        .await;
    a.call("POST", &format!("/batches/{batch}/pause"), Value::Null)
        .await;
    a.call("POST", &format!("/batches/{batch}/resume"), Value::Null)
        .await;
    worker.execute(id).await.unwrap();
    let statuses: Vec<String> = sqlx::query_scalar("SELECT status FROM tts_jobs WHERE batch_id=?")
        .bind(batch)
        .fetch_all(&a.f.pool)
        .await
        .unwrap();
    assert!(statuses.iter().all(|s| s == "canceled"));
    assert_eq!(a.count("audio_renditions").await, 0);
}
#[tokio::test]
async fn batch_groups_keep_old_members_until_last_terminal_plus_24h() {
    let a = AudioFixture::new().await;
    a.add_sections(1).await;
    let (_, v) = a.batch(a.batch_input().await, "retention-batch").await;
    let batch = v["batch_id"].as_str().unwrap();
    let jobs = a.batch_jobs(batch).await;
    sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=1 WHERE id=?")
        .bind(jobs[0]["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let view = a.call("GET", "/queue", Value::Null).await.1;
    assert_eq!(view["batches"][0]["job_ids"].as_array().unwrap().len(), 2);
    assert_eq!(view["recent"], json!([]));
    assert_eq!(view["batch_history"].as_array().unwrap().len(), 1);
    assert_eq!(view["batch_history"][0]["id"], jobs[0]["id"]);
    assert_eq!(view["batches"][0]["completed"], 1);
    assert_eq!(view["batches"][0]["active_count"], 1);
    assert_eq!(view["batches"][0]["status"], "queued");
    a.call("POST", &format!("/batches/{batch}/cancel"), Value::Null)
        .await;
    assert_eq!(
        a.call("GET", "/queue", Value::Null).await.1["batches"][0]["job_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    sqlx::query("UPDATE tts_jobs SET finished_at_ms=1 WHERE batch_id=?")
        .bind(batch)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("GET", "/queue", Value::Null).await.1["batches"],
        json!([])
    );
    a.call(
        "POST",
        &format!("/jobs/{}/retry", jobs[1]["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(
        a.call("GET", "/queue", Value::Null).await.1["batches"][0]["job_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
#[tokio::test]
async fn batch_upgrade_populated_0010_preserves_legacy_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let migrations = dir.path().join("migrations");
    std::fs::create_dir(&migrations).unwrap();
    for m in db::MIGRATOR.iter().filter(|m| m.version <= 10) {
        std::fs::write(
            migrations.join(format!("{:04}_old.sql", m.version)),
            m.sql.as_bytes(),
        )
        .unwrap();
    }
    let path = dir.path().join("state/test.sqlite");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    auth::bootstrap_from_config(&pool, PASSWORD).await.unwrap();
    sqlx::query(r#"
        INSERT INTO tts_providers(id, kind, label, base_url, max_concurrency, chunk_chars, request_timeout_s,
        created_at_ms, updated_at_ms) VALUES('legacy-provider','fake','旧来源','internal:',1,100,60,1,1)
        "#)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(r#"
        INSERT INTO tts_jobs(id, owner_id, kind, provider_id, model_key, voice_key, options_json, status,
        queue_rank, created_at_ms, updated_at_ms) SELECT 'legacy-job',
        id,'demo','legacy-provider','fake-fast','fake-low','{}','queued',1,1,1 FROM users
        "#)
    .execute(&pool)
    .await
    .unwrap();
    let mut legacy_tx = pool.begin().await.unwrap();
    sqlx::raw_sql(r#"
        INSERT INTO books(id, owner_id, title, created_at_ms, updated_at_ms) SELECT 'legacy-book',
        id,'旧书',1,1 FROM users; INSERT INTO chapters(id, book_id, title, position, created_at_ms,
        updated_at_ms) VALUES('legacy-chapter','legacy-book','旧章',0,1,1); INSERT INTO sections(id,
        chapter_id, title, position, current_revision_id, created_at_ms, updated_at_ms)
        VALUES('legacy-section','legacy-chapter','旧节',0,'legacy-revision',1,1); INSERT INTO
        section_revisions(id, section_id, number, text, char_count, sha256, origin, created_by,
        created_at_ms) SELECT 'legacy-revision','legacy-section',1,'旧正文',3, printf('%064d',0),'paste', id,1
        FROM users; INSERT INTO tts_jobs(id, owner_id, kind, book_id, section_id, section_revision_id,
        provider_id, model_key, voice_key, options_json, status, queue_rank, created_at_ms, updated_at_ms)
        SELECT 'legacy-section-job',
        id,'section','legacy-book','legacy-section','legacy-revision','legacy-provider','fake-fast','fake-low','{}','paused',2,1,1
        FROM users;
        "#)
    .execute(&mut *legacy_tx)
    .await
    .unwrap();
    legacy_tx.commit().await.unwrap();
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    let batch: Option<String> =
        sqlx::query_scalar("SELECT batch_id FROM tts_jobs WHERE id='legacy-job'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(batch.is_none());
    let old = sqlx::query(
        "SELECT batch_id,status,section_revision_id FROM tts_jobs WHERE id='legacy-section-job'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(old.get::<Option<String>, _>("batch_id").is_none());
    assert_eq!(old.get::<String, _>("status"), "paused");
    assert_eq!(
        old.get::<String, _>("section_revision_id"),
        "legacy-revision"
    );
    let n: i64 = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, crate::db::MIGRATOR.iter().last().unwrap().version);
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn batch_audio_and_queue_remain_owner_scoped_after_generation() {
    let a = AudioFixture::new().await;
    let (_, v) = a.batch(a.batch_input().await, "owned-batch-audio").await;
    let jobs = a.batch_jobs(v["batch_id"].as_str().unwrap()).await;
    let id = jobs[0]["id"].as_str().unwrap();
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
    worker.execute(id).await.unwrap();
    let audio = a.list().await;
    let rendition = audio["effective_rendition_id"].as_str().unwrap();
    sqlx::query(r#"
        INSERT INTO users(id, username, username_normalized, display_name, password_hash, role, active,
        must_change_password, created_at_ms, updated_at_ms) SELECT 'partner','partner','partner','测试家人',
        password_hash,'user',1,0,1,1 FROM users WHERE id=?
        "#)
    .bind(&a.u)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let (session, c) = a.f.login("partner", PASSWORD).await;
    let t = session["csrf_token"].as_str().unwrap();
    for path in [
        format!("/sections/{}/audio", a.s),
        format!("/jobs/{id}"),
        format!("/audio/{rendition}/file"),
    ] {
        let response =
            a.f.app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1{path}"))
                        .header("cookie", &c)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let (_, queue) = call(&a.f, &c, t, "GET", "/queue", None, Value::Null).await;
    assert_eq!(queue["batches"], json!([]));
    assert_eq!(queue["recent"], json!([]));
    assert_eq!(a.count("audio_renditions").await, 1);
}
#[tokio::test]
async fn batch_small_scope_inside_large_book_and_limit_after_exclusions() {
    let a = AudioFixture::new().await;
    let ids = a.add_sections(2000).await;
    let mut input = a.batch_input().await;
    input["scope"] = json!({"kind":"sections","section_ids":[ids[1999]]});
    assert_eq!(a.preview(input).await["total_chars"], 4);
    let chapter = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,'空章',1,1,1)").bind(&chapter).bind(&a.b).execute(&a.f.pool).await.unwrap();
    let mut input = a.batch_input().await;
    input["scope"] = json!({"kind":"chapter","chapter_id":chapter});
    assert_eq!(a.preview(input.clone()).await["will_queue"], 0);
    assert_eq!(
        a.batch(input, "empty-chapter-batch").await.1["error"]["code"],
        "BATCH_NOTHING_TO_QUEUE"
    );
    a.audio(&a.r, 1).await;
    let (s, v) = a.batch(a.batch_input().await, "large-book-excluded").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["queued"], 2000);
    assert_eq!(v["skipped"], 1);
}

#[tokio::test]
async fn batch_cancel_during_synthesis_preserves_completed_audio() {
    let a = AudioFixture::new().await;
    let ids = a.add_sections(1).await;
    let text = "取消测试批量正文".repeat(50);
    sqlx::query("UPDATE section_revisions SET text=?,char_count=? WHERE section_id=?")
        .bind(&text)
        .bind(text.chars().count() as i64)
        .bind(&ids[0])
        .execute(&a.f.pool)
        .await
        .unwrap();
    let slow: String = sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='fake-slow'")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let mut input = a.batch_input().await;
    input["preset_id"] = a.selection(&slow, "fake-low", json!({})).await["preset_id"].clone();
    let (_, v) = a.batch(input, "cancel-in-flight").await;
    let batch = v["batch_id"].as_str().unwrap();
    let jobs = a.batch_jobs(batch).await;
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let first = jobs[0]["id"].as_str().unwrap();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(first));
    worker.execute(first).await.unwrap();
    let id = jobs[1]["id"].as_str().unwrap();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
    let w = worker.clone();
    let job = id.to_owned();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    let first_chunk = text.chars().take(100).collect::<String>();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while crate::tts::adapters::fake::calls(&first_chunk) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (s, _) = a
        .call("POST", &format!("/batches/{batch}/cancel"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    let row = sqlx::query("SELECT status,control FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("status"), "running");
    assert_eq!(row.get::<String, _>("control"), "cancel");
    tokio::time::timeout(std::time::Duration::from_secs(15), task)
        .await
        .unwrap()
        .unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(status, "canceled");
    assert_eq!(a.count("audio_renditions").await, 1);
    assert_eq!(a.count("tts_job_chunks").await, 0);
    let path: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert!(a.f.files.resolve(&path).unwrap().is_file());
    assert!(a.list().await["effective_rendition_id"].is_string());
}

#[tokio::test]
async fn batch_auto_split_crash_recovery_idempotency_and_concurrency() {
    let a = AudioFixture::new().await;
    a.add_sections(2162).await;
    let mut input = a.batch_input().await;
    input["skip_existing"] = json!(false);
    let key = "crash-resume-2163";
    let first_batch = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let recorded_batch = first_batch.clone();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install(
            key,
            std::sync::Arc::new(move |ev| {
                if ev.chunk_index == 0 {
                    *recorded_batch.lock().unwrap() = ev.batch_id.clone();
                    assert_eq!(ev.inserted_in_tx, 2000);
                    assert!(ev.has_more);
                    return Box::pin(async {
                        crate::tts::queue::batches::test_hooks::HookAction::AbortCrash
                    });
                }
                Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::Continue })
            }),
        );
        let (status, _) = a.batch(input.clone(), key).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    }
    let batch_id = first_batch.lock().unwrap().clone();
    assert!(!batch_id.is_empty());
    assert_eq!(a.count("tts_batches").await, 1);
    assert_eq!(a.count("tts_jobs").await, 2000);
    let state: String = sqlx::query_scalar("SELECT admission_state FROM tts_batches WHERE id=?")
        .bind(&batch_id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(state, "admitting");
    // Simulate Worker completing section 0 and failing section 1 before replay.
    let first_two: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM tts_jobs WHERE batch_id=? ORDER BY batch_ordinal LIMIT 2",
    )
    .bind(&batch_id)
    .fetch_all(&a.f.pool)
    .await
    .unwrap();
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    assert_eq!(
        worker.claim().await.unwrap().as_deref(),
        Some(first_two[0].as_str())
    );
    worker.execute(&first_two[0]).await.unwrap();
    sqlx::query("UPDATE tts_jobs SET status='failed',finished_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms())
        .bind(&first_two[1])
        .execute(&a.f.pool)
        .await
        .unwrap();
    // Concurrent different-key submission for the same book is rejected while admitting.
    let (status, conflict) = a
        .batch(input.clone(), "different-key-while-admitting")
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["error"]["code"], "BATCH_ADMISSION_IN_PROGRESS");
    // Reusing the same key with a different body is rejected before resuming.
    let mut altered = input.clone();
    altered["skip_existing"] = json!(true);
    let (status, reused) = a.batch(altered, key).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{reused}");
    assert_eq!(reused["error"]["code"], "IDEMPOTENCY_KEY_REUSED");
    // Replaying with the original key and body resumes the SAME batch without duplicating section 0 or 1.
    let resumed_sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let recorded_resume = resumed_sizes.clone();
    let _resume_hook = crate::tts::queue::batches::test_hooks::install(
        key,
        std::sync::Arc::new(move |ev| {
            recorded_resume.lock().unwrap().push(ev.inserted_in_tx);
            Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::Continue })
        }),
    );
    let (status, resumed) = a.batch(input.clone(), key).await;
    assert_eq!(status, StatusCode::CREATED, "{resumed}");
    assert_eq!(resumed["batch_id"], batch_id);
    assert_eq!(resumed["queued"], 2163);
    assert_eq!(resumed["chunks"], 2);
    assert_eq!(*resumed_sizes.lock().unwrap(), vec![163]);
    assert_eq!(a.count("tts_batches").await, 1);
    assert_eq!(a.count("tts_jobs").await, 2163);
    let distinct_sections: i64 =
        sqlx::query_scalar("SELECT count(DISTINCT section_id) FROM tts_jobs WHERE batch_id=?")
            .bind(&batch_id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(distinct_sections, 2163);
    // Subsequent replay with the same key returns the exact cached 201 result.
    let (status, replay) = a.batch(input, key).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replay, resumed);
}

#[tokio::test]
async fn batch_auto_split_mid_flight_pause_and_cancel_no_resurrection() {
    // 1. Mid-flight pause propagates to chunk 2 so zero queued jobs leak.
    let a = AudioFixture::new().await;
    a.add_sections(2004).await;
    let pool = a.f.pool.clone();
    let app = a.f.app.clone();
    let cookie = a.c.clone();
    let csrf = a.t.clone();
    let _pause_hook = crate::tts::queue::batches::test_hooks::install(
        "mid-flight-pause",
        std::sync::Arc::new(move |ev| {
            let app = app.clone();
            let cookie = cookie.clone();
            let csrf = csrf.clone();
            Box::pin(async move {
                if ev.chunk_index == 0 {
                    let req = Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/batches/{}/pause", ev.batch_id))
                        .header("cookie", &cookie)
                        .header("x-csrf-token", &csrf)
                        .header("origin", "https://localhost")
                        .body(Body::empty())
                        .unwrap();
                    let resp = app.oneshot(req).await.unwrap();
                    assert_eq!(resp.status(), StatusCode::OK);
                }
                crate::tts::queue::batches::test_hooks::HookAction::Continue
            })
        }),
    );
    let (status, submitted) = a.batch(a.batch_input().await, "mid-flight-pause").await;
    assert_eq!(status, StatusCode::CREATED, "{submitted}");
    assert_eq!(submitted["queued"], 2005);
    assert_eq!(submitted["chunks"], 2);
    let paused: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE status='paused'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(paused, 2005);

    // 2. Mid-flight cancel aborts chunk 2 and locks idempotency so replay never resurrects.
    let b = AudioFixture::new().await;
    b.add_sections(2004).await;
    let app = b.f.app.clone();
    let cookie = b.c.clone();
    let csrf = b.t.clone();
    let _cancel_hook = crate::tts::queue::batches::test_hooks::install(
        "mid-flight-cancel",
        std::sync::Arc::new(move |ev| {
            let app = app.clone();
            let cookie = cookie.clone();
            let csrf = csrf.clone();
            Box::pin(async move {
                if ev.chunk_index == 0 {
                    let req = Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/batches/{}/cancel", ev.batch_id))
                        .header("cookie", &cookie)
                        .header("x-csrf-token", &csrf)
                        .header("origin", "https://localhost")
                        .body(Body::empty())
                        .unwrap();
                    let resp = app.oneshot(req).await.unwrap();
                    assert_eq!(resp.status(), StatusCode::OK);
                }
                crate::tts::queue::batches::test_hooks::HookAction::Continue
            })
        }),
    );
    let input = b.batch_input().await;
    let (status, canceled) = b.batch(input.clone(), "mid-flight-cancel").await;
    assert_eq!(status, StatusCode::CREATED, "{canceled}");
    assert_eq!(canceled["queued"], 2000);
    assert_eq!(b.count("tts_jobs").await, 2000);
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tts_jobs WHERE status IN ('queued','running','paused','retry_wait')",
    )
    .fetch_one(&b.f.pool)
    .await
    .unwrap();
    assert_eq!(active, 0);
    let (status, replay) = b.batch(input, "mid-flight-cancel").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replay, canceled);
    assert_eq!(b.count("tts_jobs").await, 2000);

    // 3. Post-crash cancel also records idempotency so a late client retry never resurrects.
    let c = AudioFixture::new().await;
    c.add_sections(2004).await;
    let crashed_batch = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let record = crashed_batch.clone();
    {
        let _crash_hook = crate::tts::queue::batches::test_hooks::install(
            "crash-then-cancel",
            std::sync::Arc::new(move |ev| {
                *record.lock().unwrap() = ev.batch_id.clone();
                Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::AbortCrash })
            }),
        );
        assert_eq!(
            c.batch(c.batch_input().await, "crash-then-cancel").await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    let batch_id = crashed_batch.lock().unwrap().clone();
    assert_eq!(
        c.call("POST", &format!("/batches/{batch_id}/cancel"), Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    let (status, replay) = c.batch(c.batch_input().await, "crash-then-cancel").await;
    assert_eq!(status, StatusCode::CREATED, "{replay}");
    assert_eq!(replay["batch_id"], batch_id);
    assert_eq!(replay["queued"], 2000);
    assert_eq!(c.count("tts_jobs").await, 2000);
}

#[tokio::test]
async fn batch_auto_split_external_mutation_maintenance_and_chunked_retry() {
    // 1. Trashing the book between tx1 and tx2 returns 404 and finalizes tx1 cleanly.
    let a = AudioFixture::new().await;
    a.add_sections(2004).await;
    let pool = a.f.pool.clone();
    let book_id = a.b.clone();
    let _trash_hook = crate::tts::queue::batches::test_hooks::install(
        "trash-mid-flight",
        std::sync::Arc::new(move |ev| {
            let pool = pool.clone();
            let book_id = book_id.clone();
            Box::pin(async move {
                if ev.chunk_index == 0 {
                    sqlx::query("UPDATE books SET trashed_at_ms=? WHERE id=?")
                        .bind(crate::auth::now_ms())
                        .bind(&book_id)
                        .execute(&pool)
                        .await
                        .unwrap();
                }
                crate::tts::queue::batches::test_hooks::HookAction::Continue
            })
        }),
    );
    let (status, trashed_err) = a.batch(a.batch_input().await, "trash-mid-flight").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{trashed_err}");
    let partial_batch_id = trashed_err["error"]["batch_id"]
        .as_str()
        .expect("mid-flight 4xx must return committed partial batch_id")
        .to_owned();
    let state: String = sqlx::query_scalar("SELECT admission_state FROM tts_batches WHERE id=?")
        .bind(&partial_batch_id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(state, "committed");
    // Replaying the exact same key replays the persisted 404 with batch_id without duplicating jobs.
    let (replay_status, replay_err) = a.batch(a.batch_input().await, "trash-mid-flight").await;
    assert_eq!(replay_status, StatusCode::NOT_FOUND);
    assert_eq!(replay_err, trashed_err);
    assert_eq!(a.count("tts_batches").await, 1);
    assert_eq!(a.count("tts_jobs").await, 2000);

    // 2. Maintenance protects fresh admitting batches (<24h) and settles crashed ones (>24h).
    let b = AudioFixture::new().await;
    let now = crate::auth::now_ms();
    sqlx::query(
        "INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms,admission_state,idempotency_key,reserved_rank_end,updated_at_ms)
         VALUES('fresh-admitting',?,?,'新拆批',?,'admitting','fresh-key',5000,?),
               ('stale-admitting',?,?,'旧崩溃',1,'admitting','stale-key',9000,1)",
    )
    .bind(&b.u).bind(&b.b).bind(now).bind(now)
    .bind(&b.u).bind(&b.b)
    .execute(&b.f.pool)
    .await
    .unwrap();
    let worker = crate::tts::worker::Worker::new(b.f.pool.clone(), b.f.files.clone());
    worker.cleanup().await.unwrap();
    let remaining: Vec<String> = sqlx::query_scalar("SELECT id FROM tts_batches ORDER BY id")
        .fetch_all(&b.f.pool)
        .await
        .unwrap();
    assert_eq!(remaining, vec!["fresh-admitting"]);

    // 3. Batch retry over 2,000 failed jobs works in chunks and skips blocked/duplicate members.
    let c = AudioFixture::new().await;
    c.add_sections(2005).await;
    let (status, created) = c.batch(c.batch_input().await, "chunked-retry-seed").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let batch = created["batch_id"].as_str().unwrap();
    let old_finished = crate::auth::now_ms() - 3 * 86_400_000;
    sqlx::query(
        "UPDATE tts_jobs SET status='failed',error_code='TTS_ERROR',error_message='失败',finished_at_ms=? WHERE batch_id=?",
    )
    .bind(old_finished)
    .bind(batch)
    .execute(&c.f.pool)
    .await
    .unwrap();
    // Mark ordinal 0 as quality-blocked and ordinal 1 as having an active duplicate job.
    let first_two: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, section_id FROM tts_jobs WHERE batch_id=? ORDER BY batch_ordinal LIMIT 2",
    )
    .bind(batch)
    .fetch_all(&c.f.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO tts_quality(job_id,stt_version,identity_hash,state,exhausted) VALUES(?,1,'h','missing',1)")
        .bind(&first_two[0].0)
        .execute(&c.f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) SELECT 'dup-active',owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,'queued',99999,1,1 FROM tts_jobs WHERE id=?")
        .bind(&first_two[1].0)
        .execute(&c.f.pool)
        .await
        .unwrap();
    // Batch finished >24h ago so it's hidden from GET /queue until retry.
    assert!(c.call("GET", "/queue", Value::Null).await.1["batches"]
        .as_array()
        .unwrap()
        .is_empty());
    let (status, retried) = c
        .call("POST", &format!("/batches/{batch}/retry"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["batches"][0]["id"], batch);
    assert_eq!(retried["batches"][0]["active_count"], 2004);
    assert_eq!(retried["batches"][0]["failed"], 2);
}

#[tokio::test]
async fn batch_auto_split_freezes_order_revisions_and_effective_config() {
    // 3 chapters: A (1,999 sections), B (1 section), C (163 sections) => 2,163 total.
    // Between chunk 1 (A1999 + B1) and chunk 2 (C163), move C before A, edit a section
    // in C to a new revision, change the preset voice without X-Preset-Version, AND
    // simulate a crash before resuming with the same Idempotency-Key.
    let a = AudioFixture::new().await;
    let ch_a: String = sqlx::query_scalar("SELECT id FROM chapters WHERE book_id=? LIMIT 1")
        .bind(&a.b)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let ch_b = uuid::Uuid::new_v4().to_string();
    let ch_c = uuid::Uuid::new_v4().to_string();
    let mut seed_tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query(
        "INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms)
         VALUES(?,?,'章B',1,1,1),(?,?,'章C',2,1,1)",
    )
    .bind(&ch_b)
    .bind(&a.b)
    .bind(&ch_c)
    .bind(&a.b)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    // Chapter A already has 1 section (a.s); add 1,998 more -> 1,999 total in A.
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1998)
         INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         SELECT printf('sec-a-%04d',n.x),?,printf('A-%d',n.x),n.x,printf('rev-a-%04d',n.x),1,1 FROM n",
    )
    .bind(&ch_a)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1998)
         INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         SELECT printf('rev-a-%04d',n.x),printf('sec-a-%04d',n.x),1,'甲乙丙丁',4,?,'paste',?,1 FROM n",
    )
    .bind("0".repeat(64))
    .bind(&a.u)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    // Chapter B: 1 section.
    sqlx::query(
        "INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         VALUES('sec-b-0000',?,'B-0',0,'rev-b-0000',1,1)",
    )
    .bind(&ch_b)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         VALUES('rev-b-0000','sec-b-0000',1,'甲乙丙丁',4,?,'paste',?,1)",
    )
    .bind("0".repeat(64))
    .bind(&a.u)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    // Chapter C: 163 sections.
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<162)
         INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         SELECT printf('sec-c-%04d',n.x),?,printf('C-%d',n.x),n.x,printf('rev-c-%04d',n.x),1,1 FROM n",
    )
    .bind(&ch_c)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<162)
         INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
         SELECT printf('rev-c-%04d',n.x),printf('sec-c-%04d',n.x),1,'甲乙丙丁',4,?,'paste',?,1 FROM n",
    )
    .bind("0".repeat(64))
    .bind(&a.u)
    .execute(&mut *seed_tx)
    .await
    .unwrap();
    seed_tx.commit().await.unwrap();

    let input = a.batch_input().await;
    let preset_id = input["preset_id"].as_str().unwrap().to_owned();
    let key = "freeze-order-rev-voice";
    let pool = a.f.pool.clone();
    let ch_a_move = ch_a.clone();
    let ch_b_move = ch_b.clone();
    let ch_c_move = ch_c.clone();
    let user_id = a.u.clone();
    let preset_mut = preset_id.clone();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install(
            key,
            std::sync::Arc::new(move |ev| {
                let pool = pool.clone();
                let ch_a = ch_a_move.clone();
                let ch_b = ch_b_move.clone();
                let ch_c = ch_c_move.clone();
                let user_id = user_id.clone();
                let preset_id = preset_mut.clone();
                Box::pin(async move {
                    assert_eq!(ev.chunk_index, 0);
                    assert_eq!(ev.inserted_in_tx, 2000);
                    assert!(ev.has_more);
                    // 1. Move Chapter C BEFORE Chapter A!
                    sqlx::query("UPDATE chapters SET position=CASE id WHEN ? THEN 0 WHEN ? THEN 1 WHEN ? THEN 2 END WHERE id IN (?,?,?)")
                        .bind(&ch_c).bind(&ch_a).bind(&ch_b)
                        .bind(&ch_c).bind(&ch_a).bind(&ch_b)
                        .execute(&pool).await.unwrap();
                    // 2. Advance sec-c-0010 to a brand-new revision!
                    sqlx::query(
                        "INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
                         VALUES('rev-c-0010-v2','sec-c-0010',2,'修改后的新正文',7,?,'paste',?,2)",
                    )
                    .bind("1".repeat(64))
                    .bind(&user_id)
                    .execute(&pool)
                    .await
                    .unwrap();
                    sqlx::query("UPDATE sections SET current_revision_id='rev-c-0010-v2' WHERE id='sec-c-0010'")
                        .execute(&pool)
                        .await
                        .unwrap();
                    // 3. Change preset voice from fake-low to fake-high (without X-Preset-Version)!
                    sqlx::query(
                        "UPDATE tts_presets SET voice_key='fake-high',version=version+1 WHERE id=?",
                    )
                    .bind(&preset_id)
                    .execute(&pool)
                    .await
                    .unwrap();
                    // 4. Simulate a crash right after chunk 1 so recovery reads frozen_plan_json from DB.
                    crate::tts::queue::batches::test_hooks::HookAction::AbortCrash
                })
            }),
        );
        let (status, _) = a.batch(input.clone(), key).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    // Resume with the same key and NO X-Preset-Version header.
    let (status, resumed) = a.batch(input, key).await;
    assert_eq!(status, StatusCode::CREATED, "{resumed}");
    assert_eq!(resumed["queued"], 2163);
    assert_eq!(resumed["chunks"], 2);
    let batch_id = resumed["batch_id"].as_str().unwrap();

    // Every single Chapter C section must be queued at ordinals 2000..2162 in exact order!
    let c_sections: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT batch_ordinal, section_id, section_revision_id, voice_key
         FROM tts_jobs WHERE batch_id=? AND batch_ordinal>=2000 ORDER BY batch_ordinal",
    )
    .bind(batch_id)
    .fetch_all(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(c_sections.len(), 163);
    for (i, (ord, sid, rev, voice)) in c_sections.iter().enumerate() {
        assert_eq!(*ord, 2000 + i as i64);
        assert_eq!(sid, &format!("sec-c-{i:04}"));
        assert_eq!(
            rev,
            &format!("rev-c-{i:04}"),
            "frozen revision must be preserved"
        );
        assert_eq!(voice, "fake-low", "no mixed voices across chunks");
    }
    let distinct_voices: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT voice_key FROM tts_jobs WHERE batch_id=?")
            .bind(batch_id)
            .fetch_all(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(distinct_voices, vec!["fake-low"]);
}

#[tokio::test]
async fn batch_global_idempotency_reservation_blocks_other_endpoints_and_prevents_book_lock_leak() {
    let a = AudioFixture::new().await;
    a.add_sections(2162).await;
    let input = a.batch_input().await;
    let key = "global-idem-lock-2163";
    let f_app = a.f.app.clone();
    let cookie = a.c.clone();
    let csrf = a.t.clone();
    let section_id = a.s.clone();
    let single_body = a.selection(&a.m, "fake-high", json!({})).await;
    let _hook = crate::tts::queue::batches::test_hooks::install(
        key,
        std::sync::Arc::new(move |ev| {
            let app = f_app.clone();
            let cookie = cookie.clone();
            let csrf = csrf.clone();
            let section_id = section_id.clone();
            let single_body = single_body.clone();
            Box::pin(async move {
                if ev.chunk_index == 0 {
                    // Another endpoint attempting to use the same Idempotency-Key while
                    // chunk 1 is committed and chunk 2 is admitting must get 422 IDEMPOTENCY_KEY_REUSED.
                    let req = Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/sections/{section_id}/generate"))
                        .header("origin", "https://localhost")
                        .header("cookie", &cookie)
                        .header("x-csrf-token", &csrf)
                        .header("idempotency-key", key)
                        .header("content-type", "application/json")
                        .body(Body::from(single_body.to_string()))
                        .unwrap();
                    let resp = app.oneshot(req).await.unwrap();
                    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
                    let body: Value = serde_json::from_slice(
                        &to_bytes(resp.into_body(), 1024 * 1024).await.unwrap(),
                    )
                    .unwrap();
                    assert_eq!(body["error"]["code"], "IDEMPOTENCY_KEY_REUSED");
                }
                crate::tts::queue::batches::test_hooks::HookAction::Continue
            })
        }),
    );
    let (status, submitted) = a.batch(input.clone(), key).await;
    assert_eq!(status, StatusCode::CREATED, "{submitted}");
    assert_eq!(submitted["queued"], 2163);
    assert_eq!(submitted["chunks"], 2);
    // Book lock must be released cleanly after completion.
    let admitting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tts_batches WHERE owner_id=? AND book_id=? AND admission_state='admitting'",
    )
    .bind(&a.u)
    .bind(&a.b)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(admitting, 0);
    // A subsequent batch with a new key on the same book must not be blocked.
    let mut next_input = input;
    next_input["preset_id"] = a.selection(&a.m, "fake-high", json!({})).await["preset_id"].clone();
    next_input["scope"] = json!({"kind":"sections","section_ids":[a.s]});
    let (next_status, next_body) = a.batch(next_input, "after-global-idem-key").await;
    assert_eq!(next_status, StatusCode::CREATED, "{next_body}");
}

#[tokio::test]
async fn batch_control_version_isolation_cancel_no_resurrection_and_crash_recovery() {
    // 1. 2,163 failed jobs: retry chunk 1 (2,000), then cancel fires before retry chunk 2.
    // Old retry request must stop immediately and NEVER queue the remaining 163 jobs.
    let a = AudioFixture::new().await;
    a.add_sections(2162).await;
    let (status, created) = a
        .batch(a.batch_input().await, "ctrl-retry-cancel-seed")
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let batch_id = created["batch_id"].as_str().unwrap().to_owned();
    let now = crate::auth::now_ms();
    sqlx::query(
        "UPDATE tts_jobs SET status='failed',error_code='TTS_ERROR',error_message='失败',finished_at_ms=? WHERE batch_id=?",
    )
    .bind(now)
    .bind(&batch_id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let app = a.f.app.clone();
    let cookie = a.c.clone();
    let csrf = a.t.clone();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install_control(
            &batch_id,
            "retry",
            std::sync::Arc::new(move |ev| {
                let app = app.clone();
                let cookie = cookie.clone();
                let csrf = csrf.clone();
                Box::pin(async move {
                    if ev.chunk_index == 0 {
                        assert_eq!(ev.processed_in_tx, 2000);
                        let req = Request::builder()
                            .method("POST")
                            .uri(format!("/api/v1/batches/{}/cancel", ev.batch_id))
                            .header("origin", "https://localhost")
                            .header("cookie", &cookie)
                            .header("x-csrf-token", &csrf)
                            .body(Body::empty())
                            .unwrap();
                        let resp = app.oneshot(req).await.unwrap();
                        assert_eq!(resp.status(), StatusCode::OK);
                    }
                    crate::tts::queue::batches::test_hooks::HookAction::Continue
                })
            }),
        );
        let (s, _) = a
            .call("POST", &format!("/batches/{batch_id}/retry"), Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK);
    }
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tts_jobs WHERE batch_id=? AND status IN ('queued','running','paused','retry_wait')",
    )
    .bind(&batch_id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    let canceled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE batch_id=? AND status='canceled'")
            .bind(&batch_id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    let failed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE batch_id=? AND status='failed'")
            .bind(&batch_id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(
        active, 0,
        "cancel must not be resurrected by stale retry chunk 2"
    );
    assert_eq!(canceled, 2000);
    assert_eq!(failed, 163);

    // 2. Pause/Resume interleaving across chunks: newer control wins cleanly across all 2,163 jobs.
    let b = AudioFixture::new().await;
    b.add_sections(2162).await;
    let (_, created_b) = b
        .batch(b.batch_input().await, "ctrl-pause-resume-seed")
        .await;
    let batch_b = created_b["batch_id"].as_str().unwrap().to_owned();
    let app = b.f.app.clone();
    let cookie = b.c.clone();
    let csrf = b.t.clone();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install_control(
            &batch_b,
            "pause",
            std::sync::Arc::new(move |ev| {
                let app = app.clone();
                let cookie = cookie.clone();
                let csrf = csrf.clone();
                Box::pin(async move {
                    if ev.chunk_index == 0 {
                        let req = Request::builder()
                            .method("POST")
                            .uri(format!("/api/v1/batches/{}/resume", ev.batch_id))
                            .header("origin", "https://localhost")
                            .header("cookie", &cookie)
                            .header("x-csrf-token", &csrf)
                            .body(Body::empty())
                            .unwrap();
                        let resp = app.oneshot(req).await.unwrap();
                        assert_eq!(resp.status(), StatusCode::OK);
                    }
                    crate::tts::queue::batches::test_hooks::HookAction::Continue
                })
            }),
        );
        let (s, _) = b
            .call("POST", &format!("/batches/{batch_b}/pause"), Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK);
    }
    let queued_b: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE batch_id=? AND status='queued'")
            .bind(&batch_b)
            .fetch_one(&b.f.pool)
            .await
            .unwrap();
    assert_eq!(
        queued_b, 2163,
        "stale pause must not pause chunk 2 after resume"
    );

    // A no-op retry must not consume the pending pause cursor.
    {
        let _hook = crate::tts::queue::batches::test_hooks::install_control(
            &batch_b,
            "pause",
            std::sync::Arc::new(|_| {
                Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::AbortCrash })
            }),
        );
        assert_eq!(
            b.call("POST", &format!("/batches/{batch_b}/pause"), Value::Null)
                .await
                .0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    let (status, body) = b
        .call("POST", &format!("/batches/{batch_b}/retry"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "BATCH_CONTROL_BUSY");
    let worker_b = crate::tts::worker::Worker::new(b.f.pool.clone(), b.f.files.clone());
    assert!(worker_b.claim().await.unwrap().is_none());
    worker_b.recover().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE status='paused'")
            .fetch_one(&b.f.pool)
            .await
            .unwrap(),
        2163
    );

    // 3. Interrupted cancel recovery: Worker refuses to claim un-canceled tail,
    // pause/resume cannot supersede pending cancel, and Worker::recover() drains it.
    let c = AudioFixture::new().await;
    c.add_sections(2162).await;
    let (_, created_c) = c
        .batch(c.batch_input().await, "ctrl-cancel-crash-seed")
        .await;
    let batch_c = created_c["batch_id"].as_str().unwrap().to_owned();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install_control(
            &batch_c,
            "cancel",
            std::sync::Arc::new(|_| {
                Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::AbortCrash })
            }),
        );
        let (s, _) = c
            .call("POST", &format!("/batches/{batch_c}/cancel"), Value::Null)
            .await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
    }
    let pending: Option<String> =
        sqlx::query_scalar("SELECT pending_control FROM tts_batches WHERE id=?")
            .bind(&batch_c)
            .fetch_one(&c.f.pool)
            .await
            .unwrap();
    assert_eq!(pending.as_deref(), Some("cancel"));
    let mut worker = crate::tts::worker::Worker::new(c.f.pool.clone(), c.f.files.clone());
    worker.fake_enabled = true;
    assert!(
        worker.claim().await.unwrap().is_none(),
        "worker must not claim tail jobs of a batch with pending cancel"
    );
    // A late resume during pending cancel must not supersede cancel; it drains the remaining 163 to canceled.
    let (s, _) = c
        .call("POST", &format!("/batches/{batch_c}/resume"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    let canceled_c: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE batch_id=? AND status='canceled'")
            .bind(&batch_c)
            .fetch_one(&c.f.pool)
            .await
            .unwrap();
    assert_eq!(canceled_c, 2163);
    let pending_after: Option<String> =
        sqlx::query_scalar("SELECT pending_control FROM tts_batches WHERE id=?")
            .bind(&batch_c)
            .fetch_one(&c.f.pool)
            .await
            .unwrap();
    assert!(pending_after.is_none());

    // 4. Crash recovery via Worker::recover() drains interrupted cancel cleanly.
    let d = AudioFixture::new().await;
    d.add_sections(2162).await;
    let (_, created_d) = d.batch(d.batch_input().await, "ctrl-recover-seed").await;
    let batch_d = created_d["batch_id"].as_str().unwrap().to_owned();
    {
        let _hook = crate::tts::queue::batches::test_hooks::install_control(
            &batch_d,
            "cancel",
            std::sync::Arc::new(|_| {
                Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::AbortCrash })
            }),
        );
        assert_eq!(
            d.call("POST", &format!("/batches/{batch_d}/cancel"), Value::Null)
                .await
                .0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    let mut worker_d = crate::tts::worker::Worker::new(d.f.pool.clone(), d.f.files.clone());
    worker_d.fake_enabled = true;
    assert!(worker_d.claim().await.unwrap().is_none());
    worker_d.recover().await.unwrap();
    let canceled_d: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE batch_id=? AND status='canceled'")
            .bind(&batch_d)
            .fetch_one(&d.f.pool)
            .await
            .unwrap();
    assert_eq!(canceled_d, 2163);
}

#[tokio::test]
async fn batch_replay_compat_with_legacy_cache_missing_chunks() {
    let a = AudioFixture::new().await;
    let input = a.batch_input().await;
    let preset_id = input["preset_id"].as_str().unwrap();
    let identity = json!({
        "book": a.b,
        "scope": {"kind": "book"},
        "model_id": "",
        "voice_key": "",
        "options": {},
        "skip_existing": true,
        "preset_id": preset_id,
    })
    .to_string();
    let digest = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(identity.as_bytes()))
    };
    let legacy_body = json!({
        "batch_id": "legacy-pre-upgrade-batch",
        "queued": 5,
        "skipped": 1,
        "already_queued": 0,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
         VALUES(?, 'legacy-cache-key-1', ?, 201, ?, ?)",
    )
    .bind(&a.u)
    .bind(&digest)
    .bind(&legacy_body)
    .bind(crate::auth::now_ms())
    .execute(&a.f.pool)
    .await
    .unwrap();
    let (status, body) = a.batch(input, "legacy-cache-key-1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["batch_id"], "legacy-pre-upgrade-batch");
    assert_eq!(body["queued"], 5);
    assert_eq!(body["skipped"], 1);
    assert_eq!(body["already_queued"], 0);
    assert_eq!(body["chunks"], 1);
}

#[tokio::test]
async fn batch_admitting_preserves_rank_reservation_and_key_after_late_pause() {
    let a = AudioFixture::new().await;
    a.add_sections(2000).await;
    let generation = a.selection(&a.m, "fake-high", json!({})).await;
    let path = format!("/sections/{}/generate", a.s);
    let (status, first) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &path,
        Some("rank-first"),
        generation.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let key = "admission-still-live";
    let input = a.batch_input().await;
    {
        let _hook = crate::tts::queue::batches::test_hooks::install(
            key,
            std::sync::Arc::new(|_| {
                Box::pin(async { crate::tts::queue::batches::test_hooks::HookAction::AbortCrash })
            }),
        );
        assert_eq!(
            a.batch(input.clone(), key).await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    let (_, view) = a.call("GET", "/queue", Value::Null).await;
    let batch = view["batches"][0]["id"].as_str().unwrap();
    let mut ids = view["batches"][0]["job_ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 2000);
    ids.push(first["id"].clone());
    for body in [
        json!({"scope":"units","expected_order":view["order_version"],"job_ids":ids}),
        json!({"job_ids":ids}),
    ] {
        let (status, error) = a.call("PUT", "/queue/order", body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(error["error"]["code"], "BATCH_ORDER_BUSY");
    }
    // Simulate the pause at hour 23, then cleanup at hour 25. The original
    // reservation is old, but the last checkpoint is only two hours old.
    let hour = 3_600_000;
    let now = crate::auth::now_ms();
    sqlx::query("UPDATE idempotency_keys SET created_at_ms=? WHERE key=?")
        .bind(now - 25 * hour)
        .bind(key)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("POST", &format!("/batches/{batch}/pause"), Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    sqlx::query("UPDATE tts_batches SET created_at_ms=?,updated_at_ms=? WHERE id=?")
        .bind(now - 25 * hour)
        .bind(now - 2 * hour)
        .bind(batch)
        .execute(&a.f.pool)
        .await
        .unwrap();
    crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone())
        .cleanup()
        .await
        .unwrap();
    let (status, err) = call(&a.f, &a.c, &a.t, "POST", &path, Some(key), generation).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["error"]["code"], "IDEMPOTENCY_KEY_REUSED");
    let (status, result) = a.batch(input, key).await;
    assert_eq!(status, StatusCode::CREATED, "{result}");
    assert_eq!(result["batch_id"], batch);
    assert_eq!(result["queued"], 2001);
    let order: Vec<(String, String)> =
        sqlx::query_as("SELECT id,status FROM tts_jobs ORDER BY queue_rank")
            .fetch_all(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(order[0].0, first["id"]);
    assert_eq!(order.len(), 2002);
    assert!(order[1..].iter().all(|(_, status)| status == "paused"));
}
