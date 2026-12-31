use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use tower::ServiceExt;
mod maintenance;
mod provider_demo_delete;
pub(super) mod quality;

pub(super) struct Http {
    app: Router,
    cookie: String,
    csrf: String,
}

#[tokio::test]
async fn order_scope_contract_omitted_null_and_scope_keys() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let a = f.add("普通甲").await;
    let member = f.add("批任务").await;
    let b = f.add("普通乙").await;
    sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) SELECT 'contract-batch',owner_id,book_id,'合约',1 FROM tts_jobs WHERE id=?")
        .bind(&member).execute(&f.w.pool).await.unwrap();
    sqlx::query("UPDATE tts_jobs SET batch_id='contract-batch',batch_ordinal=0 WHERE id=?")
        .bind(&member)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (_, before) = h.call("GET", "/queue", None, Value::Null).await;
    // Any attempted job write fails the request, even if its response view would
    // hide that write. Scope validation must reject these before mutation.
    sqlx::query("CREATE TRIGGER reject_scope_writes BEFORE UPDATE ON tts_jobs BEGIN SELECT RAISE(ABORT,'unexpected order write'); END")
        .execute(&f.w.pool).await.unwrap();
    for body in [
        json!({"scope":null,"job_ids":[b,member,a]}),
        json!({"scope":"all","job_ids":[b,member,a]}),
        json!({"scope":"standalone","job_ids":[b,member,a]}),
        json!({"job_ids":[b,a]}),
        json!({"scope":"standalone","scopes":"standalone","job_ids":[b,a]}),
    ] {
        let (s, v) = h.call("PUT", "/queue/order", None, body).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(h.call("GET", "/queue", None, Value::Null).await.1, before);
    }
    for body in [
        format!(r#"{{"scope":"standalone","scope":"standalone","job_ids":["{b}","{a}"]}}"#),
        format!(r#"{{"scope":null,"scope":"standalone","job_ids":["{b}","{a}"]}}"#),
    ] {
        let response = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/queue/order")
                    .header("origin", "https://localhost")
                    .header("cookie", &h.cookie)
                    .header("x-csrf-token", &h.csrf)
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    sqlx::query("DROP TRIGGER reject_scope_writes")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (s, legacy) = h
        .call("PUT", "/queue/order", None, json!({"job_ids":[b,member,a]}))
        .await;
    assert_eq!(s, StatusCode::OK, "{legacy}");
    assert_eq!(legacy["active"][0]["id"], b);
    assert_eq!(legacy, h.call("GET", "/queue", None, Value::Null).await.1);
    let (s, scoped) = h
        .call(
            "PUT",
            "/queue/order",
            None,
            json!({"scope":"standalone","job_ids":[a,b]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{scoped}");
    assert_eq!(scoped["active"][0]["id"], a);
    assert_eq!(scoped["active"][1]["id"], member);
    assert_eq!(scoped, h.call("GET", "/queue", None, Value::Null).await.1);
}
#[tokio::test]
async fn section_control_rejects_demo_with_no_section_revision() {
    let f = Fixture::new().await;
    let (_, id) = super::demos::demo(&f).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(apply_control(&mut tx, &f.user, &id, "retry").await.is_err());
}

#[tokio::test]
async fn retry_body_validation_preserves_legacy_omitted_and_null_bodies() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("旧来源重试正文").await;
    let retry = format!("/jobs/{id}/retry");
    for (i, raw) in [
        "[1]",
        "[]",
        r#"{"attempt_no":1,"attempt_no":1}"#,
        r#"{"attempt_no":1,"extra":true}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let (status, body) = h
            .call_raw_body("POST", &retry, &format!("legacy-shape-{i}"), &[], raw)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{raw}: {body}");
        assert_eq!(f.status(&id).await, "queued");
    }
    for raw in ["", "null", r#"{"attempt_no":1}"#] {
        sqlx::query(
            "UPDATE tts_jobs SET status='failed',error_code='SYNTHETIC',finished_at_ms=2 WHERE id=?",
        )
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
        let (status, body) = h
            .call_raw_body("POST", &retry, "legacy-valid", &[], raw)
            .await;
        assert_eq!(status, StatusCode::OK, "{raw}: {body}");
        assert_eq!(body["status"], "queued");
    }
}

impl Http {
    pub(super) async fn new(f: &Fixture) -> Self {
        Self::with_http_hosts(f, "").await
    }
    pub(super) async fn with_http_hosts(f: &Fixture, hosts: &str) -> Self {
        let auth = crate::auth::AuthState::new(f.w.pool.clone(), "https://localhost").unwrap();
        let key = f._dir.path().join("synthetic-keyring");
        if !key.exists() {
            crate::crypto::initialize_file(&key).unwrap();
        }
        let mut state = tts::routes::TtsState::configured(auth.clone(), Some(key), true);
        state.http_exceptions = hosts.into();
        let app = crate::http::router_with(
            crate::auth::routes(auth.clone())
                .merge(crate::tts::reading_ai::routes(
                    crate::library::LibraryState {
                        auth: auth.clone(),
                        files: f.w.files.clone(),
                    },
                ))
                .merge(routes_with_exceptions(
                    crate::library::LibraryState {
                        auth: auth.clone(),
                        files: f.w.files.clone(),
                    },
                    hosts.to_owned(),
                ))
                .merge(crate::audio::routes(crate::library::LibraryState {
                    auth: auth.clone(),
                    files: f.w.files.clone(),
                }))
                .merge(crate::reference_voices::routes(
                    crate::library::LibraryState {
                        auth: auth.clone(),
                        files: f.w.files.clone(),
                    },
                ))
                .merge(tts::routes::routes_with(state)),
        );
        let mut h = Self {
            app,
            cookie: String::new(),
            csrf: String::new(),
        };
        let (_, v) = h.call("GET", "/auth/session", None, Value::Null).await;
        h.csrf = v["csrf_token"].as_str().unwrap().into();
        let (s, v) = h
            .call(
                "POST",
                "/auth/login",
                None,
                json!({"username":"admin","password":"synthetic-password","remember":false}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        h.csrf = v["csrf_token"].as_str().unwrap().into();
        h
    }
    pub(super) async fn call(
        &mut self,
        method: &str,
        path: &str,
        etag: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header("content-type", "application/json")
            .header("idempotency-key", uuid::Uuid::new_v4().to_string());
        if let Some(etag) = etag {
            request = request.header("if-match", etag);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let cookie = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap().split(';').next().unwrap())
            .filter(|s| !s.ends_with('='))
            .collect::<Vec<_>>()
            .join("; ");
        if !cookie.is_empty() {
            self.cookie = cookie;
        }
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            },
        )
    }
    pub(super) async fn oversized_request(
        &mut self,
        method: &str,
        path: &str,
        key: &str,
        declared_length: usize,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header("content-type", "application/json")
            .header("idempotency-key", key)
            .header("content-length", declared_length.to_string())
            .body(Body::from(vec![b' '; declared_length]))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        (
            status,
            if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            },
        )
    }
    pub(super) async fn call_key(
        &mut self,
        method: &str,
        path: &str,
        key: &str,
        headers: &[(&str, &str)],
        body: Value,
    ) -> (StatusCode, Value) {
        self.call_raw_body(method, path, key, headers, &body.to_string())
            .await
    }
    pub(super) async fn call_raw_body(
        &mut self,
        method: &str,
        path: &str,
        key: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header("content-type", "application/json")
            .header("idempotency-key", key);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            },
        )
    }
    pub(super) async fn raw_get(
        &self,
        path: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut request = Request::builder()
            .method("GET")
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap()
            .to_vec();
        (status, headers, bytes)
    }
    pub(super) async fn login_as(&mut self, username: &str, password: &str) {
        let request = Request::builder()
            .method("GET")
            .uri("/api/v1/auth/session")
            .body(Body::empty())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let cookie = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap())
            .filter(|s| !s.ends_with('='))
            .collect::<Vec<_>>()
            .join("; ");
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        let session: Value = serde_json::from_slice(&bytes).unwrap();
        let anon = session["csrf_token"].as_str().unwrap().to_owned();
        self.cookie = cookie;
        self.csrf = anon.clone();
        let (status, body) = self
            .call(
                "POST",
                "/auth/login",
                None,
                json!({"username":username,"password":password,"remember":false}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.csrf = body["csrf_token"].as_str().unwrap().to_owned();
    }
    fn fork(&self) -> Self {
        Self {
            app: self.app.clone(),
            cookie: self.cookie.clone(),
            csrf: self.csrf.clone(),
        }
    }
}

#[tokio::test]
async fn export_contract_fixtures_queue_provider_delete_guards_and_maintenance() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("终态保留合成正文").await;
    let endpoint = format!("/admin/tts/providers/{}", f.provider);
    let mut version = 1;
    let mut wires = Vec::new();
    for status in ["queued", "running", "retry_wait", "paused"] {
        sqlx::query("UPDATE tts_jobs SET status=? WHERE id=?")
            .bind(status)
            .bind(&id)
            .execute(&f.w.pool)
            .await
            .unwrap();
        let (s, _) = h
            .call("DELETE", &endpoint, Some("\"999\""), Value::Null)
            .await;
        assert_eq!(s, StatusCode::PRECONDITION_FAILED);
        let (s, v) = h
            .call(
                "DELETE",
                &endpoint,
                Some(&format!("\"{version}\"")),
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::CONFLICT, "{status}: {v}");
        assert_eq!(v["error"]["code"], "PROVIDER_IN_USE");
        wires.push(json!({"path":"/admin/tts/providers/{id}","method":"delete","status":409,"request":null,"response":v}));
        assert_eq!(f.status(&id).await, status);
        let (s, _) = h.call("GET", &endpoint, None, Value::Null).await;
        assert_eq!(s, StatusCode::OK);
        let (s, v) = h
            .call(
                "PATCH",
                &endpoint,
                Some(&format!("\"{version}\"")),
                json!({"label":"维护合成来源","secret":"synthetic-corrected-key"}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        version += 1;
        assert_eq!(v["version"], version);
        assert_eq!(v["has_secret"], true);
        assert!(!v.to_string().contains("synthetic-corrected-key"));
    }
    // Remove the synthetic test credential before executing without an environment keyring.
    let (s, _) = h
        .call(
            "PATCH",
            &endpoint,
            Some(&format!("\"{version}\"")),
            json!({"secret":null}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    version += 1;
    sqlx::query("UPDATE tts_jobs SET status='queued' WHERE id=?")
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    let before = sqlx::query("SELECT * FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let file: &str = before.get("file_path");
    let bytes = std::fs::read(f.w.files.resolve(file).unwrap()).unwrap();
    let (s, _) = h
        .call(
            "DELETE",
            &endpoint,
            Some(&format!("\"{version}\"")),
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let after = sqlx::query("SELECT * FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert!(after.get::<Option<String>, _>("provider_id").is_none());
    for field in [
        "id",
        "provider_kind",
        "provider_label",
        "model_key",
        "model_display_name",
        "voice_key",
        "voice_display_name",
        "options_json",
        "file_path",
        "chunk_map_json",
    ] {
        assert_eq!(
            before.get::<String, _>(field),
            after.get::<String, _>(field),
            "{field}"
        );
    }
    f.w.cleanup().await.unwrap();
    assert_eq!(
        std::fs::read(f.w.files.resolve(file).unwrap()).unwrap(),
        bytes
    );
    wires.extend(quality::contract().await);
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        std::fs::write(
            std::path::Path::new(&path)
                .parent()
                .unwrap()
                .join("queue-fixes-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn export_contract_fixtures_queue_retry_identity_lifecycle_and_admissions_serialize() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("身份冲突合成正文").await;
    let section: String = sqlx::query_scalar("SELECT section_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let input = json!({"preset_id":f.model});
    let generate = format!("/sections/{section}/generate");
    let retry = format!("/jobs/{id}/retry");
    let mut wires = Vec::new();
    let original: String = sqlx::query_scalar("SELECT options_json FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let (s, v) = h.call("POST", &generate, None, input.clone()).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"]["job_id"], id);
    wires.push(json!({"path":"/sections/{id}/generate","method":"post","status":409,"request":input,"response":v}));
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) SELECT 'different-speed',provider_id,model_key,'fake-low','{\"speed\":1.05}','不同语速',1,1,1 FROM tts_models WHERE id=?").bind(&f.model).execute(&f.w.pool).await.unwrap();
    let (s, different) = h
        .call(
            "POST",
            &generate,
            None,
            json!({"preset_id":"different-speed"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{different}");
    f.control(different["id"].as_str().unwrap(), "cancel").await;
    for terminal in ["failed", "canceled"] {
        sqlx::query("UPDATE tts_jobs SET status=?,attempts=3,error_code='SYNTHETIC',finished_at_ms=2 WHERE id=?").bind(terminal).bind(&id).execute(&f.w.pool).await.unwrap();
        let (s, b) = h.call("POST", &generate, None, input.clone()).await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        let other = b["id"].as_str().unwrap();
        for active in ["queued", "running", "retry_wait", "paused"] {
            sqlx::query("UPDATE tts_jobs SET status=? WHERE id=?")
                .bind(active)
                .bind(other)
                .execute(&f.w.pool)
                .await
                .unwrap();
            let before:Value=sqlx::query_scalar("SELECT json_object('status',status,'attempts',attempts,'error',error_code,'finished',finished_at_ms,'updated',updated_at_ms) FROM tts_jobs WHERE id=?").bind(&id).fetch_one(&f.w.pool).await.map(|s:String|serde_json::from_str(&s).unwrap()).unwrap();
            let (s, v) = h.call("POST", &retry, None, Value::Null).await;
            assert_eq!(s, StatusCode::CONFLICT);
            assert_eq!(v["error"]["code"], "JOB_EXISTS");
            assert_eq!(v["error"]["job_id"], other);
            wires.push(json!({"path":"/jobs/{id}/retry","method":"post","status":409,"request":null,"response":v}));
            let after:String=sqlx::query_scalar("SELECT json_object('status',status,'attempts',attempts,'error',error_code,'finished',finished_at_ms,'updated',updated_at_ms) FROM tts_jobs WHERE id=?").bind(&id).fetch_one(&f.w.pool).await.unwrap();
            assert_eq!(before, serde_json::from_str::<Value>(&after).unwrap());
        }
        sqlx::query("UPDATE tts_jobs SET status='completed' WHERE id=?")
            .bind(other)
            .execute(&f.w.pool)
            .await
            .unwrap();
        let (s, v) = h.call("POST", &retry, None, Value::Null).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["attempts"], 0);
        assert_eq!(
            h.call("POST", &retry, None, Value::Null).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    for _ in 0..6 {
        sqlx::query("UPDATE tts_jobs SET status='canceled'")
            .execute(&f.w.pool)
            .await
            .unwrap();
        let mut other = h.fork();
        let ((rs, rv), (gs, gv)) = tokio::join!(
            h.call("POST", &retry, None, Value::Null),
            other.call("POST", &generate, None, input.clone())
        );
        assert!(
            matches!(
                (rs, gs),
                (StatusCode::OK, StatusCode::CONFLICT)
                    | (StatusCode::CONFLICT, StatusCode::CREATED)
            ),
            "{rs} {rv} / {gs} {gv}"
        );
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM tts_jobs WHERE status IN ('queued','running','retry_wait','paused')").fetch_one(&f.w.pool).await.unwrap(),1);
    }
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        std::fs::write(
            std::path::Path::new(&path)
                .parent()
                .unwrap()
                .join("queue-retry-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
    assert_eq!(
        original,
        sqlx::query_scalar::<_, String>("SELECT options_json FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn semantic_identity_preserves_frozen_json_and_ignores_changed_catalog_schema() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("历史参数合成正文").await;
    let other = f.add("另一个合成正文").await;
    let frozen = r#"{ "legacy": [9007199254740993, true, "1"], "speed": 1.0 }"#;
    let equivalent = r#"{"speed":1e0,"legacy":[9007199254740993.0,true,"1"]}"#;
    sqlx::query("UPDATE tts_jobs SET status='failed',options_json=? WHERE id=?")
        .bind(frozen)
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET status='paused',section_id=(SELECT section_id FROM tts_jobs WHERE id=?),section_revision_id=(SELECT section_revision_id FROM tts_jobs WHERE id=?),options_json=? WHERE id=?").bind(&id).bind(&id).bind(equivalent).bind(&other).execute(&f.w.pool).await.unwrap();
    sqlx::query(
        "UPDATE tts_models SET option_schema_json='{\"fields\":[]}',default_options_json='{}'",
    )
    .execute(&f.w.pool)
    .await
    .unwrap();
    let endpoint = format!("/jobs/{id}/retry");
    let (s, v) = h.call("POST", &endpoint, None, Value::Null).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"]["job_id"], other);
    f.control(&other, "cancel").await;
    let (s, v) = h.call("POST", &endpoint, None, Value::Null).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        frozen,
        sqlx::query_scalar::<_, String>("SELECT options_json FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap()
    );
    assert_eq!(
        equivalent,
        sqlx::query_scalar::<_, String>("SELECT options_json FROM tts_jobs WHERE id=?")
            .bind(other)
            .fetch_one(&f.w.pool)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn accepted_cancel_survives_late_pause_http_boundary_and_expired_lease() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    for expired in [false, true] {
        let text = if expired {
            "过期租约取消".repeat(30)
        } else {
            "实时请求取消".repeat(30)
        };
        let id = f.add(&text).await;
        sqlx::query("UPDATE tts_jobs SET model_key='fake-slow' WHERE id=?")
            .bind(&id)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
        let task = if !expired {
            let w = f.w.clone();
            let id = id.clone();
            Some(tokio::spawn(async move { w.execute(&id).await.unwrap() }))
        } else {
            None
        };
        if !expired {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while tts::adapters::fake::calls(&text.chars().take(100).collect::<String>()) == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
        }
        let (s, cancel) = h
            .call("POST", &format!("/jobs/{id}/cancel"), None, Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK);
        let (s, pause) = h
            .call("POST", &format!("/jobs/{id}/pause"), None, Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(cancel, pause);
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT control FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            "cancel"
        );
        if expired {
            sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status) VALUES(?,0,0,100,'pending')").bind(&id).execute(&f.w.pool).await.unwrap();
            sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
                .bind(&id)
                .execute(&f.w.pool)
                .await
                .unwrap();
            f.w.recover().await.unwrap();
        } else {
            task.unwrap().await.unwrap();
        }
        assert_eq!(f.status(&id).await, "canceled");
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_job_chunks WHERE job_id=?")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            0
        );
    }
}

impl Http {
    pub(super) async fn planner_post(
        &self,
        path: &str,
        body: &Value,
        key: &str,
        headers: &[&str],
    ) -> (u16, Value) {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header("content-type", "application/json")
            .header("idempotency-key", key);
        for value in headers {
            request = request.header("x-tts-planner", *value)
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        (
            response.status().as_u16(),
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap(),
        )
    }
}

impl Http {
    pub(super) async fn auto_preview(&self, path: &str) -> Vec<u8> {
        let request = Request::builder()
            .uri(format!("/api/v1{path}"))
            .header("cookie", &self.cookie)
            .header("range", "bytes=0-31")
            .body(Body::empty())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        to_bytes(response.into_body(), 64).await.unwrap().to_vec()
    }
}
