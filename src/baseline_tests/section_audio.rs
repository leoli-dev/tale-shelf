use super::*;
mod alignment;
mod batches;
mod conditionals;
mod contracts;
mod playback;
mod presets;
mod stt_revision;
mod timings;
struct AudioFixture {
    f: Fixture,
    c: String,
    t: String,
    u: String,
    b: String,
    s: String,
    r: String,
    m: String,
}
impl AudioFixture {
    async fn new() -> Self {
        let f = Fixture::new().await;
        let (session, c) = f.login("admin", PASSWORD).await;
        let t = session["csrf_token"].as_str().unwrap().to_owned();
        let u = sqlx::query_scalar("SELECT id FROM users")
            .fetch_one(&f.pool)
            .await
            .unwrap();
        let (_, b, _) = f
            .call("POST", "/books", &c, &t, None, json!({"title":"合成书"}))
            .await;
        let b = b["id"].as_str().unwrap().to_owned();
        let (_, ch, _) = f
            .call(
                "POST",
                &format!("/books/{b}/chapters"),
                &c,
                &t,
                Some("\"1\""),
                json!({"title":"合成章"}),
            )
            .await;
        let ch = ch["chapters"][0]["id"].as_str().unwrap();
        let (_, s, _) = f
            .call(
                "POST",
                &format!("/chapters/{ch}/sections"),
                &c,
                &t,
                Some("\"1\""),
                json!({"title":"合成节","text":"合成正文"}),
            )
            .await;
        let r = s["current_revision"]["id"].as_str().unwrap().to_owned();
        let s = s["id"].as_str().unwrap().to_owned();
        let p = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','合成来源','internal:',1,100,60,1,1)").bind(&p).execute(&f.pool).await.unwrap();
        let mut tx = f.pool.begin().await.unwrap();
        crate::tts::catalog::upsert(&mut tx, &p, crate::tts::adapters::fake::catalog())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        sqlx::query("UPDATE tts_models SET enabled=1")
            .execute(&f.pool)
            .await
            .unwrap();
        let m = sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='fake-fast'")
            .fetch_one(&f.pool)
            .await
            .unwrap();
        Self {
            f,
            c,
            t,
            u,
            b,
            s,
            r,
            m,
        }
    }
    async fn selection(&self, model: &str, voice: &str, options: Value) -> Value {
        fixture_selection(&self.f, model, voice, options).await
    }
    async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, b, _) = self
            .f
            .call(method, path, &self.c, &self.t, None, body)
            .await;
        (s, b)
    }
    async fn list(&self) -> Value {
        let (s, b) = self
            .call("GET", &format!("/sections/{}/audio", self.s), Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b
    }
    async fn audio(&self, revision: &str, at: i64) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let path = format!("audio/{id}.mp3");
        self.f
            .files
            .write_atomic(&path, &(0..250).map(|n| n as u8).collect::<Vec<_>>())
            .unwrap();
        sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) VALUES(?,?,?,?,'fake','合成来源','fake-fast','合成模型','fake-low','合成声音','{}',?,250,1000,'[]',?,?)").bind(&id).bind(&self.b).bind(&self.s).bind(revision).bind(path).bind(&self.u).bind(at).execute(&self.f.pool).await.unwrap();
        id
    }
    async fn edit(&self) -> String {
        let (s, b) = self
            .call(
                "POST",
                &format!("/sections/{}/revisions", self.s),
                json!({"base_revision_id":self.r,"text":"改过的合成正文"}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        b["current_revision"]["id"].as_str().unwrap().into()
    }
    async fn selected(&self, id: Value) -> (StatusCode, Value) {
        self.call(
            "PUT",
            &format!("/sections/{}/audio/selection", self.s),
            json!({"rendition_id":id}),
        )
        .await
    }
    async fn generate(&self, key: &str) -> Value {
        let (s, b) = super::queue_contracts::call(
            &self.f,
            &self.c,
            &self.t,
            "POST",
            &format!("/sections/{}/generate", self.s),
            Some(key),
            self.selection(&self.m, "fake-low", json!({})).await,
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        b
    }
}
#[tokio::test]
async fn effective_rendition_rules() {
    let a = AudioFixture::new().await;
    assert!(a.list().await["effective_rendition_id"].is_null());
    let old = a.audio(&a.r, 1).await;
    let r = a.edit().await;
    assert!(a.list().await["effective_rendition_id"].is_null());
    let current = a.audio(&r, 2).await;
    assert_eq!(a.list().await["effective_rendition_id"], current);
    assert_eq!(
        a.selected(json!(old)).await.1["effective_rendition_id"],
        old
    );
    assert_eq!(
        a.selected(Value::Null).await.1["effective_rendition_id"],
        current
    );
    a.selected(json!(old)).await;
    assert_eq!(
        a.call("DELETE", &format!("/audio/{old}"), Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let v = a.list().await;
    assert!(v["selected_rendition_id"].is_null());
    assert_eq!(v["effective_rendition_id"], current);
}
#[tokio::test]
async fn selection_must_belong_to_section() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let other = AudioFixture::new().await;
    assert_eq!(
        a.selected(json!(other.audio(&other.r, 1).await)).await.0,
        StatusCode::NOT_FOUND
    );
    let ch: String = sqlx::query_scalar("SELECT chapter_id FROM sections WHERE id=?")
        .bind(&a.s)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let (_, section, _) =
        a.f.call(
            "POST",
            &format!("/chapters/{ch}/sections"),
            &a.c,
            &a.t,
            Some("\"2\""),
            json!({"title":"另一节","text":"合成"}),
        )
        .await;
    let (s, _) = a
        .call(
            "PUT",
            &format!(
                "/sections/{}/audio/selection",
                section["id"].as_str().unwrap()
            ),
            json!({"rendition_id":id}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        a.selected(json!(123)).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        a.call(
            "PUT",
            &format!("/sections/{}/audio/selection", a.s),
            json!({})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
#[tokio::test]
async fn delete_rendition_queues_file() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    assert_eq!(
        a.call("DELETE", &format!("/audio/{id}"), Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let p: String =
        sqlx::query_scalar("SELECT rel_path FROM file_deletions WHERE rel_path LIKE '%.mp3'")
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert!(a.f.files.resolve(&p).unwrap().exists());
    assert_eq!(
        a.f.files.drain_deletions(&a.f.pool).await.unwrap().removed,
        4
    );
    assert!(!a.f.files.resolve(&p).unwrap().exists());
    assert_eq!(
        a.call("DELETE", &format!("/audio/{id}"), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn audio_file_range_requests() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    for (range, status, start, count) in [
        (None, 200, 0, 250),
        (Some("bytes=0-99"), 206, 0, 100),
        (Some("bytes=-100"), 206, 150, 100),
        (Some("bytes=200-"), 206, 200, 50),
        (Some("bytes=240-999"), 206, 240, 10),
        (Some("bytes=250-"), 416, 0, 0),
        (Some("bytes=0-2,4-5"), 416, 0, 0),
        (Some("bytes=-0"), 416, 0, 0),
        (Some("bytes=10-5"), 416, 0, 0),
    ] {
        let mut r = Request::builder()
            .uri(format!("/api/v1/audio/{id}/file"))
            .header("cookie", &a.c);
        if let Some(range) = range {
            r = r.header("range", range);
        }
        let response =
            a.f.app
                .clone()
                .oneshot(r.body(Body::empty()).unwrap())
                .await
                .unwrap();
        assert_eq!(response.status().as_u16(), status);
        assert_eq!(response.headers()["accept-ranges"], "bytes");
        if status < 300 {
            assert_eq!(response.headers()["content-type"], "audio/mpeg");
            assert_eq!(
                response.headers()["cache-control"],
                "private, max-age=31536000, immutable"
            );
            assert_eq!(response.headers()["etag"], format!("\"{id}\""));
            assert_eq!(response.headers()["content-length"], count.to_string());
        } else {
            assert_eq!(response.headers()["content-range"], "bytes */250");
        }
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        if status < 300 {
            assert_eq!(
                bytes.as_ref(),
                &(start..start + count).map(|n| n as u8).collect::<Vec<_>>()
            );
        }
    }
    let other = AudioFixture::new().await;
    let r = Request::builder()
        .uri(format!("/api/v1/audio/{id}/file"))
        .header("cookie", &other.c)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        a.f.app.clone().oneshot(r).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    sqlx::query(
        "UPDATE books SET owner_id=(SELECT id FROM users WHERE username='admin') WHERE id=?",
    )
    .bind(&a.b)
    .execute(&a.f.pool)
    .await
    .unwrap();
    // A second authenticated account in the same database receives opaque 404s.
    let(_,user,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"other","display_name":"合成家人","password":"synthetic-other-password","role":"user"})).await;
    let _ = user;
    let (session, c) = a.f.login("other", "synthetic-other-password").await;
    let t = session["csrf_token"].as_str().unwrap();
    let(_,_,c)=a.f.call("POST","/auth/password",&c,t,None,json!({"current_password":"synthetic-other-password","new_password":"synthetic-changed-password"})).await;
    let r = Request::builder()
        .uri(format!("/api/v1/audio/{id}/file"))
        .header("cookie", c)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        a.f.app.clone().oneshot(r).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn book_detail_audio_state() {
    let a = AudioFixture::new().await;
    let path = format!("/books/{}", a.b);
    let state = |v: Value| v["chapters"][0]["sections"][0]["audio"]["state"].clone();
    assert_eq!(state(a.call("GET", &path, Value::Null).await.1), "none");
    a.audio(&a.r, 1).await;
    assert_eq!(state(a.call("GET", &path, Value::Null).await.1), "current");
    a.edit().await;
    assert_eq!(
        state(a.call("GET", &path, Value::Null).await.1),
        "outdated_only"
    );
    let j = a.generate("synthetic-state-1").await;
    for (status, expected) in [
        ("queued", "queued"),
        ("running", "running"),
        ("retry_wait", "queued"),
        ("paused", "queued"),
        ("completed", "outdated_only"),
        ("canceled", "outdated_only"),
        ("failed", "failed"),
    ] {
        sqlx::query("UPDATE tts_jobs SET status=? WHERE id=?")
            .bind(status)
            .bind(j["id"].as_str().unwrap())
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(state(a.call("GET", &path, Value::Null).await.1), expected);
    }
    let _ = a.generate("synthetic-state-2").await;
    sqlx::query("UPDATE tts_jobs SET created_at_ms=1,updated_at_ms=1")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let v = a.list().await;
    assert_eq!(v["active_jobs"].as_array().unwrap().len(), 1);
    assert_eq!(v["active_jobs"][0]["status"], "queued");
}
#[tokio::test]
async fn tts_defaults_roundtrip_and_validation() {
    let a = AudioFixture::new().await;
    let path = format!("/books/{}/tts-defaults", a.b);
    assert!(a.call("GET", &path, Value::Null).await.1.is_null());
    let input = a.selection(&a.m, "fake-low", json!({"speed":1.1})).await;
    let (s, v) = a.call("PUT", &path, input.clone()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(a.call("GET", &path, Value::Null).await.1, v);
    for bad in [
        json!({"model_id":a.m,"voice_key":"absent","options":{}}),
        json!({"model_id":a.m,"voice_key":"fake-low","options":{"speed":99}}),
        json!({"model_id":a.m,"voice_key":"fake-low","options":{"unknown":1}}),
    ] {
        assert_eq!(
            a.call("PUT", &path, bad).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    sqlx::query("UPDATE tts_models SET present=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("PUT", &path, input).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
#[tokio::test]
async fn section_edit_keeps_old_audio() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let j = a.generate("synthetic-old-fail").await;
    sqlx::query("UPDATE tts_jobs SET status='failed' WHERE id=?")
        .bind(j["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    a.edit().await;
    let v = a.list().await;
    assert_eq!(v["items"][0]["id"], id);
    assert_eq!(v["items"][0]["is_current_revision"], false);
    assert!(v["effective_rendition_id"].is_null());
    assert!(v["active_jobs"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn section_audio_owner_scope_and_csrf() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let (status,_,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"partner","display_name":"合成家人","password":"synthetic-partner-password","role":"user"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (session, c) = a.f.login("partner", "synthetic-partner-password").await;
    let (status,_,c)=a.f.call("POST","/auth/password",&c,session["csrf_token"].as_str().unwrap(),None,json!({"current_password":"synthetic-partner-password","new_password":"synthetic-partner-changed"})).await;
    assert_eq!(status, StatusCode::OK);
    let (_, session, _) =
        a.f.call("GET", "/auth/session", &c, "", None, Value::Null)
            .await;
    let t = session["csrf_token"].as_str().unwrap();
    for (method, path, body) in [
        ("GET", format!("/sections/{}/audio", a.s), Value::Null),
        (
            "PUT",
            format!("/sections/{}/audio/selection", a.s),
            json!({"rendition_id":id}),
        ),
        ("DELETE", format!("/audio/{id}"), Value::Null),
        ("GET", format!("/books/{}/tts-defaults", a.b), Value::Null),
        (
            "PUT",
            format!("/books/{}/tts-defaults", a.b),
            a.selection(&a.m, "fake-low", json!({})).await,
        ),
    ] {
        assert_eq!(
            a.f.call(method, &path, &c, t, None, body.clone()).await.0,
            StatusCode::NOT_FOUND
        );
        if method != "GET" {
            assert_eq!(
                a.f.call(method, &path, &a.c, "", None, body).await.0,
                StatusCode::FORBIDDEN
            );
        }
    }
    let request = Request::builder()
        .method("HEAD")
        .uri(format!("/api/v1/audio/{id}/file"))
        .header("cookie", &a.c)
        .body(Body::empty())
        .unwrap();
    let response = a.f.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-length"], "250");
    assert!(to_bytes(response.into_body(), 65536)
        .await
        .unwrap()
        .is_empty());
    for (if_range, status) in [
        (format!("\"{id}\""), StatusCode::PARTIAL_CONTENT),
        ("\"different\"".into(), StatusCode::OK),
    ] {
        let request = Request::builder()
            .uri(format!("/api/v1/audio/{id}/file"))
            .header("cookie", &a.c)
            .header("range", "bytes=0-99")
            .header("if-range", if_range)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            a.f.app.clone().oneshot(request).await.unwrap().status(),
            status
        );
    }
}

#[tokio::test]
async fn retried_older_job_is_the_latest_relevant_failure() {
    let a = AudioFixture::new().await;
    let first = a.generate("synthetic-attempt-first").await;
    sqlx::query("UPDATE tts_jobs SET status='failed',updated_at_ms=1 WHERE id=?")
        .bind(first["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let second = a.generate("synthetic-attempt-second").await;
    sqlx::query("UPDATE tts_jobs SET status='completed',updated_at_ms=2 WHERE id=?")
        .bind(second["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert!(a.list().await["active_jobs"].as_array().unwrap().is_empty());
    let (status, job) = a
        .call(
            "POST",
            &format!("/jobs/{}/retry", first["id"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(job["status"], "queued");
    assert_eq!(a.list().await["active_jobs"][0]["id"], first["id"]);
    sqlx::query("UPDATE tts_jobs SET status='failed',updated_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms() + 1)
        .bind(first["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let jobs = a.list().await["active_jobs"].as_array().unwrap().clone();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["id"], first["id"]);
    assert_eq!(jobs[0]["status"], "failed");
}

pub(super) async fn fixture_selection(
    f: &Fixture,
    model: &str,
    voice: &str,
    options: Value,
) -> Value {
    let id = format!("fixture-{model}-{voice}-{options}");
    let mut tx = f.pool.begin().await.unwrap();
    let (_, normalized) = crate::tts::queue::resolve_present(&mut tx, model, voice, &options)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("INSERT OR IGNORE INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) SELECT ?,provider_id,model_key,?,?,?,1,1,1 FROM tts_models WHERE id=?")
        .bind(&id).bind(voice).bind(normalized).bind(uuid::Uuid::new_v4().to_string()).bind(model).execute(&f.pool).await.unwrap();
    json!({"preset_id":id})
}

async fn other_owner_job() -> (AudioFixture, String, String, String) {
    let a = AudioFixture::new().await;
    let job = a.generate("synthetic-resource-control").await;
    let job_id = job["id"].as_str().unwrap();
    let (_,user,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"reader","display_name":"合成读者","password":"synthetic-reader-password","role":"user"})).await;
    let owner = user["id"].as_str().unwrap();
    sqlx::query("UPDATE books SET owner_id=? WHERE id=?")
        .bind(owner)
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET owner_id=? WHERE id=?")
        .bind(owner)
        .bind(job_id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (session, c) = a.f.login("reader", "synthetic-reader-password").await;
    let (_,_,c)=a.f.call("POST","/auth/password",&c,session["csrf_token"].as_str().unwrap(),None,json!({"current_password":"synthetic-reader-password","new_password":"synthetic-reader-changed"})).await;
    let (_, session, _) =
        a.f.call("GET", "/auth/session", &c, "", None, Value::Null)
            .await;
    let token = session["csrf_token"].as_str().unwrap();
    (a, job_id.to_owned(), c, token.to_owned())
}

#[tokio::test]
async fn only_individual_owner_resume_releases_uncertain_jobs() {
    let (a, job, cookie, token) = other_owner_job().await;
    let id = job.as_str();
    let db = &a.f.pool;
    sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'held',owner_id,book_id,'fixture',1 FROM tts_jobs WHERE id=?")
        .bind(id).execute(db).await.unwrap();
    sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,planner_sends,sending) VALUES(?,0,0,4,'pending',1,1)")
        .bind(id).execute(db).await.unwrap();
    let owner_path = format!("/jobs/{id}/resume");
    for code in ["TTS_UNCERTAIN", "AUTO_UNCERTAIN"] {
        let auto = code == "AUTO_UNCERTAIN";
        if auto {
            sqlx::query("INSERT INTO tts_auto_jobs(job_id,profile_id,profile_version,provider_version,repair_limit) VALUES(?,'site-workflow',1,1,1)")
                .bind(id).execute(db).await.unwrap();
            sqlx::query("INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint) VALUES(?,-1,0,'reading','model'),(?,0,1,'synthesis','voice')")
                .bind(id).bind(id).execute(db).await.unwrap();
        }
        sqlx::query("UPDATE tts_jobs SET batch_id='held',batch_ordinal=0,status='paused',error_code=?,error_message='private diagnostic',chunks_total=1,updated_at_ms=42 WHERE id=?")
            .bind(code).bind(id).execute(db).await.unwrap();
        let (status, list) = a
            .call("GET", "/admin/resources?kind=job", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["items"][0]["state"], "owner_action");
        assert!(!list.to_string().contains(code));
        assert!(!list.to_string().contains("private diagnostic"));
        assert_eq!(
            a.call(
                "POST",
                &format!("/admin/resources/job/{id}/resume"),
                Value::Null
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            a.call("POST", &owner_path, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
        for path in ["/batches/held/resume", "/queue/resume"] {
            assert_eq!(
                a.f.call("POST", path, &cookie, &token, None, Value::Null)
                    .await
                    .0,
                StatusCode::OK
            );
        }
        let mut conn = db.acquire().await.unwrap();
        let owner: String = sqlx::query_scalar("SELECT owner_id FROM tts_jobs WHERE id=?")
            .bind(id)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert!(
            crate::tts::queue::apply_control(&mut conn, &owner, id, "resume")
                .await
                .is_err()
        );
        drop(conn);
        let held: bool = sqlx::query_scalar(
            "SELECT j.status='paused' AND j.error_code=? AND j.error_message='private diagnostic'
             AND j.updated_at_ms=42 AND c.sending=? AND c.planner_sends=1
             AND (SELECT count(*) FROM tts_auto_calls WHERE job_id=j.id AND result IS NULL)=?
             FROM tts_jobs j JOIN tts_job_chunks c ON j.id=c.job_id WHERE j.id=?",
        )
        .bind(code)
        .bind(!auto)
        .bind(if auto { 2 } else { 0 })
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap();
        assert!(held);
        let (status, job, _) =
            a.f.call("POST", &owner_path, &cookie, &token, None, Value::Null)
                .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        assert_eq!(job["status"], "queued");
        if auto {
            let calls: Vec<(String, String)> = sqlx::query_as(
                "SELECT kind,json_extract(result,'$') FROM tts_auto_calls WHERE job_id=?",
            )
            .bind(id)
            .fetch_all(db)
            .await
            .unwrap();
            assert_eq!(
                calls,
                [("synthesis".into(), "unconfirmed_synthesis".into())]
            );
        } else {
            assert!(job["error_code"].is_null());
            assert!(sqlx::query_scalar::<_, bool>(
                "SELECT sending=0 AND planner_sends=1 FROM tts_job_chunks WHERE job_id=?"
            )
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap());
        }
    }
}

#[tokio::test]
async fn admin_resources_are_scoped_and_manage_other_owners() {
    let (a, job_id, c, token) = other_owner_job().await;
    let token = token.as_str();
    let audio = a.audio(&a.r, 1).await;
    for (method, path) in [
        ("GET", "/admin/resources?kind=text".to_owned()),
        ("GET", format!("/admin/resources/audio/{audio}")),
        ("POST", format!("/admin/resources/job/{job_id}/cancel")),
    ] {
        assert_eq!(
            a.f.call(method, &path, &c, token, None, Value::Null)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    for kind in ["text", "job", "audio", "demo", "voice", "upload"] {
        let (status, v) = a
            .call(
                "GET",
                &format!("/admin/resources?kind={kind}&q=reader"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        if matches!(kind, "text" | "audio" | "job") {
            assert_eq!(v["items"][0]["owner"], "reader");
        }
        assert!(!v.to_string().contains("file_path"));
    }
    let path = format!("/admin/resources/audio/{audio}");
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1{path}"))
                    .header("cookie", &a.c)
                    .header("range", "bytes=1-4")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    assert_eq!(
        to_bytes(response.into_body(), 10).await.unwrap().as_ref(),
        [1, 2, 3, 4]
    );
    let delete = format!("{path}/delete");
    assert_eq!(
        a.f.call("POST", &delete, &a.c, "", None, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    for action in ["pause", "resume", "cancel"] {
        assert_eq!(
            a.call(
                "POST",
                &format!("/admin/resources/job/{job_id}/{action}"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NO_CONTENT
        );
    }
    assert_eq!(
        a.call("POST", &delete, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    for action in ["trash", "restore"] {
        let (_, v) = a
            .call("GET", "/admin/resources?kind=text", Value::Null)
            .await;
        let version = format!("\"{}\"", v["items"][0]["version"]);
        let path = format!("/admin/resources/book/{}/{action}", a.b);
        assert_eq!(
            a.f.call("POST", &path, &a.c, &a.t, Some(&version), Value::Null)
                .await
                .0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            a.f.call("POST", &path, &a.c, &a.t, Some(&version), Value::Null)
                .await
                .0,
            StatusCode::PRECONDITION_FAILED
        );
    }
}
