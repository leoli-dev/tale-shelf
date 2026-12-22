use super::tts::*;
use super::*;
#[allow(clippy::too_many_arguments)]
async fn wire(
    f: &Fixture,
    wires: &mut Vec<Value>,
    c: &str,
    t: &str,
    method: &str,
    path: &str,
    contract: &str,
    etag: Option<&str>,
    body: Value,
) -> Value {
    let (s, b, _) = f.call(method, path, c, t, etag, body.clone()).await;
    wires.push(json!({"path":contract,"method":method.to_lowercase(),"status":s.as_u16(),"request":body,"response":b}));
    assert!(s.is_success(), "{method} {path}: {s} {b}");
    b
}
#[tokio::test]
async fn export_contract_fixtures_tts() {
    let f = fixture_with_http(true, "127.0.0.1").await;
    let (c, t) = admin(&f).await;
    let mut wires = Vec::new();
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        "/admin/tts/kinds",
        "/admin/tts/kinds",
        None,
        Value::Null,
    )
    .await;
    let (base, _, server) = super::factory::mock("contract-synthetic-secret".into()).await;
    let source = wire(
        &f,
        &mut wires,
        &c,
        &t,
        "POST",
        "/admin/tts/providers",
        "/admin/tts/providers",
        None,
        json!({
            "kind":"factory", "label":"Speech Factory", "base_url":base,
            "secret":"contract-synthetic-secret"
        }),
    )
    .await;
    server.abort();
    assert_eq!(source["health_status"], "ok");
    let models = wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        &format!(
            "/admin/tts/providers/{}/models",
            source["id"].as_str().unwrap()
        ),
        "/admin/tts/providers/{id}/models",
        None,
        Value::Null,
    )
    .await;
    let key = models["items"][0]["id"].as_str().unwrap();
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "PATCH",
        &format!("/admin/tts/models/{key}"),
        "/admin/tts/models/{id}",
        None,
        json!({
            "clone_enabled":true, "default_options":{"speed":0.85,"max_failed_char_percent":1.25}
        }),
    )
    .await;
    let p = wire(
        &f,
        &mut wires,
        &c,
        &t,
        "POST",
        "/admin/tts/providers",
        "/admin/tts/providers",
        None,
        json!({"kind":"fake","label":"合成来源","secret":"contract-synthetic-secret"}),
    )
    .await;
    let id = p["id"].as_str().unwrap();
    let path = format!("/admin/tts/providers/{id}");
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        "/admin/tts/providers",
        "/admin/tts/providers",
        None,
        Value::Null,
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        &path,
        "/admin/tts/providers/{id}",
        None,
        Value::Null,
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "PATCH",
        &path,
        "/admin/tts/providers/{id}",
        Some("\"1\""),
        json!({"label":"更新来源","secret":null}),
    )
    .await;
    for suffix in ["test", "refresh"] {
        wire(
            &f,
            &mut wires,
            &c,
            &t,
            "POST",
            &format!("{path}/{suffix}"),
            &format!("/admin/tts/providers/{{id}}/{suffix}"),
            None,
            Value::Null,
        )
        .await;
    }
    let models = wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        &format!("{path}/models"),
        "/admin/tts/providers/{id}/models",
        None,
        Value::Null,
    )
    .await;
    let mid = models["items"][0]["id"].as_str().unwrap();
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "PATCH",
        &format!("/admin/tts/models/{mid}"),
        "/admin/tts/models/{id}",
        None,
        json!({"clone_enabled":true,"enabled":true,"default_options":{},"default_voice_key":"fake-low"}),
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        "/tts/clone-models",
        "/tts/clone-models",
        None,
        Value::Null,
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        "/tts/presets",
        "/tts/presets",
        None,
        Value::Null,
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        &format!("/admin/tts/models/{mid}/voices"),
        "/admin/tts/models/{id}/voices",
        None,
        Value::Null,
    )
    .await;
    let v = wire(
        &f,
        &mut wires,
        &c,
        &t,
        "POST",
        &format!("{path}/voices"),
        "/admin/tts/providers/{id}/voices",
        None,
        json!({"voice_key":"manual","display_name":"手动声音"}),
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "GET",
        &format!("{path}/voices"),
        "/admin/tts/providers/{id}/voices",
        None,
        Value::Null,
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "PATCH",
        &format!("{path}/voices/{}", v["id"].as_str().unwrap()),
        "/admin/tts/providers/{id}/voices/{voice_id}",
        Some("\"2\""),
        json!({"language_override":"unknown","gender_override":"female"}),
    )
    .await;
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "DELETE",
        &format!("/admin/tts/voices/{}", v["id"].as_str().unwrap()),
        "/admin/tts/voices/{id}",
        None,
        Value::Null,
    )
    .await;
    let mut worker = crate::tts::worker::Worker::new(f.pool.clone(), f.files.clone());
    worker.fake_enabled = true;
    while let Some(id) = worker.claim().await.unwrap() {
        worker.execute(&id).await.unwrap();
    }
    wire(
        &f,
        &mut wires,
        &c,
        &t,
        "DELETE",
        &path,
        "/admin/tts/providers/{id}",
        Some("\"3\""),
        Value::Null,
    )
    .await;
    // Export an actual field-error response while retaining a valid request shape.
    let input = json!({"default_options":{"speed":1.03}});
    // The provider above was deleted; create a separate synthetic model for the 422 wire.
    let (_, p, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"字段错误合成来源"}),
        )
        .await;
    let (_, m, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{}/models", p["id"].as_str().unwrap()),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    let (s, b, _) = f
        .call(
            "PATCH",
            &format!(
                "/admin/tts/models/{}",
                m["items"][0]["id"].as_str().unwrap()
            ),
            &c,
            &t,
            None,
            input.clone(),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"]["field_errors"][0]["key"], "speed");
    wires.push(json!({"path":"/admin/tts/models/{id}","method":"patch","status":422,"request":input,"response":b}));
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        std::fs::write(
            std::path::Path::new(&path).with_file_name("tts-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
