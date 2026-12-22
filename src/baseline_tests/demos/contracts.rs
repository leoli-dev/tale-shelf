use super::*;
async fn request(
    a: &DemoFixture,
    method: &str,
    path: &str,
    cookie: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> (u16, Value, Value, usize) {
    let mut r = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("origin", "https://localhost")
        .header("content-type", "application/json");
    if !cookie.is_empty() {
        r = r.header("cookie", cookie);
        if method == "POST" {
            r = r.header("x-csrf-token", &a.t);
        }
    }
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let res =
        a.f.app
            .clone()
            .oneshot(r.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
    let status = res.status().as_u16();
    let headers: serde_json::Map<String, Value> = res
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap())))
        .collect();
    let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
    let output = if bytes.is_empty() || headers.get("content-type") == Some(&json!("audio/mpeg")) {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, output, Value::Object(headers), bytes.len())
}
#[tokio::test]
async fn demo_auth_validation_and_visibility() {
    let a = DemoFixture::new().await;
    let clip = a.enable().await;
    let path = format!("/tts/demos/{}", clip["id"].as_str().unwrap());
    let file = format!("{path}/file");
    for endpoint in [&path, &file] {
        assert_eq!(
            request(&a, "GET", endpoint, "", &[], Value::Null).await.0,
            401
        );
    }
    assert_eq!(
        request(&a, "GET", &file, &a.c, &[], Value::Null).await.0,
        404
    );
    assert_eq!(
        request(&a, "GET", "/tts/demos/missing", &a.c, &[], Value::Null)
            .await
            .0,
        404
    );
    let (s, _, _) =
        a.f.call(
            "POST",
            "/tts/demos",
            &a.c,
            "",
            None,
            json!({"model_id":a.m,"voice_key":"fake-low"}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    for body in [
        json!({"model_id":a.m,"voice_key":"missing"}),
        json!({"model_id":a.m,"voice_key":"fake-low","options":{"language":"invalid"}}),
        json!({"model_id":"missing","voice_key":"fake-low"}),
        json!({"model_id":a.m,"voice_key":"fake-low","text":"arbitrary"}),
    ] {
        assert_eq!(
            request(&a, "POST", "/tts/demos", &a.c, &[], body).await.0,
            422
        );
    }
    a.run().await;
    sqlx::query("UPDATE tts_models SET enabled=0 WHERE id=?")
        .bind(&a.m)
        .execute(&a.f.pool)
        .await
        .unwrap();
    for endpoint in [&path, &file] {
        assert_eq!(
            request(&a, "GET", endpoint, &a.c, &[], Value::Null).await.0,
            200
        );
    }
    sqlx::query("UPDATE tts_models SET enabled=1 WHERE id=?")
        .bind(&a.m)
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_providers SET enabled=0 WHERE id=?")
        .bind(&a.p)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        request(&a, "GET", &file, &a.c, &[], Value::Null).await.0,
        404
    );
}
#[tokio::test]
async fn export_contract_fixtures_demos() {
    let a = DemoFixture::new().await;
    a.patch(json!({"enabled":true})).await;
    let input = json!({"model_id":a.m,"voice_key":"fake-low","options":{}});
    let mut wires = Vec::new();
    let mut clip = Value::Null;
    for expected in [202, 200] {
        let (status, response, headers, bytes) =
            request(&a, "POST", "/tts/demos", &a.c, &[], input.clone()).await;
        assert_eq!(status, expected);
        clip = response.clone();
        wires.push(json!({"path":"/tts/demos","method":"post","status":status,"request":input,"response":response,"headers":headers,"bytes":bytes}));
    }
    a.run().await;
    let path = format!("/tts/demos/{}", clip["id"].as_str().unwrap());
    let (status, ready, headers, bytes) = request(&a, "GET", &path, &a.c, &[], Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(ready["status"], "ready");
    wires.push(json!({"path":"/tts/demos/{id}","method":"get","status":status,"response":ready,"headers":headers,"bytes":bytes}));
    let file = format!("{path}/file");
    let etag = format!("\"{}\"", clip["id"].as_str().unwrap());
    for (method, hs, expected) in [
        ("GET", vec![], 200),
        ("HEAD", vec![], 200),
        ("GET", vec![("range", "bytes=0-9")], 206),
        ("GET", vec![("range", "bytes=999999999-")], 416),
        ("GET", vec![("if-none-match", etag.as_str())], 304),
        (
            "GET",
            vec![("range", "bytes=0-9"), ("if-range", "\"other\"")],
            200,
        ),
    ] {
        let (status, response, headers, bytes) =
            request(&a, method, &file, &a.c, &hs, Value::Null).await;
        assert_eq!(status, expected);
        assert_eq!(headers["vary"], "Cookie");
        assert_eq!(headers["accept-ranges"], "bytes");
        if expected == 206 {
            assert_eq!(bytes, 10);
        }
        if method == "HEAD" || expected == 304 {
            assert_eq!(bytes, 0);
        }
        wires.push(json!({"path":"/tts/demos/{id}/file","method":method.to_lowercase(),"status":status,"response":response,"headers":headers,"bytes":bytes}));
    }
    // Every authenticated listener may share the same protected cache; regeneration is admin only.
    let (_,u,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"listener","display_name":"合成听众","role":"user","password":"synthetic-listener-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(u["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (session, c) = a.f.login("listener", "synthetic-listener-password").await;
    assert_eq!(request(&a, "GET", &file, &c, &[], Value::Null).await.0, 404);
    super::super::section_audio::fixture_selection(&a.f, &a.m, "fake-low", json!({})).await;
    assert_eq!(request(&a, "GET", &file, &c, &[], Value::Null).await.0, 200);
    let regen = format!("/admin/tts/models/{}/demo/regenerate", a.m);
    let (s, _, _) =
        a.f.call(
            "POST",
            &regen,
            &c,
            session["csrf_token"].as_str().unwrap(),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    a.patch(json!({"default_voice_key":"fake-low"})).await;
    let (status, response, headers, bytes) =
        request(&a, "POST", &regen, &a.c, &[], Value::Null).await;
    assert_eq!(status, 202);
    assert_ne!(response["id"], ready["id"]);
    wires.push(json!({"path":"/admin/tts/models/{id}/demo/regenerate","method":"post","status":status,"response":response,"headers":headers,"bytes":bytes}));
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let dir = std::path::Path::new(&path);
        std::fs::write(
            dir.with_file_name("demo-dto.json"),
            serde_json::to_vec_pretty(&json!({"DemoClip":ready})).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.with_file_name("demo-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
