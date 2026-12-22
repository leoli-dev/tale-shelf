use super::*;

async fn admission(
    a: &AudioFixture,
    path: &str,
    body: Value,
    key: &str,
    version: i64,
) -> (StatusCode, Value) {
    admission_headers(a, path, body, key, &[&version.to_string()]).await
}
async fn admission_headers(
    a: &AudioFixture,
    path: &str,
    body: Value,
    key: &str,
    versions: &[&str],
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1{path}"))
        .header("origin", "https://localhost")
        .header("cookie", &a.c)
        .header("x-csrf-token", &a.t)
        .header("content-type", "application/json")
        .header("idempotency-key", key);
    for version in versions {
        request = request.header("x-preset-version", *version);
    }
    let response =
        a.f.app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
    let status = response.status();
    (
        status,
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap(),
    )
}

#[tokio::test]
async fn preset_configuration_precondition_fences_both_admissions_and_replay_precedes_it() {
    let a = AudioFixture::new().await;
    let selection = a.selection(&a.m, "fake-low", json!({"speed":1.0})).await;
    let id = selection["preset_id"].as_str().unwrap();
    let single = format!("/sections/{}/generate", a.s);
    let batch_path = format!("/books/{}/generate-batch", a.b);
    let preview_path = format!("{batch_path}/preview");
    let batch = json!({"scope":{"kind":"book"},"preset_id":id,"skip_existing":false});
    let (status, estimate) = admission(&a, &preview_path, batch.clone(), "estimate", 1).await;
    assert_eq!(status, StatusCode::OK, "{estimate}");
    assert_eq!(estimate["will_queue"], 1);
    sqlx::query("UPDATE tts_presets SET version=2,options_json='{\"speed\":0.85}' WHERE id=?")
        .bind(id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    for flag in [0, 1] {
        sqlx::query("UPDATE tts_models SET enabled=?")
            .bind(flag)
            .execute(&a.f.pool)
            .await
            .unwrap();
        for (path, body) in [
            (&single, selection.clone()),
            (&batch_path, batch.clone()),
            (&preview_path, batch.clone()),
        ] {
            let (status, error) = admission(&a, path, body, "stale-confirmation", 1).await;
            assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{error}");
            assert_eq!(error["error"]["code"], "VERSION_MISMATCH");
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_jobs")
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
    let (status, original) = admission(&a, &single, selection.clone(), "lost-single", 2).await;
    assert_eq!(status, StatusCode::CREATED, "{original}");
    assert_eq!(original["options"]["speed"], 0.85);
    sqlx::query(
        "UPDATE tts_presets SET version=3,name='已更名',options_json='{\"speed\":1.25}' WHERE id=?",
    )
    .bind(id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(
        admission(&a, &single, selection.clone(), "lost-single", 2).await,
        (StatusCode::CREATED, original.clone())
    );
    let (status, submitted) = admission(&a, &batch_path, batch.clone(), "lost-batch", 3).await;
    assert_eq!(status, StatusCode::CREATED, "{submitted}");
    assert_eq!(submitted["queued"], 1);
    sqlx::query("DELETE FROM tts_presets WHERE id=?")
        .bind(id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        admission(&a, &single, selection.clone(), "lost-single", 2).await,
        (StatusCode::CREATED, original.clone())
    );
    assert_eq!(
        admission(&a, &batch_path, batch.clone(), "lost-batch", 3).await,
        (StatusCode::CREATED, submitted.clone())
    );
    for headers in [&["bad"][..], &["1", "2"][..], &["0"][..]] {
        assert_eq!(
            admission_headers(&a, &single, selection.clone(), "lost-single", headers).await,
            (StatusCode::CREATED, original.clone())
        );
        assert_eq!(
            admission_headers(&a, &batch_path, batch.clone(), "lost-batch", headers).await,
            (StatusCode::CREATED, submitted.clone())
        );
        assert_eq!(
            admission_headers(
                &a,
                &single,
                selection.clone(),
                "new-invalid-header",
                headers
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_jobs")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn audition_scope_requires_exact_public_configuration_or_admin_inventory() {
    let a = AudioFixture::new().await;
    let (status, clip) = a
        .call(
            "POST",
            "/tts/demos",
            json!({"model_id":a.m,"voice_key":"fake-low","options":{}}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (_,user,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"audition-user","display_name":"合成读者","role":"user","password":"synthetic-audition-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(user["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (session, cookie) =
        a.f.login("audition-user", "synthetic-audition-password")
            .await;
    let token = session["csrf_token"].as_str().unwrap();
    let path = format!("/tts/demos/{}", clip["id"].as_str().unwrap());
    assert_eq!(
        a.f.call("GET", &path, &cookie, token, None, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let selection = a.selection(&a.m, "fake-low", json!({})).await;
    // Restored migration rows can omit schema defaults without rewriting storage.
    let preset_id = selection["preset_id"].as_str().unwrap();
    sqlx::query("UPDATE tts_presets SET options_json='{}' WHERE id=?")
        .bind(preset_id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (_, catalogue, _) =
        a.f.call("GET", "/tts/presets", &cookie, token, None, Value::Null)
            .await;
    let projected = catalogue["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == preset_id)
        .unwrap();
    assert_eq!(projected["options"]["speed"], 1.0);
    let (status, admitted, _) =
        a.f.call(
            "POST",
            "/tts/demos",
            &cookie,
            token,
            None,
            selection.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(admitted["id"], clip["id"]);
    let raw: String = sqlx::query_scalar("SELECT options_json FROM tts_presets WHERE id=?")
        .bind(preset_id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(raw, "{}");
    assert_eq!(
        a.f.call("GET", &path, &cookie, token, None, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let job = worker.claim().await.unwrap().unwrap();
    worker.execute(&job).await.unwrap();
    let file = format!("{path}/file");
    assert_eq!(
        a.f.call("HEAD", &file, &cookie, token, None, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    // The normalized public configuration authorizes a different listener's
    // shared cache, including native conditional and optional Range semantics.
    let etag = format!(r#""{}""#, clip["id"].as_str().unwrap());
    for (method, headers, expected) in [
        (
            "GET",
            vec![("range", "bytes=0-9".to_string())],
            StatusCode::PARTIAL_CONTENT,
        ),
        (
            "GET",
            vec![
                ("range", "bytes=0-9".to_string()),
                ("if-none-match", format!("W/{etag}")),
            ],
            StatusCode::NOT_MODIFIED,
        ),
        (
            "GET",
            vec![
                ("range", "bytes=0-9".to_string()),
                ("if-range", r#""other""#.to_string()),
            ],
            StatusCode::OK,
        ),
        (
            "HEAD",
            vec![("range", "invalid".to_string())],
            StatusCode::OK,
        ),
        (
            "GET",
            vec![
                ("range", "bytes=0-9".to_string()),
                ("range", "bytes=10-19".to_string()),
            ],
            StatusCode::RANGE_NOT_SATISFIABLE,
        ),
    ] {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{file}"))
            .header("cookie", &cookie);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response =
            a.f.app
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::PARTIAL_CONTENT {
            assert_eq!(
                to_bytes(response.into_body(), 65536).await.unwrap().len(),
                10
            );
        }
    }
    sqlx::query("UPDATE tts_presets SET enabled=0,migration_book_id=? WHERE id=?")
        .bind(&a.b)
        .bind(selection["preset_id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    for endpoint in [&path, &file] {
        assert_eq!(
            a.f.call(
                if endpoint.ends_with("/file") {
                    "HEAD"
                } else {
                    "GET"
                },
                endpoint,
                &cookie,
                token,
                None,
                Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            a.f.call(
                if endpoint.ends_with("/file") {
                    "HEAD"
                } else {
                    "GET"
                },
                endpoint,
                &a.c,
                &a.t,
                None,
                Value::Null
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        a.f.call(
            "POST",
            "/tts/demos",
            &cookie,
            token,
            None,
            json!({"model_id":a.m,"voice_key":"fake-low"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for payload in [
        json!({"preset_id":null}),
        json!({"model_id":a.m,"voice_key":"fake-low","options":null}),
        json!({"preset_id":"x","model_id":null}),
    ] {
        assert_eq!(
            a.call("POST", "/tts/demos", payload).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}

#[test]
fn preset_version_is_one_canonical_positive_header() {
    use axum::http::{HeaderMap, HeaderValue};
    let mut headers = HeaderMap::new();
    assert_eq!(crate::tts::queue::preset_version(&headers).unwrap(), None);
    for invalid in [
        "",
        "0",
        "-1",
        "+1",
        "01",
        "1, 2",
        " 1",
        "1.0",
        "9223372036854775808",
    ] {
        headers.insert("x-preset-version", HeaderValue::from_str(invalid).unwrap());
        assert!(
            crate::tts::queue::preset_version(&headers).is_err(),
            "{invalid}"
        );
    }
    headers.insert("x-preset-version", HeaderValue::from_static("2"));
    assert_eq!(
        crate::tts::queue::preset_version(&headers).unwrap(),
        Some(2)
    );
    headers.append("x-preset-version", HeaderValue::from_static("3"));
    assert!(crate::tts::queue::preset_version(&headers).is_err());
}
