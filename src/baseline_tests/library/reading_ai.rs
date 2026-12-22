use super::*;
use crate::tts::reading_ai::{
    self,
    tests::{RING, SERVER},
};
use axum::{routing::post, Json};
use tokio::sync::mpsc;

const MODELS: &str = "/admin/reading-models";
const TEXT: &str = "他从银行取钱，重新打量手里的行李。";
fn edit() -> Value {
    json!({"name":"测试模型","model":"gpt-synthetic","max_output_tokens":1024,"timeout_seconds":5,
        "enabled":true,"shared":false,"api_key_action":"keep"})
}
async fn sample(l: &Library, text: &str) -> Value {
    let b = l.book("不应该外发的书名").await;
    let b = l.chapter(&b, "私有章节").await;
    l.section(chapter(&b, 0), "小节标题", text).await
}
fn selection(p: &Value, s: &Value) -> Value {
    json!({"consent":true,"profile_id":sid(p),"profile_version":version(p),"revision_id":revision(s)})
}

#[tokio::test]
async fn private_models_and_in_flight_revocation_are_enforced() {
    let mut l = Library::new().await;
    let path = l.f._dir.path().join("ring");
    crate::crypto::initialize_file(&path).unwrap();
    let mut draft = edit();
    draft["api_key_action"] = json!("replace");
    draft["api_key"] = json!("not-a-real-token");
    let profile = RING
        .scope(
            path.clone(),
            l.ok("POST", MODELS, None, draft, StatusCode::CREATED),
        )
        .await;
    let service = format!("{MODELS}/{}", sid(&profile));
    let (_,reader,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,
        json!({"username":"reader","display_name":"读者","role":"user","password":"synthetic-reader-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&reader))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("reader", "synthetic-reader-password").await;
    let admin = std::mem::replace(&mut l.cookie, cookie);
    let csrf = std::mem::replace(&mut l.csrf, session["csrf_token"].as_str().unwrap().into());
    let s = sample(&l, TEXT).await;
    let route = format!("/sections/{}/reading-advice", sid(&s));
    l.ok("GET", MODELS, None, Value::Null, StatusCode::FORBIDDEN)
        .await;
    l.ok(
        "POST",
        "/admin/reading-models/verify",
        None,
        json!({"profile_id":sid(&profile),"profile_version":1}),
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(
        l.ok("GET", &route, None, Value::Null, StatusCode::OK).await["items"],
        json!([])
    );
    l.ok(
        "POST",
        &route,
        None,
        selection(&profile, &s),
        StatusCode::NOT_FOUND,
    )
    .await;
    let mut shared = edit();
    shared["shared"] = json!(true);
    let (status, p, _) =
        l.f.call("PUT", &service, &admin, &csrf, Some("\"1\""), shared)
            .await;
    assert_eq!(status, StatusCode::OK);
    let policy = l.ok("GET", &route, None, Value::Null, StatusCode::OK).await;
    assert_eq!(policy["items"][0]["id"], sid(&profile));
    let body = selection(&p, &s);
    assert_eq!(
        l.f.call("POST", &route, &l.cookie, "", None, body.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // The outgoing call must not retain a database writer. A second tab
    // cannot send a duplicate. A revoked service must not deliver late results.
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let resume = std::sync::Arc::new(tokio::sync::Notify::new());
    let (sent, release) = (started.clone(), resume.clone());
    let server=Router::new().route("/v1/chat/completions",post(move ||{
        let (sent,release)=(sent.clone(),release.clone());
        async move{
            sent.notify_one();
            release.notified().await;
            Json(json!({"choices":[{"message":{"role":"assistant","content":reading_ai::tests::SIX},"finish_reason":"stop"}]}))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let initial = RING.scope(
        path,
        SERVER.scope(addr, l.request("POST", &route, None, body.clone())),
    );
    let revoke = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        let (status, error, _) = l.request("POST", &route, None, body).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error["error"]["code"], "READING_AI_BUSY");
        let (status, _, _) =
            l.f.call("PUT", &service, &admin, &csrf, Some("\"2\""), edit())
                .await;
        assert_eq!(status, StatusCode::OK);
        resume.notify_one();
    };
    let ((status, error, _), _) = tokio::join!(initial, revoke);
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert!(error.get("items").is_none());
    handle.abort();
}

#[tokio::test]
async fn export_contract_fixtures_reading_ai() {
    let l = Library::new().await;
    let path = l.f._dir.path().join("ring");
    crate::crypto::initialize_file(&path).unwrap();
    RING.scope(path,async{
    let s = sample(&l, TEXT).await;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let app=Router::new().route("/v1/chat/completions",post(move |headers:HeaderMap,Json(data):Json<Value>|{
        tx.send((headers,data)).unwrap();
        async move{Json(json!({
            "choices":[{"message":{"role":"assistant","content":reading_ai::tests::SIX},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":412,"completion_tokens":54,"total_tokens":466}
        }))}
    }));
    let app=app.route("/v1/models",axum::routing::get(|headers:HeaderMap|async move{
        assert!(headers.get("cookie").is_none()&&headers.get("x-csrf-token").is_none());
        assert_eq!(headers["authorization"],"Bearer unit-token");
        Json(json!({"data":[{"id":"gpt-synthetic"},{"id":"gpt-audio"},{"id":"gpt-synthetic"},{"id":"other"}]}))
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut draft = edit();
    draft["enabled"] = json!(false);
    let mut create=draft.clone();create["api_key_action"]=json!("replace");create["api_key"]=json!("unit-token");
    let saved=l.ok("POST",MODELS,None,create,StatusCode::CREATED).await;
    let verify=format!("{MODELS}/verify");
    let check=json!({"profile_id":sid(&saved),"profile_version":1});
    for bad in [json!({}),json!({"profile_id":"no-version"}),json!({"api_key":null}),json!({"api_key":"unit-token","profile_id":sid(&saved),"profile_version":1})]{
        assert_eq!(l.request("POST",&verify,None,bad).await.0,StatusCode::UNPROCESSABLE_ENTITY);
    }
    let catalog=SERVER.scope(addr,l.ok("POST",&verify,None,check,StatusCode::OK)).await;
    assert_eq!(catalog["models"],json!(["gpt-synthetic"]));
    let draft_catalog=SERVER.scope(addr,l.ok("POST",&verify,None,json!({"api_key":"unit-token"}),StatusCode::OK)).await;
    assert_eq!(draft_catalog["models"],catalog["models"]);
    let path = format!("{MODELS}/{}", sid(&saved));
    let test = format!("{path}/test");
    let route = format!("/sections/{}/reading-advice", sid(&s));
    let consent = json!({"consent":true});
    let policy = l.ok("GET", &route, None, Value::Null, StatusCode::OK).await;
    assert_eq!(policy["items"], json!([]));
    l.ok(
        "POST",
        &route,
        None,
        selection(&saved, &s),
        StatusCode::NOT_FOUND,
    )
    .await;
    for (etag, body, status) in [
        (None, consent.clone(), 428),
        (Some(3), consent.clone(), 412),
        (Some(1), json!({"consent":false}), 422),
        (Some(1), json!({"consent":true,"text":"not allowed"}), 422),
    ] {
        assert_eq!(
            l.request("POST", &test, etag, body).await.0.as_u16(),
            status
        );
    }
    let (status, result, _) = SERVER
        .scope(addr, l.request("POST", &test, Some(1), consent))
        .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(result["revision_id"].is_null());
    assert_eq!(result["checks"].as_array().unwrap().len(), 6);
    let (headers, wire) = calls.try_recv().unwrap();
    assert!(headers.get("cookie").is_none() && headers["authorization"]=="Bearer unit-token");
    assert_eq!(wire["model"], draft["model"]);
    assert_eq!(wire["max_completion_tokens"], 1024);
    assert_eq!(wire["response_format"]["type"], "json_schema");
    let content: Value =
        serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert!(!content.to_string().contains(TEXT));
    assert_eq!(content["targets"].as_array().unwrap().len(), 6);

    draft["enabled"] = json!(true);
    let p = l
        .ok("PUT", &path, Some(1), draft.clone(), StatusCode::OK)
        .await;
    assert_eq!(
        l.ok("GET", MODELS, None, Value::Null, StatusCode::OK).await["items"],
        json!([p])
    );
    let policy = l.ok("GET", &route, None, Value::Null, StatusCode::OK).await;
    assert_eq!(policy["revision_id"], revision(&s));
    assert_eq!(policy["characters"], TEXT.chars().count());
    assert_eq!(
        policy["items"][0]["recipient"],
        "https://api.openai.com"
    );
    assert!(policy["items"][0].get("endpoint_url").is_none());
    let mut request = selection(&p, &s);
    request["cosy_readings"] = json!("行李 xing2 -");
    for (field, value, status) in [
        ("cosy_readings", json!("不合法"), 422),
        ("cosy_readings", Value::Null, 422),
        ("revision_id", json!("stale"), 412),
        ("profile_version", json!(1), 412),
        ("consent", json!(false), 422),
        ("text", json!("extra"), 422),
        ("profile_id", json!("missing"), 404),
    ] {
        let mut bad = request.clone();
        bad[field] = value;
        assert_eq!(
            l.request("POST", &route, None, bad).await.0.as_u16(),
            status,
            "{field}"
        );
    }
    let result = SERVER
        .scope(addr, l.ok("POST", &route, None, request, StatusCode::OK))
        .await;
    assert_eq!(
        result["items"],
        json!([{"phrase":"银行","line":"银行 - hang2","occurrences":1},{"phrase":"重新","line":"重新 chong2 -","occurrences":1}])
    );
    assert_eq!(result["skipped"], 4);
    assert_eq!(result["usage"]["total_tokens"], 466);
    assert_eq!(result["checks"], json!([]));
    assert_eq!(result["revision_id"], revision(&s));
    let (headers, wire) = calls.try_recv().unwrap();
    assert!(headers.get("cookie").is_none() && headers.get("x-csrf-token").is_none());
    let content: Value =
        serde_json::from_str(wire["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(content["text"], TEXT);
    assert_eq!(content.as_object().unwrap().len(), 3);
    assert!(content["focus"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().unwrap().contains("银【行】")));
    assert!(content.get("readings_map").is_some());
    assert!(!wire.to_string().contains("行李 xing2 -"));
    // Manual advice is one consented request even when automatic jobs
    // can process the same revision in multiple windows.
    for (size, expected) in [(12160, StatusCode::OK), (12161, StatusCode::UNPROCESSABLE_ENTITY)] {
        let section = sample(&l, &"春".repeat(size)).await;
        let advice = format!("/sections/{}/reading-advice", sid(&section));
        let limits = l.ok("GET", &advice, None, Value::Null, StatusCode::OK).await;
        assert_eq!(limits["max_characters"], 12160);
        assert_eq!(limits["characters"], size);
        let (status, _, _) = SERVER.scope(addr, l.request("POST", &advice, None, selection(&p, &section))).await;
        assert_eq!(status, expected);
    }
    assert!(calls.try_recv().is_ok());
    assert!(calls.is_empty());
    assert_eq!(
        l.get_section(sid(&s)).await["current_revision"],
        s["current_revision"]
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tts_jobs")
            .fetch_one(&l.f.pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        l.request("DELETE", &path, Some(1), Value::Null).await.0,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        l.request("DELETE", &path, Some(2), Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        l.ok("GET", MODELS, None, Value::Null, StatusCode::OK).await["items"],
        json!([])
    );
    server.abort();
    if let Ok(file) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let file = std::path::Path::new(&file);
        let dto = json!({"ReadingCatalog":catalog,"ReadingModelEdit":draft,"ReadingModel":p,"ReadingAdvice":result,"ReadingPolicy":policy});
        let wires: Vec<Value> = l
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|v| {
                let path = v["path"].as_str().unwrap();
                path.starts_with(MODELS) || path.ends_with("/reading-advice")
            })
            .cloned()
            .collect();
        std::fs::write(file.with_file_name("reading-ai-dto.json"), dto.to_string()).unwrap();
        std::fs::write(
            file.with_file_name("reading-ai-wire.json"),
            json!(wires).to_string(),
        )
        .unwrap();
    }
}).await;
}

#[tokio::test]
async fn encrypted_keys_cannot_be_redirected_and_can_be_rewrapped() {
    let l = Library::new().await;
    let path = l.f._dir.path().join("unit-ring");
    crate::crypto::initialize_file(&path).unwrap();
    let ring = crate::crypto::MasterKeyRing::load(&path).unwrap();
    let token = uuid::Uuid::new_v4().to_string();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let resume = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = resume.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap| {
            let auth = headers["authorization"].to_str().unwrap().to_owned();
            tx.send(auth.clone()).unwrap();
            let release = release.clone();
            async move {
                release.notified().await;
                (StatusCode::UNAUTHORIZED, auth)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    RING.scope(path, async {
        let mut body = edit();
        body["api_key_action"] = json!("replace");
        body["api_key"] = json!(token);
        let saved = l.ok("POST", MODELS, None, body, StatusCode::CREATED).await;
        let id = sid(&saved);
        assert_eq!(saved["has_api_key"], true);
        let url = format!("{MODELS}/{id}");
        assert!(!saved.to_string().contains(&token));
        let sql = "SELECT secret_envelope FROM reading_models";
        let before: Vec<u8> = sqlx::query_scalar(sql).fetch_one(&l.f.pool).await.unwrap();
        assert!(!String::from_utf8_lossy(&before).contains(&token));
        let mut tx = l.f.pool.begin().await.unwrap();
        reading_ai::rewrap(&mut tx, &ring).await.unwrap();
        tx.commit().await.unwrap();
        let after: Vec<u8> = sqlx::query_scalar(sql).fetch_one(&l.f.pool).await.unwrap();
        assert_ne!(before, after);
        let mut change = edit();
        change["endpoint_url"] = json!("https://example.invalid");
        l.ok(
            "PUT",
            &url,
            Some(1),
            change.clone(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
        let kept = l.ok("PUT", &url, Some(1), edit(), StatusCode::OK).await;
        assert_eq!(kept["has_api_key"], true);
        let probe = format!("{url}/test");
        let first = SERVER.scope(
            addr,
            l.request("POST", &probe, Some(2), json!({"consent":true})),
        );
        let duplicate = async {
            let auth = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(auth, format!("Bearer {token}"));
            assert_eq!(
                l.request("POST", &probe, Some(2), json!({"consent":true}))
                    .await
                    .0,
                StatusCode::TOO_MANY_REQUESTS
            );
            resume.notify_one();
        };
        let ((status, result, _), _) = tokio::join!(first, duplicate);
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(result["error"]["code"], "READING_AI_AUTH");
        assert!(!result.to_string().contains(&token));
        assert!(rx.is_empty());
        let mut change = edit();
        change["api_key_action"] = json!("clear");
        l.ok(
            "PUT",
            &url,
            Some(2),
            change.clone(),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
        change["enabled"] = json!(false);
        let cleared = l.ok("PUT", &url, Some(2), change, StatusCode::OK).await;
        assert_eq!(cleared["has_api_key"], false);
    })
    .await;
    server.abort();
}
