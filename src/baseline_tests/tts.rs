use super::*;
use crate::tts::{self, routes::TtsState, TtsAdapter};
use sqlx::Row;
pub(super) async fn fixture(keyring: bool) -> Fixture {
    fixture_with_http(keyring, "").await
}
pub(super) async fn fixture_with_http(keyring: bool, exceptions: &str) -> Fixture {
    let mut f = Fixture::new().await;
    let auth = auth::AuthState::new(f.pool.clone(), "https://localhost").unwrap();
    let path = f._dir.path().join("synthetic-master-ring");
    if keyring {
        crate::crypto::initialize_file(&path).unwrap();
    }
    let mut state = TtsState::configured(auth.clone(), keyring.then_some(path), true);
    state.http_exceptions = exceptions.into();
    f.app = http::router_with(
        auth::routes(auth.clone())
            .merge(tts::queue::routes_with_exceptions(
                crate::library::LibraryState {
                    auth: auth.clone(),
                    files: f.files.clone(),
                },
                exceptions.into(),
            ))
            .merge(tts::routes::routes_with(state)),
    );
    f
}
async fn create(f: &Fixture, c: &str, csrf: &str, extra: Value) -> Value {
    let mut input = json!({"kind":"fake","label":"合成测试来源"});
    input
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let (s, b, _) = f
        .call("POST", "/admin/tts/providers", c, csrf, None, input)
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    b
}
pub(super) async fn admin(f: &Fixture) -> (String, String) {
    let (a, c) = f.login("admin", PASSWORD).await;
    (c, a["csrf_token"].as_str().unwrap().into())
}
#[tokio::test]
async fn keyring_missing_rejects_secret() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (s, b, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"测试","secret":"synthetic-not-a-real-key"}),
        )
        .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(b["error"]["code"], "KEYRING_UNAVAILABLE");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_providers")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        0
    );
    create(&f, &c, &t, json!({})).await;
}
#[tokio::test]
async fn secret_never_serialized() {
    let f = fixture(true).await;
    let (c, t) = admin(&f).await;
    let secret = "synthetic-private-provider-secret";
    let p = create(&f, &c, &t, json!({"secret":secret})).await;
    assert_eq!(p["has_secret"], true);
    let id = p["id"].as_str().unwrap();
    let path = format!("/admin/tts/providers/{id}");
    for (method, suffix) in [
        ("GET", ""),
        ("GET", "/models"),
        ("GET", "/voices"),
        ("POST", "/test"),
        ("POST", "/refresh"),
    ] {
        let (s, b, _) = f
            .call(
                method,
                &format!("{path}{suffix}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert!(!b.to_string().contains(secret));
        assert!(!b.to_string().contains("envelope"));
    }
    let (_, b, _) = f
        .call("GET", "/admin/tts/providers", &c, &t, None, Value::Null)
        .await;
    assert!(!b.to_string().contains(secret));
    let stored: Vec<u8> =
        sqlx::query_scalar("SELECT secret_envelope FROM tts_providers WHERE id=?")
            .bind(id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains(secret));
    let ring =
        crate::crypto::MasterKeyRing::load(&f._dir.path().join("synthetic-master-ring")).unwrap();
    assert_eq!(
        &**tts::secrets::decrypt(&ring, uuid::Uuid::parse_str(id).unwrap(), "fake", &stored)
            .as_ref()
            .unwrap(),
        secret
    );
    assert!(tts::secrets::decrypt(&ring, uuid::Uuid::new_v4(), "fake", &stored).is_err());
    let (s, b, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            Some("\"1\""),
            json!({"label":"改名"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["has_secret"], true);
    let (s, b, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            Some("\"2\""),
            json!({"secret":null}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["has_secret"], false);
    let (s, b, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            Some("\"3\""),
            json!({"secret":"replacement-synthetic-key"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["has_secret"], true);
    assert!(!b.to_string().contains("replacement-synthetic-key"));
}
#[tokio::test]
async fn catalog_refresh_upsert_present_flags() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let p = create(&f, &c, &t, json!({})).await;
    let id = p["id"].as_str().unwrap();
    let path = format!("/admin/tts/providers/{id}");
    let (_, v, _) = f
        .call(
            "POST",
            &format!("{path}/voices"),
            &c,
            &t,
            None,
            json!({"voice_key":"manual","display_name":"保留声音"}),
        )
        .await;
    assert_eq!(v["kind"], "manual");
    sqlx::query("UPDATE tts_models SET enabled=1,display_name='管理员名称',default_voice_key='fake-low',default_options_json='{\"speed\":1.5}',sort_order=7 WHERE provider_id=? AND model_key='fake-fast'").bind(id).execute(&f.pool).await.unwrap();
    let original: Vec<(String, String)> = sqlx::query_as(
        "SELECT id,model_key FROM tts_models WHERE provider_id=? ORDER BY model_key",
    )
    .bind(id)
    .fetch_all(&f.pool)
    .await
    .unwrap();
    let mut cat = tts::adapters::fake::catalog();
    cat.models.pop();
    cat.voices.pop();
    let mut tx = f.pool.begin().await.unwrap();
    let result = tts::catalog::upsert(&mut tx, id, cat).await.unwrap();
    assert_eq!(result.models_missing, 1);
    assert_eq!(result.models_new, 0);
    tx.commit().await.unwrap();
    let rows = sqlx::query("SELECT * FROM tts_models WHERE provider_id=? ORDER BY model_key")
        .bind(id)
        .fetch_all(&f.pool)
        .await
        .unwrap();
    assert!(rows[0].get::<bool, _>("enabled"));
    assert_eq!(rows[0].get::<String, _>("display_name"), "管理员名称");
    assert_eq!(rows[0].get::<i64, _>("sort_order"), 7);
    assert!(!rows[1].get::<bool, _>("present"));
    assert!(sqlx::query_scalar::<_, bool>(
        "SELECT present FROM tts_voices WHERE voice_key='manual'"
    )
    .fetch_one(&f.pool)
    .await
    .unwrap());
    let (s, b, _) = f
        .call(
            "POST",
            &format!("{path}/refresh"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["models_new"], 0);
    assert_eq!(b["models_missing"], 0);
    let current: Vec<(String, String)> = sqlx::query_as(
        "SELECT id,model_key FROM tts_models WHERE provider_id=? ORDER BY model_key",
    )
    .bind(id)
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(original, current);
}
#[tokio::test]
async fn admin_routes_require_admin() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let p = create(&f, &c, &t, json!({})).await;
    let pid = p["id"].as_str().unwrap();
    let model: String = sqlx::query_scalar("SELECT id FROM tts_models LIMIT 1")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET role='user'")
        .execute(&f.pool)
        .await
        .unwrap();
    for (method, path, body) in [
        ("GET", "/admin/tts/kinds".into(), Value::Null),
        ("GET", "/admin/tts/providers".into(), Value::Null),
        (
            "POST",
            "/admin/tts/providers".into(),
            json!({"kind":"fake","label":"测试"}),
        ),
        ("GET", format!("/admin/tts/providers/{pid}"), Value::Null),
        (
            "PATCH",
            format!("/admin/tts/providers/{pid}"),
            json!({"enabled":false}),
        ),
        ("DELETE", format!("/admin/tts/providers/{pid}"), Value::Null),
        (
            "POST",
            format!("/admin/tts/providers/{pid}/test"),
            Value::Null,
        ),
        (
            "POST",
            format!("/admin/tts/providers/{pid}/refresh"),
            Value::Null,
        ),
        (
            "GET",
            format!("/admin/tts/providers/{pid}/models"),
            Value::Null,
        ),
        (
            "GET",
            format!("/admin/tts/providers/{pid}/voices"),
            Value::Null,
        ),
        (
            "POST",
            format!("/admin/tts/providers/{pid}/voices"),
            json!({"voice_key":"x","display_name":"x"}),
        ),
        (
            "PATCH",
            format!("/admin/tts/models/{model}"),
            json!({"enabled":true}),
        ),
        ("DELETE", "/admin/tts/voices/missing".into(), Value::Null),
    ] {
        let (s, _, _) = f
            .call(method, &path, &c, &t, Some("\"1\""), body.clone())
            .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {path}");
        let (s, _, _) = f.call(method, &path, "", "", Some("\"1\""), body).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
}
#[tokio::test]
async fn user_catalog_only_enabled_presets_and_retired_models() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let provider = create(&f, &c, &t, json!({})).await;
    let pid = provider["id"].as_str().unwrap();
    assert_eq!(
        f.call("GET", "/tts/presets", &c, &t, None, Value::Null)
            .await
            .1["items"],
        json!([])
    );
    let model: String = sqlx::query_scalar("SELECT id FROM tts_models ORDER BY id LIMIT 1")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET enabled=1,default_voice_key='fake-low'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        f.call("GET", "/tts/presets", &c, &t, None, Value::Null)
            .await
            .1["items"],
        json!([])
    );
    for path in [
        "/tts/models".to_string(),
        "/tts/generation-models".to_string(),
        format!("/tts/models/{model}/voices"),
    ] {
        assert_eq!(
            f.call("GET", &path, &c, &t, None, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
    }
    let selection =
        super::section_audio::fixture_selection(&f, &model, "fake-low", json!({"speed":1.25}))
            .await;
    let id = selection["preset_id"].as_str().unwrap();
    sqlx::query("UPDATE tts_models SET enabled=0")
        .execute(&f.pool)
        .await
        .unwrap();
    let list = f
        .call("GET", "/tts/presets", &c, &t, None, Value::Null)
        .await
        .1;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], id);
    assert!(list["items"][0].get("base_url").is_none());
    for sql in [
        "UPDATE tts_presets SET enabled=0",
        "UPDATE tts_models SET present=0",
        "UPDATE tts_providers SET enabled=0",
    ] {
        sqlx::query(sql).execute(&f.pool).await.unwrap();
        assert_eq!(
            f.call("GET", "/tts/presets", &c, &t, None, Value::Null)
                .await
                .1["items"],
            json!([])
        );
        sqlx::query("UPDATE tts_presets SET enabled=1")
            .execute(&f.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_models SET present=1")
            .execute(&f.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_providers SET enabled=1 WHERE id=?")
            .bind(pid)
            .execute(&f.pool)
            .await
            .unwrap();
    }
}
#[tokio::test]
async fn tts_provider_preconditions_validation_and_cascade() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let p = create(&f, &c, &t, json!({})).await;
    let path = format!("/admin/tts/providers/{}", p["id"].as_str().unwrap());
    for (method, etag, status, body) in [
        ("PATCH", None, 428, json!({"label":"x"})),
        ("PATCH", Some("\"99\""), 412, json!({"label":"x"})),
        ("DELETE", None, 428, Value::Null),
        ("PATCH", Some("\"1\""), 422, json!({"chunk_chars":5001})),
        ("PATCH", Some("\"1\""), 422, json!({"enabled":null})),
        ("PATCH", Some("\"1\""), 422, json!({"kind":"xai"})),
        (
            "PATCH",
            Some("\"1\""),
            422,
            json!({"settings":{"unknown":true}}),
        ),
    ] {
        let (s, b, _) = f.call(method, &path, &c, &t, etag, body).await;
        assert_eq!(s.as_u16(), status, "{b}");
    }
    let (s, _, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            "",
            Some("\"1\""),
            json!({"enabled":false}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, b, _) = f
        .call("DELETE", &path, &c, &t, Some("\"1\""), Value::Null)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    for table in ["tts_providers", "tts_models", "tts_voices"] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&f.pool)
                .await
                .unwrap(),
            0
        );
    }
}
#[tokio::test]
async fn tts_voice_scoping_pagination_manual_delete() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let p = create(&f, &c, &t, json!({})).await;
    let id = p["id"].as_str().unwrap();
    let path = format!("/admin/tts/providers/{id}/voices");
    let model: String = sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='fake-fast'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET enabled=1")
        .execute(&f.pool)
        .await
        .unwrap();
    let (s, manual, _) = f
        .call(
            "POST",
            &path,
            &c,
            &t,
            None,
            json!({"voice_key":"my-voice","display_name":"手动","model_key":"fake-fast"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _, _) = f
        .call(
            "POST",
            &path,
            &c,
            &t,
            None,
            json!({"voice_key":"my-voice","display_name":"重复","model_key":"fake-fast"}),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (_, b, _) = f
        .call(
            "GET",
            &format!("/admin/tts/models/{model}/voices"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(b["items"].as_array().unwrap().len(), 3);
    assert!(b["items"][0].get("id").is_none());
    let builtin: String =
        sqlx::query_scalar("SELECT id FROM tts_voices WHERE kind='builtin' LIMIT 1")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let (s, _, _) = f
        .call(
            "DELETE",
            &format!("/admin/tts/voices/{builtin}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    for n in 0..52 {
        let (s, _, _) = f
            .call(
                "POST",
                &path,
                &c,
                &t,
                None,
                json!({"voice_key":format!("v{n}"),"display_name":format!("声音{n}")}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let (_, b, _) = f.call("GET", &path, &c, &t, None, Value::Null).await;
    assert_eq!(b["items"].as_array().unwrap().len(), 50);
    let cursor = b["next_cursor"].as_str().unwrap();
    let (_, next, _) = f
        .call(
            "GET",
            &format!("{path}?cursor={cursor}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(next["items"].as_array().unwrap().len(), 5);
    assert!(next["next_cursor"].is_null());
    let user_path = format!("/admin/tts/models/{model}/voices");
    let (_, first, _) = f.call("GET", &user_path, &c, &t, None, Value::Null).await;
    assert_eq!(first["items"].as_array().unwrap().len(), 50);
    let cursor = first["next_cursor"].as_str().unwrap();
    let (_, last, _) = f
        .call(
            "GET",
            &format!("{user_path}?cursor={cursor}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(last["items"].as_array().unwrap().len(), 5);
    assert!(last["next_cursor"].is_null());
    let keys: std::collections::HashSet<_> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(last["items"].as_array().unwrap())
        .map(|v| v["voice_key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), 55);
    for route in [&path, &user_path] {
        let (s, _, _) = f
            .call(
                "GET",
                &format!("{route}?limit=1"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
    let (s, _, _) = f
        .call(
            "DELETE",
            &format!("/admin/tts/voices/{}", manual["id"].as_str().unwrap()),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}
#[tokio::test]
async fn fake_adapter_mp3_and_faults() {
    let a = tts::adapters::fake::FakeAdapter;
    let http = tts::registry::http_client(60).unwrap();
    let url = reqwest::Url::parse("internal:").unwrap();
    let settings = json!({});
    let ctx = tts::ProviderCtx {
        base_url: &url,
        secret: None,
        settings: &settings,
        http: &http,
    };
    let options = json!({"speed":1.0}).as_object().unwrap().clone();
    let audio = a
        .synthesize(
            &ctx,
            tts::SynthRequest {
                model_key: "fake-fast",
                voice_key: "fake-low",
                text: "合成",
                options: &options,
            },
        )
        .await
        .unwrap_or_else(|_| panic!("fake failed"));
    assert!(audio.mp3.len() > 1000);
    assert!(audio.mp3.starts_with(b"ID3") || audio.mp3[0] == 255);
    assert_eq!(audio.duration_ms, Some(1000));
    for marker in ["429", "500", "auth", "offline", "bad", "invalid"] {
        let e = a
            .synthesize(
                &ctx,
                tts::SynthRequest {
                    model_key: "fake-fast",
                    voice_key: "fake-high",
                    text: &format!("[[fail:{marker}]]"),
                    options: &options,
                },
            )
            .await
            .err()
            .unwrap();
        assert!(e.safe_message().chars().count() <= 300);
        match (marker, e) {
            ("429", tts::AdapterError::RateLimited { .. })
            | ("500", tts::AdapterError::Unavailable(_))
            | ("auth", tts::AdapterError::Auth(_))
            | ("offline", tts::AdapterError::Offline(_))
            | ("bad", tts::AdapterError::BadResponse(_))
            | ("invalid", tts::AdapterError::InvalidRequest(_)) => (),
            _ => panic!("wrong fault"),
        }
    }
}

#[tokio::test]
async fn tts_missing_resources_and_validation() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    for (method, path, body) in [
        ("GET", "/admin/tts/providers/missing", Value::Null),
        (
            "PATCH",
            "/admin/tts/providers/missing",
            json!({"label":"测试"}),
        ),
        ("DELETE", "/admin/tts/providers/missing", Value::Null),
        ("POST", "/admin/tts/providers/missing/test", Value::Null),
        ("POST", "/admin/tts/providers/missing/refresh", Value::Null),
        ("GET", "/admin/tts/providers/missing/models", Value::Null),
        ("GET", "/admin/tts/providers/missing/voices", Value::Null),
        (
            "POST",
            "/admin/tts/providers/missing/voices",
            json!({"voice_key":"test","display_name":"测试"}),
        ),
        (
            "PATCH",
            "/admin/tts/models/missing",
            json!({"enabled":true}),
        ),
        ("DELETE", "/admin/tts/voices/missing", Value::Null),
        ("GET", "/admin/tts/models/missing/voices", Value::Null),
    ] {
        let (s, b, _) = f.call(method, path, &c, &t, Some("\"1\""), body).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{method} {path}: {b}");
    }
    for input in [
        json!({"kind":"voicestudio","label":"测试","settings":{"auth_header":"basic"}}),
        json!({"kind":"fake","label":""}),
        json!({"kind":"fake","label":"测试","max_concurrency":null}),
        json!({"kind":"fake","label":"测试","max_concurrency":17}),
        json!({"kind":"fake","label":"测试","request_timeout_s":9}),
        json!({"kind":"fake","label":"测试","settings":{"secret":"not-allowed"}}),
    ] {
        let (s, _, _) = f
            .call("POST", "/admin/tts/providers", &c, &t, None, input)
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let p = create(&f, &c, &t, json!({})).await;
    let id = p["id"].as_str().unwrap();
    let model: String = sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? LIMIT 1")
        .bind(id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    for body in [
        json!({"default_options":{"unknown":1}}),
        json!({"default_options":{"speed":5}}),
        json!({"default_voice_key":"unavailable"}),
        json!({"enabled":null}),
    ] {
        let (s, _, _) = f
            .call(
                "PATCH",
                &format!("/admin/tts/models/{model}"),
                &c,
                &t,
                None,
                body,
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (s, b, _) = f
        .call(
            "PATCH",
            &format!("/admin/tts/models/{model}"),
            &c,
            &t,
            None,
            json!({"default_options":{}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["default_options"], json!({"speed":1.0}));
    let auth = auth::AuthState::new(f.pool.clone(), "https://localhost").unwrap();
    let mut disabled = f;
    disabled.app = http::router_with(auth::routes(auth.clone()).merge(tts::routes::routes_with(
        TtsState::configured(auth, None, false),
    )));
    let (s, kinds, _) = disabled
        .call("GET", "/admin/tts/kinds", &c, &t, None, Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(kinds.as_array().unwrap().len(), 4);
    assert_eq!(kinds[3]["kind"], "factory");
    assert_eq!(kinds[0]["kind"], "minimax");
    assert_eq!(kinds[1]["kind"], "xai");
    let (s, _, _) = disabled
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"关闭的类型"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}
