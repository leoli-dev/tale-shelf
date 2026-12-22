use super::*;
use serde_json::json;
#[test]
fn option_schema_validate() {
    let speed = adapters::fake::catalog().models.remove(0).option_schema;
    for value in [0.5, 0.55, 1.25, 2.0] {
        assert!(schema::validate(&speed, &json!({"speed":value})).is_ok());
    }
    assert!(schema::validate(&speed, &json!({"speed":1.03})).is_err());
    let schema:schema::OptionSchema=serde_json::from_value(json!({"fields":[
 {"key":"speed","label":"语速","type":"number","min":0.5,"max":2,"default":1},
 {"key":"pitch","label":"音调","type":"integer","min":-12,"max":12,"default":0},
 {"key":"emotion","label":"情绪","type":"enum","choices":[{"value":"","label":"自动"},{"value":"calm","label":"平静"}],"default":""},
 {"key":"normalize","label":"读法","type":"boolean","default":false},
 {"key":"instructions","label":"说明","type":"string","max_length":2,"default":""}]})).unwrap();
    let defaults = schema::validate(&schema, &json!({})).unwrap();
    assert_eq!(defaults.len(), 5);
    assert!(schema::validate(
        &schema,
        &json!({"speed":0.5,"pitch":12,"emotion":"calm","normalize":true,"instructions":"中文"})
    )
    .is_ok());
    for bad in [
        json!([]),
        json!({"unknown":1}),
        json!({"speed":0.49}),
        json!({"speed":2.01}),
        json!({"speed":"1"}),
        json!({"pitch":0.5}),
        json!({"pitch":13}),
        json!({"emotion":"bad"}),
        json!({"normalize":1}),
        json!({"instructions":"中文长"}),
        json!({"instructions":null}),
    ] {
        assert!(schema::validate(&schema, &bad).is_err(), "{bad}");
    }
}
#[test]
fn base_url_rules() {
    assert_eq!(
        registry::base_url(
            ProviderKind::Minimax,
            false,
            "https://example.invalid/api///",
            ""
        )
        .unwrap(),
        "https://example.invalid/api"
    );
    for url in [
        "http://example.invalid",
        "https://u:p@example.invalid",
        "file:///tmp/f",
        "https://example.invalid?token=foo",
        "https://example.invalid/#fragment",
        "invalid",
    ] {
        assert!(
            registry::base_url(ProviderKind::Minimax, false, url, "").is_err(),
            "{url}"
        );
    }
    assert!(registry::base_url(
        ProviderKind::Minimax,
        false,
        "http://mock-tts/v1/",
        " mock-tts, other "
    )
    .is_ok());
    assert!(registry::base_url(
        ProviderKind::Minimax,
        false,
        "http://mock-tts.evil/",
        "mock-tts"
    )
    .is_err());
    assert!(registry::base_url(ProviderKind::VoiceStudio, true, "http://mock-tts", "").is_ok());
    assert_eq!(
        registry::base_url(ProviderKind::Fake, true, "ignored", "").unwrap(),
        "internal:"
    );
}

#[tokio::test]
async fn provider_client_does_not_redirect_and_identifies_itself() {
    use axum::{
        http::{HeaderMap, StatusCode},
        routing::get,
        Router,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route(
            "/",
            get(|h: HeaderMap| async move {
                assert_eq!(
                    h["user-agent"],
                    concat!("TaleShelf/", env!("CARGO_PKG_VERSION"))
                );
                (StatusCode::FOUND, [("location", "/must-not-follow")])
            }),
        )
        .route(
            "/must-not-follow",
            get(|| async {
                panic!("redirect followed");
                #[allow(unreachable_code)]
                StatusCode::INTERNAL_SERVER_ERROR
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let response = registry::http_client(10)
        .unwrap()
        .get(format!("http://{address}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::FOUND);
    server.abort();
    assert!(registry::adapter_with_enabled(ProviderKind::VoiceStudio, true).is_some());
    assert!(registry::adapter_with_enabled(ProviderKind::Xai, false).is_some());
    assert!(registry::adapter_with_enabled(ProviderKind::Minimax, false).is_some());
    assert!(registry::adapter_with_enabled(ProviderKind::Fake, false).is_none());
    assert!(registry::adapter_with_enabled(ProviderKind::Fake, true).is_some());
}
