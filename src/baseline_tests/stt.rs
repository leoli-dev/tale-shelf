use super::*;
#[tokio::test]
async fn stt_json_wire_errors_agree_with_declared_contract() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    for (method, path) in [("PUT", "/admin/stt"), ("POST", "/admin/stt/test")] {
        for (content, body, status) in [
            (
                "text/plain",
                "{}".to_owned(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ),
            (
                "application/json",
                "{broken".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
            (
                "application/json",
                format!("{{\"oversized\":\"{}\"}}", "x".repeat(65536)),
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(format!("/api/v1{path}"))
                .header("content-type", content)
                .header("origin", "https://localhost")
                .header("cookie", &cookie)
                .header("x-csrf-token", csrf)
                .header("if-match", "\"1\"")
                .body(Body::from(body))
                .unwrap();
            let response = f.app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status);
        }
    }
}
#[tokio::test]
async fn export_contract_fixtures_stt() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let mut wires = Vec::new();
    let edit = json!({"enabled":true,"endpoint_url":"http://synthetic-stt.invalid/v1/audio/transcriptions","model":"synthetic","api_key_action":"keep","segment_max_seconds":30,"timeout_seconds":15});
    let mut view = Value::Null;
    let mut probe = Value::Null;
    for (method, path, condition, body) in [
        ("GET", "/admin/stt", None, Value::Null),
        ("PUT", "/admin/stt", None, edit.clone()),
        ("PUT", "/admin/stt", Some("\"99\""), edit.clone()),
        ("PUT", "/admin/stt", Some("\"1\""), edit.clone()),
        ("POST", "/admin/stt/test", Some("\"2\""), json!({})),
    ] {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("content-type", "application/json")
            .header("cookie", &cookie)
            .header("x-csrf-token", csrf);
        if let Some(v) = condition {
            request = request.header("if-match", v);
        }
        let response = f
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        if method == "GET" {
            view = value.clone();
        }
        if method == "POST" {
            assert_eq!(status, 200);
            probe = value.clone();
        }
        wires.push(json!({"path":path,"method":method.to_lowercase(),"status":status,"request":body,"response":value,"etag":etag,"condition":condition}));
    }
    let snapshot = f
        .call(
            "GET",
            "/admin/alignment/failures",
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await
        .1;
    assert!(snapshot["last_test_at_ms"].is_number());
    assert!(matches!(
        snapshot["last_test_result"].as_str(),
        Some("offline" | "timeout")
    ));
    let mut c = f.pool.acquire().await.unwrap();
    crate::stt::observe(&mut c, 2, crate::auth::now_ms() + 1, "ok", 1, false)
        .await
        .unwrap();
    drop(c);
    let unchanged = f
        .call(
            "GET",
            "/admin/alignment/failures",
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await
        .1;
    assert_eq!(snapshot, unchanged);
    assert_eq!(
        f.call(
            "PUT",
            "/admin/stt",
            &cookie,
            csrf,
            Some("\"2\""),
            edit.clone()
        )
        .await
        .0,
        200
    );
    let fresh = f
        .call(
            "GET",
            "/admin/alignment/failures",
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await
        .1;
    assert!(fresh["last_test_at_ms"].is_null() && fresh["last_test_result"].is_null());
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let base = std::path::Path::new(&path);
        std::fs::write(
            base.with_file_name("stt-dto.json"),
            serde_json::to_vec_pretty(
                &json!({"SttSettingsView":view,"SttSettingsEdit":edit,"SttTestResult":probe}),
            )
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            base.with_file_name("stt-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
#[tokio::test]
async fn stt_admin_csrf_concurrency_validation_and_secret_projection() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let (code, view, _) = f
        .call("GET", "/admin/stt", &cookie, csrf, None, Value::Null)
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["version"], 1);
    assert_eq!(view["has_api_key"], false);
    assert_eq!(
        f.call("GET", "/admin/stt", "", "", None, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let edit = json!({"enabled":true,"endpoint_url":"http://mock-tts:8101/v1/audio/transcriptions","model":"synthetic/opaque model","api_key_action":"keep","segment_max_seconds":30,"timeout_seconds":300});
    assert_eq!(
        f.call(
            "PUT",
            "/admin/stt",
            &cookie,
            "",
            Some("\"1\""),
            edit.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.call("PUT", "/admin/stt", &cookie, csrf, None, edit.clone())
            .await
            .0,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        f.call(
            "PUT",
            "/admin/stt",
            &cookie,
            csrf,
            Some("\"99\""),
            edit.clone()
        )
        .await
        .0,
        StatusCode::PRECONDITION_FAILED
    );
    let (code, view, _) = f
        .call(
            "PUT",
            "/admin/stt",
            &cookie,
            csrf,
            Some("\"1\""),
            edit.clone(),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["version"], 2);
    for field in ["api_key", "secret_envelope", "key_version", "nonce"] {
        assert!(view.get(field).is_none());
    }
    assert_eq!(
        f.call(
            "POST",
            "/admin/stt/test",
            &cookie,
            csrf,
            Some("\"1\""),
            json!({})
        )
        .await
        .0,
        StatusCode::PRECONDITION_FAILED
    );
    let mut invalid = edit;
    invalid["endpoint_url"] = json!("http://127.0.0.1/v1/audio/transcriptions");
    assert_eq!(
        f.call("PUT", "/admin/stt", &cookie, csrf, Some("\"2\""), invalid)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        f.call("GET", "/admin/stt", &cookie, csrf, None, Value::Null)
            .await
            .1["version"],
        2
    );
}

#[tokio::test]
async fn stt_saved_probe_rechecks_session_before_serial_reservation() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://synthetic-stt.invalid/v1/audio/transcriptions'").execute(&f.pool).await.unwrap();
    let mut tx = f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM auth_sessions")
        .execute(&mut *tx)
        .await
        .unwrap();
    let request = f.call(
        "POST",
        "/admin/stt/test",
        &cookie,
        csrf,
        Some("\"1\""),
        json!({}),
    );
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut request)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assert_eq!(request.await.0, 401);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT probe_serial FROM stt_settings")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        0
    );
}
