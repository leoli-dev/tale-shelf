use super::*;
pub(super) async fn call(
    f: &Fixture,
    c: &str,
    t: &str,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut r = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("origin", "https://localhost")
        .header("cookie", c)
        .header("x-csrf-token", t)
        .header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("idempotency-key", k);
    }
    let res = f
        .app
        .clone()
        .oneshot(r.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
#[tokio::test]
async fn export_contract_fixtures_queue() {
    let f = Fixture::new().await;
    let (session, c) = f.login("admin", PASSWORD).await;
    let t = session["csrf_token"].as_str().unwrap();
    let user: String = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('synthetic-provider','fake','合成来源','internal:',2,100,60,1,1)").execute(&f.pool).await.unwrap();
    let mut tx = f.pool.begin().await.unwrap();
    crate::tts::catalog::upsert(
        &mut tx,
        "synthetic-provider",
        crate::tts::adapters::fake::catalog(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("UPDATE tts_models SET enabled=1")
        .execute(&f.pool)
        .await
        .unwrap();
    let model: String = sqlx::query_scalar("SELECT id FROM tts_models LIMIT 1")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let (_, book, _) = f
        .call("POST", "/books", &c, t, None, json!({"title":"合成书"}))
        .await;
    let book = book["id"].as_str().unwrap();
    let (_, chapter, _) = f
        .call(
            "POST",
            &format!("/books/{book}/chapters"),
            &c,
            t,
            Some("\"1\""),
            json!({"title":"合成章"}),
        )
        .await;
    let chapter = chapter["chapters"][0]["id"].as_str().unwrap();
    let (_, section, _) = f
        .call(
            "POST",
            &format!("/chapters/{chapter}/sections"),
            &c,
            t,
            Some("\"1\""),
            json!({"title":"合成节","text":"合成正文"}),
        )
        .await;
    let section = section["id"].as_str().unwrap();
    let path = format!("/sections/{section}/generate");
    let body = super::section_audio::fixture_selection(&f, &model, "fake-low", json!({})).await;
    let mut wires = Vec::new();
    let (s, job) = call(
        &f,
        &c,
        t,
        "POST",
        &path,
        Some("synthetic-generate"),
        body.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    wires.push(json!({"path":"/sections/{id}/generate","method":"post","status":201,"request":body,"response":job}));
    let (s, replay) = call(
        &f,
        &c,
        t,
        "POST",
        &path,
        Some("synthetic-generate"),
        body.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(job, replay);
    for (key, status) in [(Some("another-synthetic"), 409), (None, 422)] {
        let (s, b) = call(&f, &c, t, "POST", &path, key, body.clone()).await;
        assert_eq!(s.as_u16(), status);
        if status == 409 {
            assert_eq!(b["error"]["job_id"], id);
        }
    }
    let (s, _) = call(
        &f,
        &c,
        "",
        "POST",
        &path,
        Some("synthetic-csrf"),
        body.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    for action in ["pause", "resume", "cancel", "retry"] {
        let endpoint = format!("/jobs/{id}/{action}");
        let (s, b) = call(&f, &c, t, "POST", &endpoint, None, Value::Null).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        wires.push(json!({"path":format!("/jobs/{{id}}/{action}"),"method":"post","status":200,"request":null,"response":b}));
    }
    for action in ["pause", "resume"] {
        let endpoint = format!("/queue/{action}");
        let (s, b) = call(&f, &c, t, "POST", &endpoint, None, Value::Null).await;
        assert_eq!(s, StatusCode::OK);
        wires.push(
            json!({"path":endpoint,"method":"post","status":200,"request":null,"response":b}),
        );
    }
    let input = json!({"job_ids":[id]});
    let (s, b) = call(&f, &c, t, "PUT", "/queue/order", None, input.clone()).await;
    assert_eq!(s, StatusCode::OK);
    wires.push(
        json!({"path":"/queue/order","method":"put","status":200,"request":input,"response":b}),
    );
    let input = json!({"scope":"standalone","job_ids":[id]});
    let (s, b) = call(&f, &c, t, "PUT", "/queue/order", None, input.clone()).await;
    assert_eq!(s, StatusCode::OK);
    wires.push(
        json!({"path":"/queue/order","method":"put","status":200,"request":input,"response":b}),
    );
    let (s, view) = call(&f, &c, t, "GET", "/queue", None, Value::Null).await;
    assert_eq!(s, StatusCode::OK);
    wires.push(json!({"path":"/queue","method":"get","status":200,"request":null,"response":view}));
    let (s, b) = call(&f, &c, t, "GET", &format!("/jobs/{id}"), None, Value::Null).await;
    assert_eq!(s, StatusCode::OK);
    wires
        .push(json!({"path":"/jobs/{id}","method":"get","status":200,"request":null,"response":b}));
    let (_, order_view) = call(&f, &c, t, "GET", "/queue", None, Value::Null).await;
    let fresh_input =
        json!({"scope":"units","expected_order":order_view["order_version"],"job_ids":[id]});
    let (status, response) =
        call(&f, &c, t, "PUT", "/queue/order", None, fresh_input.clone()).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    wires.push(json!({"path":"/queue/order","method":"put","status":200,"request":fresh_input,"response":response}));
    call(
        &f,
        &c,
        t,
        "POST",
        &format!("/jobs/{id}/pause"),
        None,
        Value::Null,
    )
    .await;
    let (status, response) =
        call(&f, &c, t, "PUT", "/queue/order", None, fresh_input.clone()).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{response}");
    wires.push(json!({"path":"/queue/order","method":"put","status":412,"request":fresh_input,"response":response}));
    sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms())
        .bind(&id)
        .execute(&f.pool)
        .await
        .unwrap();
    for (endpoint, path) in [
        ("/jobs/history?status=completed", "/jobs/history"),
        ("/jobs/filters", "/jobs/filters"),
    ] {
        let (status, response) = call(&f, &c, t, "GET", endpoint, None, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        if path == "/jobs/history" {
            assert_eq!(response["items"][0]["id"], id);
        } else {
            assert_eq!(response["counts"]["completed"], 1);
        }
        wires.push(
            json!({"path":path,"method":"get","status":200,"request":null,"response":response}),
        );
    }
    // Foreign ownership is indistinguishable from missing for every job control/read.
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,active,must_change_password,created_at_ms,updated_at_ms) SELECT 'foreign','foreign','foreign','测试家人',password_hash,'user',1,0,1,1 FROM users WHERE id=?").bind(&user).execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE books SET owner_id='foreign'")
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET owner_id='foreign'")
        .execute(&f.pool)
        .await
        .unwrap();
    for suffix in ["", "/pause", "/resume", "/cancel", "/retry"] {
        let (s, _) = call(
            &f,
            &c,
            t,
            if suffix.is_empty() { "GET" } else { "POST" },
            &format!("/jobs/{id}{suffix}"),
            None,
            Value::Null,
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    let (s, b) = call(&f, &c, t, "GET", "/queue", None, Value::Null).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["active"], json!([]));
    let (s, _) = call(&f, &c, t, "POST", &path, Some("synthetic-foreign"), body).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(
            parent.join("queue-dto.json"),
            serde_json::to_vec_pretty(&json!({"Job":job,"QueueView":view})).unwrap(),
        )
        .unwrap();
        std::fs::write(
            parent.join("queue-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
