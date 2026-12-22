use super::*;
#[test]
fn profile_voice_metadata_preserves_sources_and_only_fills_missing() {
    let rows=voices(&json!({"voices":[{"type":"profile","voice_id":"English_CalmWoman","name":"Calm Woman","language":"es","gender":"source-gender"},{"type":"profile","voice_id":"Korean_AirheadedGirl","name":"Airheaded Girl"}]})).unwrap_or_else(|_| panic!("synthetic voice metadata"));
    assert_eq!(rows[1].language.as_deref(), Some("es"));
    assert_eq!(rows[1].gender.as_deref(), Some("source-gender"));
    assert_eq!(rows[2].language.as_deref(), Some("ko"));
    assert_eq!(rows[2].gender.as_deref(), Some("female"));
}
use axum::{
    body::Body,
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use sha2::Digest as _;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};
type Observation = (String, HeaderMap, Value);
type Replies = Arc<(
    mpsc::UnboundedSender<Observation>,
    Mutex<Vec<(u16, String, Vec<u8>)>>,
)>;
struct Fixture {
    settings: Value,
    url: Url,
    secret: Zeroizing<String>,
    client: reqwest::Client,
    rx: mpsc::UnboundedReceiver<Observation>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    fn ctx(&self) -> ProviderCtx<'_> {
        ProviderCtx {
            base_url: &self.url,
            secret: Some(&self.secret),
            settings: &self.settings,
            http: &self.client,
        }
    }
}
async fn handler(
    State(s): State<Replies>,
    OriginalUri(uri): OriginalUri,
    h: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let _ =
        s.0.send((uri.to_string(), h, body.map(|v| v.0).unwrap_or(Value::Null)));
    let mut replies = s.1.lock().await;
    let (status, content, bytes) = if replies.len() > 1 {
        replies.remove(0)
    } else {
        replies[0].clone()
    };
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", content), ("retry-after", "7".into())],
        Body::from(bytes),
    )
        .into_response()
}
fn reply(status: u16, value: Value) -> (u16, &'static str, Vec<u8>) {
    (
        status,
        "application/json",
        serde_json::to_vec(&value).unwrap(),
    )
}
async fn fixture(replies: Vec<(u16, &str, Vec<u8>)>) -> Fixture {
    let (tx, rx) = mpsc::unbounded_channel();
    let state: Replies = Arc::new((
        tx,
        Mutex::new(
            replies
                .into_iter()
                .map(|(s, c, b)| (s, c.into(), b))
                .collect(),
        ),
    ));
    let app = Router::new().fallback(handler).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Fixture {
        settings: json!({}),
        url,
        secret: Zeroizing::new("synthetic-secret".into()),
        client: registry::http_client(2).unwrap(),
        rx,
        task,
    }
}
async fn synth(f: &Fixture, o: Value) -> Result<SynthOutput, AdapterError> {
    VoiceStudioAdapter
        .synthesize(
            &f.ctx(),
            SynthRequest {
                model_key: "omnivoice",
                voice_key: "default",
                text: "合成测试。",
                options: o.as_object().unwrap(),
            },
        )
        .await
}
fn tag(e: &AdapterError) -> &str {
    match e {
        AdapterError::Auth(_) => "auth",
        AdapterError::InvalidRequest(_) => "invalid",
        AdapterError::RateLimited { .. } => "rate",
        AdapterError::Unavailable(_) => "unavailable",
        AdapterError::Offline(_) => "offline",
        AdapterError::Timeout(_) => "timeout",
        AdapterError::BadResponse(_) => "bad",
        AdapterError::VoiceNotFound { .. } => "voice_not_found",
        AdapterError::QwenBudget => "qwen_budget",
    }
}
#[test]
fn voicestudio_models_filter_aliases() {
    let mut rows: Vec<Value> = [
        "omnivoice",
        "voxcpm2",
        "cosyvoice",
        "indextts2",
        "qwen3-tts",
        "omnivoice-subprocess",
        "moss-tts-nano",
        "kittentts",
        "mlx-audio",
        "future-engine",
    ]
    .into_iter()
    .map(|id| json!({"id":id,"voicestudio":{"kind":"tts","alias_for_active_engine":false}}))
    .collect();
    rows.extend([
        json!({"id":"tts-1","voicestudio":{"kind":"tts","alias_for_active_engine":false}}),
        json!({"id":"tts-1-hd","voicestudio":{"kind":"tts","alias_for_active_engine":true}}),
        json!({"id":"transcriber","voicestudio":{"kind":"stt","alias_for_active_engine":false}}),
        json!({"id":"ambiguous","voicestudio":{"kind":"tts"}}),
    ]);
    let m = models(&json!({"data":rows})).unwrap_or_else(|_| panic!());
    assert_eq!(m.len(), 10);
    assert_eq!(m[0].model_key, "omnivoice");
    assert_eq!(m[3].display_name, "IndexTTS");
    assert_eq!(m[9].display_name, "future-engine");
    assert_eq!(m[0].capabilities.max_input_chars, 4000);
    assert!(matches!(m[0].capabilities.timestamps, TimestampKind::None));
    for malformed in [
        json!({}),
        json!({"data":[{"voicestudio":{"kind":"tts","alias_for_active_engine":false}}]}),
        json!({"data":vec![json!({});10001]}),
    ] {
        assert!(models(&malformed).is_err());
    }
}
#[test]
fn voicestudio_voices_profiles_plus_default() {
    let v=voices(&json!({"voices":[{"voice_id":"alloy","type":"openai_alias"},{"voice_id":"demo0001","name":"合成档案","language":"zh","type":"profile"},{"voice_id":"demo0001","type":"profile"}]})).unwrap_or_else(|_|panic!());
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].voice_key, "default");
    assert!(matches!(v[0].kind, VoiceKind::Builtin));
    assert!(matches!(v[1].kind, VoiceKind::Profile));
    assert_eq!(v[1].language.as_deref(), Some("zh"));
    assert!(v.iter().all(|v| v.model_key.is_empty()));
    assert!(voices(&json!({"voices":[{"type":"profile"}]})).is_err());
}
#[tokio::test]
async fn voicestudio_request_shape_auth_header() {
    for mode in ["bearer", "pin"] {
        let mut f = fixture(vec![(200, "audio/mpeg", b"ID3synthetic".to_vec())]).await;
        let settings = json!({"auth_header":mode});
        {
            let mut ctx = f.ctx();
            ctx.settings = &settings;
            assert!(VoiceStudioAdapter
                .synthesize(
                    &ctx,
                    SynthRequest {
                        model_key: "omnivoice",
                        voice_key: "default",
                        text: "合成测试。",
                        options: &Map::new()
                    }
                )
                .await
                .is_ok());
        }
        let (path, h, v) = f.rx.recv().await.unwrap();
        assert_eq!(path, "/v1/audio/speech");
        assert_eq!(
            v,
            json!({"model":"omnivoice","input":"合成测试。","voice":"default","response_format":"mp3","speed":1.0,"language":"zh"})
        );
        if mode == "bearer" {
            assert_eq!(h["authorization"], "Bearer synthetic-secret");
            assert!(!h.contains_key("x-omnivoice-pin"));
        } else {
            assert_eq!(h["x-omnivoice-pin"], "synthetic-secret");
            assert!(!h.contains_key("authorization"));
        }
        {
            let mut ctx = f.ctx();
            ctx.settings = &settings;
            assert!(VoiceStudioAdapter.health(&ctx).await.is_ok());
        }
        let (path, h, _) = f.rx.recv().await.unwrap();
        assert_eq!(path, "/v1/models");
        assert_eq!(h.contains_key("x-omnivoice-pin"), mode == "pin");
        assert!(synth(&f, json!({"language":"ja","speed":1.25}))
            .await
            .is_ok());
        assert_eq!(f.rx.recv().await.unwrap().2["language"], "ja");
        for o in [
            json!({"speed":0.4}),
            json!({"speed":2.1}),
            json!({"speed":1.01}),
            json!({"language":"auto"}),
            json!({"instructions":"字".repeat(501)}),
            json!({"language":null}),
            json!({"unknown":true}),
        ] {
            assert!(matches!(
                synth(&f, o).await,
                Err(AdapterError::InvalidRequest(_))
            ));
        }
        for text in [String::new(), "字".repeat(4001)] {
            assert!(matches!(
                VoiceStudioAdapter
                    .synthesize(
                        &f.ctx(),
                        SynthRequest {
                            model_key: "omnivoice",
                            voice_key: "default",
                            text: &text,
                            options: &Map::new()
                        }
                    )
                    .await,
                Err(AdapterError::InvalidRequest(_))
            ));
        }
    }
    assert!(VoiceStudioAdapter.validate_settings(&json!({})).is_ok());
    assert!(VoiceStudioAdapter
        .validate_settings(&json!({"auth_header":"basic"}))
        .is_err());
}
#[tokio::test]
async fn voicestudio_error_shapes() {
    for key in ["error", "detail"] {
        let f=fixture(vec![reply(403,json!({key:{"code":"model_licence_required","message":"synthetic-secret private body"}}))]).await;
        let e = synth(&f, json!({})).await.err().unwrap();
        assert!(matches!(e, AdapterError::InvalidRequest(_)));
        assert_eq!(e.safe_message(), LICENCE_MESSAGE);
        assert_eq!(e.health_status(), "error");
        for code in ["model_not_found", "model_not_available"] {
            let f = fixture(vec![reply(
                400,
                json!({key:{"code":code,"message":"synthetic-secret private body"}}),
            )])
            .await;
            // every 400 is a permanent input failure and the engine's
            // message is surfaced (credential stripped), never auto-retried.
            let e = synth(&f, json!({})).await.err().unwrap();
            assert!(matches!(e, AdapterError::InvalidRequest(_)));
            assert_eq!(e.safe_message(), "*** private body");
        }
    }
    for body in [
        json!({"detail":"synthetic-secret"}),
        json!({"error":{"code":"other","message":"private"}}),
    ] {
        let f = fixture(vec![reply(403, body)]).await;
        assert!(matches!(
            synth(&f, json!({})).await,
            Err(AdapterError::Auth(_))
        ));
    }
}
// Legacy required name: §6 supersedes the old two-step scheme. No /health call.
#[tokio::test]
async fn voicestudio_health_two_step() {
    let mut f = fixture(vec![reply(200, json!({"data":[]}))]).await;
    assert!(VoiceStudioAdapter.health(&f.ctx()).await.is_ok());
    let (path, h, _) = f.rx.recv().await.unwrap();
    assert_eq!(path, "/v1/models");
    assert_eq!(h["authorization"], "Bearer synthetic-secret");
    assert!(f.rx.try_recv().is_err());
    for status in [401, 403] {
        let f = fixture(vec![reply(
            status,
            json!({"detail":{"code":"model_licence_required"}}),
        )])
        .await;
        let e = VoiceStudioAdapter.health(&f.ctx()).await.err().unwrap();
        assert_eq!(tag(&e), "auth");
        assert_eq!(e.health_status(), "auth_failed");
    }
    f.task.abort();
    tokio::task::yield_now().await;
    assert!(matches!(
        VoiceStudioAdapter.health(&f.ctx()).await,
        Err(AdapterError::Offline(_))
    ));
    stall(&mut f).await;
    assert!(matches!(
        VoiceStudioAdapter.health(&f.ctx()).await,
        Err(AdapterError::Offline(_))
    ));
}
async fn stall(f: &mut Fixture) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    f.url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    f.client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(25))
        .no_proxy()
        .build()
        .unwrap();
    f.task = tokio::spawn(async move {
        let (_s, _) = listener.accept().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    });
}
// PC input or prepaid-balance failures arrive as indistinguishable 400s. All of
// them are permanent (InvalidRequest, which the worker fails without retry);
// the sanitized engine message is the only operator-visible detail.
#[tokio::test]
async fn voicestudio_400_message_precedence_fallback_and_sanitizing() {
    // `error.message` wins over any `detail` form.
    let mut f = fixture(vec![reply(
        400,
        json!({"error":{"code":null,"type":"invalid_request_error","message":"余额不足，请充值","detail":{"message":"detail must lose"}}}),
    )])
    .await;
    let e = synth(&f, json!({})).await.err().unwrap();
    assert!(matches!(e, AdapterError::InvalidRequest(_)));
    assert_eq!(e.safe_message(), "余额不足，请充值");
    let echo = fixture(vec![reply(400, json!({"detail":"echo private-style"}))]).await;
    assert_eq!(
        VoiceStudioAdapter
            .synthesize(
                &echo.ctx(),
                SynthRequest {
                    model_key: "cosyvoice",
                    voice_key: "default",
                    text: "test",
                    options: json!({"instructions":"private-style"}).as_object().unwrap()
                }
            )
            .await
            .err()
            .unwrap()
            .safe_message(),
        "来源不接受这些参数"
    );
    // Exactly one request goes out: a 400 is a permanent failure, never
    // retried by the adapter.
    let (_, _, _) = f.rx.recv().await.unwrap();
    assert!(f.rx.try_recv().is_err(), "a 400 must not be retried");
    // `detail.message` is the second fallback.
    let f = fixture(vec![reply(
        400,
        json!({"detail":{"message":"detail 层消息"}}),
    )])
    .await;
    assert_eq!(
        synth(&f, json!({})).await.err().unwrap().safe_message(),
        "detail 层消息"
    );
    // A plain string `detail` also surfaces.
    let f = fixture(vec![reply(400, json!({"detail":"plain detail"}))]).await;
    assert_eq!(
        synth(&f, json!({})).await.err().unwrap().safe_message(),
        "plain detail"
    );
    // No message anywhere keeps the generic text.
    let f = fixture(vec![reply(400, json!({"error":{"code":null,"type":"x"}}))]).await;
    assert_eq!(
        synth(&f, json!({})).await.err().unwrap().safe_message(),
        "来源不接受这些参数"
    );
    // The configured credential never crosses, control characters are dropped
    // and the length stays capped at 300 characters.
    let f = fixture(vec![reply(
        400,
        json!({"error":{"message":format!("key=synthetic-secret\u{7}{}", "长".repeat(400))}}),
    )])
    .await;
    let e = synth(&f, json!({})).await.err().unwrap();
    let msg = e.safe_message();
    assert!(!msg.contains("synthetic-secret"));
    assert!(msg.contains("key=***"));
    assert!(!msg.contains('\u{7}'));
    assert!(msg.chars().count() <= 300);
    // Sanitizing happens before truncation: a credential straddling the
    // 300-character boundary is still removed whole, never half-leaked.
    let f = fixture(vec![reply(
        400,
        json!({"error":{"message":format!("{}synthetic-secretTAIL{}", "a".repeat(292), "TAIL".repeat(5))}}),
    )])
    .await;
    let msg = synth(&f, json!({})).await.err().unwrap().safe_message();
    assert_eq!(msg.chars().count(), 300);
    assert!(msg.contains("***"));
    assert!(!msg.contains("synthetic"), "no secret fragment may survive");
    assert!(!msg.contains("secret"));
    // Unknown credential shapes are masked too, not just the configured key.
    let f = fixture(vec![reply(
        400,
        json!({"error":{"message":"upstream sent Authorization: Bearer test111111117 and password=test22222222"}}),
    )])
    .await;
    assert_eq!(
        synth(&f, json!({})).await.err().unwrap().safe_message(),
        "upstream sent Authorization: Bearer *** and password=***"
    );
}
#[test]
fn credential_shapes_are_masked_but_prose_is_not() {
    // Configured-secret stripping happens earlier in `sanitize_message`;
    // this covers the conservative credential-shape masking alone.
    let cases = [
        (
            "Authorization: Bearer test111111117 rejected",
            "Authorization: Bearer *** rejected",
        ),
        (
            "lowercase bearer Test33333333 denied",
            "lowercase bearer *** denied",
        ),
        ("key sk-TeSt444444444444 invalid", "key *** invalid"),
        ("password=test22222222 rejected", "password=*** rejected"),
        ("token =  test11111111 invalid", "token =  *** invalid"),
        ("api_key=test00000000 rejected", "api_key=*** rejected"),
        (
            "access_token = test11111111 denied",
            "access_token = *** denied",
        ),
        (
            "body {\"api_key\":\"test000000005\"} rejected",
            "body {\"api_key\":\"***\"} rejected",
        ),
        (
            "{\"access_token\": \"Test33333333\"} denied",
            "{\"access_token\": \"***\"} denied",
        ),
        // prefixed identifier assignments (`[A-Za-z0-9_]*api_key`
        // and `*access_token`), with `=` or `:` as the separator.
        (
            "my_api_key=test00000000 rejected",
            "my_api_key=*** rejected",
        ),
        (
            "your_access_token = test11111111 denied",
            "your_access_token = *** denied",
        ),
        (
            "my_api_key: test00000000 rejected",
            "my_api_key: *** rejected",
        ),
        // whitespace between the quoted key and the ':' separator.
        (
            "body {\"api_key\" : \"test000000005\"} rejected",
            "body {\"api_key\" : \"***\"} rejected",
        ),
        (
            "{\"access_token\" : \"Test33333333\"} denied",
            "{\"access_token\" : \"***\"} denied",
        ),
        // the `sk-` prefix is case-insensitive; the word-boundary
        // anchoring is unchanged.
        ("key SK-TeSt444444444444 invalid", "key *** invalid"),
        ("key Sk-TeSt444444444444 invalid", "key *** invalid"),
    ];
    for (input, expected) in cases {
        assert_eq!(mask_credential_shapes(input), expected, "{input}");
    }
    // Ordinary prose stays untouched, including near-miss keywords and
    // `sk-` appearing inside words (the prefix is word-boundary anchored).
    for prose in [
        "the bearer of good news arrived",
        "monkey=fun and donkey=also are fine",
        "keyboard layout matters; skater did well",
        "task-oriented results and disk-usage grew",
        // a bare `my_api_key` mention with no assignment, a quoted
        // key followed by prose instead of a long value, and uppercase
        // near-miss words.
        "set my_api_key in the config file",
        "the your_access_token page explains rotation",
        "\"api_key\" : prose is not a credential",
        "SK I slope, Skating rink and disk-usage grew",
        "语言不受支持，请更换引擎",
    ] {
        assert_eq!(mask_credential_shapes(prose), prose, "{prose}");
    }
}
#[test]
fn control_characters_cannot_split_a_credential_past_masking() {
    // Control characters are removed before the credential replacement, so a
    // secret split by control characters is still stripped whole.
    let msg = sanitize_message(
        Some("synthetic-secret"),
        "leaked synthetic-se\u{0007}cret and\u{0000}done",
    );
    assert_eq!(msg, "leaked *** anddone");
    assert!(!msg.contains("synthetic"));
}
#[tokio::test]
async fn voicestudio_generation_options_exclude_yue_but_reference_voice_keeps_it() {
    let schema = options("omnivoice");
    let language = schema
        .fields
        .iter()
        .find(|f| f.key == "language")
        .unwrap_or_else(|| panic!("language field"));
    assert!(!language.choices.iter().any(|c| c.value == "yue"));
    let mut f = fixture(vec![(200, "audio/mpeg", b"ID3synthetic".to_vec())]).await;
    let e = synth(&f, json!({"language":"yue"})).await.err().unwrap();
    assert!(matches!(e, AdapterError::InvalidRequest(_)));
    assert!(
        f.rx.try_recv().is_err(),
        "yue is rejected locally: no wire request goes out"
    );
    // `yue` remains a reference-voice language and travels on the upload wire
    // as-is; it is never silently remapped to `zh`.
    let mut f = profile_fixture().await;
    let audio = b"RIFFsynthetic-wav-bytes".to_vec();
    let hash = hash_of("vs-yue-reference");
    let payload = ReferenceVoicePayload {
        audio: &audio,
        language: "yue",
        transcript: "參考文本",
        duration_ms: 6_400,
        content_hash: &hash,
    };
    VoiceStudioAdapter
        .ensure_reference_voice(&f.ctx(), &payload)
        .await
        .unwrap_or_else(|_| panic!("profile registration"));
    let (_, _, observed) = f.rx.recv().await.unwrap();
    assert_eq!(observed["language"], "yue");
    assert_ne!(observed["language"], "zh");
}
#[tokio::test]
async fn voicestudio_error_mapping() {
    for (status, expected) in [
        (400, "invalid"),
        (401, "auth"),
        (403, "auth"),
        (409, "invalid"),
        (429, "rate"),
        (500, "unavailable"),
        (503, "unavailable"),
        (502, "unavailable"),
        (302, "bad"),
    ] {
        let f = fixture(vec![reply(
            status,
            json!({"error":{"message":"synthetic-secret"}}),
        )])
        .await;
        let e = synth(&f, json!({})).await.err().unwrap();
        assert_eq!(tag(&e), expected);
        assert!(!e.safe_message().contains("synthetic-secret"));
        if let AdapterError::RateLimited { retry_after_s, .. } = e {
            assert_eq!(retry_after_s, Some(7));
        }
    }
    for (content, body) in [
        ("audio/mpeg", vec![]),
        ("audio/mpeg", b"{}".to_vec()),
        ("application/json", b"ID3".to_vec()),
    ] {
        let f = fixture(vec![(200, content, body)]).await;
        assert!(matches!(
            synth(&f, json!({})).await,
            Err(AdapterError::BadResponse(_))
        ));
    }
    let mut f = fixture(vec![(200, "audio/mpeg", b"ID3".to_vec())]).await;
    f.task.abort();
    tokio::task::yield_now().await;
    assert!(matches!(
        synth(&f, json!({})).await,
        Err(AdapterError::Offline(_))
    ));
    stall(&mut f).await;
    assert!(matches!(
        synth(&f, json!({})).await,
        Err(AdapterError::Timeout(_))
    ));
}
#[test]
fn voicestudio_http_allowed() {
    assert!(registry::base_url(
        ProviderKind::VoiceStudio,
        INFO.allow_http,
        "http://mock-tts:3901",
        ""
    )
    .is_ok());
    for url in [
        "http://key@mock-tts:3901",
        "http://mock-tts:3901?key=private",
        "http://mock-tts:3901#fragment",
        "file:///tmp/a",
    ] {
        assert!(registry::base_url(ProviderKind::VoiceStudio, INFO.allow_http, url, "").is_err());
    }
    assert_eq!(
        (
            INFO.default_max_concurrency,
            INFO.default_chunk_chars,
            INFO.max_chunk_chars,
            INFO.default_timeout_s
        ),
        (1, 240, 4000, 900)
    );
}

// ---- lazy reference-voice cloning ----

fn hash_of(seed: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(seed.as_bytes()))
}
struct ProfileFixture {
    settings: Value,
    url: Url,
    secret: Zeroizing<String>,
    client: reqwest::Client,
    rx: mpsc::UnboundedReceiver<(String, HeaderMap, Value)>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for ProfileFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl ProfileFixture {
    fn ctx(&self) -> ProviderCtx<'_> {
        ProviderCtx {
            base_url: &self.url,
            secret: Some(&self.secret),
            settings: &self.settings,
            http: &self.client,
        }
    }
}
#[derive(Clone)]
enum ProfileReply {
    /// 验证 VoiceStudio 只接受 `ref_audio` 和 `ref_text`。
    /// 旧字段 `file` 和 `reference_text` 应返回 422。成功时返回完整声音配置，
    /// 远端标识位于顶层 `id`。
    Contract,
    /// 为所有请求返回固定的状态码和响应体，用于验证 `voice_id` 兼容回退和错误映射。
    Fixed(u16, Value),
}
type ProfileServer = Arc<(
    mpsc::UnboundedSender<(String, HeaderMap, Value)>,
    ProfileReply,
)>;
async fn profile_fixture() -> ProfileFixture {
    profile_fixture_with(ProfileReply::Contract).await
}
async fn profile_fixture_with(reply: ProfileReply) -> ProfileFixture {
    let (tx, rx) = mpsc::unbounded_channel();
    let state: ProfileServer = Arc::new((tx, reply));
    let app = Router::new()
        .route(
        "/profiles",
        post(|State(s): State<ProfileServer>, h: HeaderMap, mut mp: axum::extract::multipart::Multipart| async move {
            let mut name = String::new();
            let mut language = String::new();
            let mut ref_text = String::new();
            let mut ref_text_present = false;
            let mut legacy_field = false;
            let mut file_name = String::new();
            let mut audio = Vec::new();
            let mut audio_sha = String::new();
            let mut magic = String::new();
            while let Some(mut field) = mp.next_field().await.unwrap() {
                match field.name() {
                    Some("name") => name = field.text().await.unwrap(),
                    Some("language") => language = field.text().await.unwrap(),
                    Some("ref_text") => {
                        ref_text_present = true;
                        ref_text = field.text().await.unwrap()
                    }
                    Some("ref_audio") => {
                        file_name = field.file_name().unwrap_or("").to_owned();
                        while let Some(chunk) = field.chunk().await.unwrap() {
                            audio.extend_from_slice(&chunk);
                        }
                        audio_sha = format!("{:x}", sha2::Sha256::digest(&audio));
                        magic = audio
                            .iter()
                            .take(4)
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>();
                    }
                    // Legacy contract, rejected like the real
                    // PC host and the mock-tts target.
                    Some("file") | Some("reference_text") => legacy_field = true,
                    _ => {}
                }
            }
            let _ = s.0.send((
                "/profiles".into(),
                h,
                json!({"name":name,"language":language,"ref_text":ref_text,"ref_text_present":ref_text_present,"legacy_field":legacy_field,"file_name":file_name,"audio_sha":audio_sha,"magic":magic,"byte_len":audio.len()}),
            ));
            match &s.1 {
                ProfileReply::Contract if legacy_field => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({"detail":{"code":"contract","message":"synthetic error"}})),
                )
                    .into_response(),
                ProfileReply::Contract => (
                    StatusCode::OK,
                    Json(json!({"id":"synthetic-vs-profile-9","name":name,"language":language,"ref_text":ref_text})),
                )
                    .into_response(),
                ProfileReply::Fixed(status, body) => (
                    StatusCode::from_u16(*status).unwrap(),
                    Json(body.clone()),
                )
                    .into_response(),
            }
        }),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    ProfileFixture {
        settings: json!({}),
        url,
        secret: Zeroizing::new("synthetic-secret".into()),
        client: registry::http_client(10).unwrap(),
        rx,
        task,
    }
}
fn reference_payload<'a>(audio: &'a [u8], hash: &'a str) -> ReferenceVoicePayload<'a> {
    ReferenceVoicePayload {
        audio,
        language: "zh",
        transcript: "参考文本",
        duration_ms: 6_400,
        content_hash: hash,
    }
}
#[test]
fn clone_profile_names_are_deterministic_and_prefix_bound() {
    let hash = hash_of("synthetic-seed");
    let name = clone_profile_name(&hash);
    assert_eq!(name, format!("ts_ref_{}", &hash[..16]));
    assert_eq!(name, clone_profile_name(&hash));
    assert_ne!(name, clone_profile_name(&hash_of("other")));
    assert!(is_clone_profile(None, &name));
    assert!(is_clone_profile(
        Some("ts_ref_abcdef0123456789"),
        "profile-77"
    ));
    assert!(!is_clone_profile(Some("合成档案"), "demo0001"));
}
#[test]
fn voices_catalog_drops_ts_ref_profiles_by_id_or_name() {
    let rows = voices(&json!({"voices":[
        {"voice_id":"demo0001","name":"合成档案","type":"profile","language":"zh"},
        {"voice_id":"ts_ref_0123456789abcdef","name":"随便的名字","type":"profile"},
        {"voice_id":"profile-77","name":"ts_ref_fedcba9876543210","type":"profile"},
        {"voice_id":"alloy","type":"openai_alias"}]}))
    .unwrap_or_else(|_| panic!("voices"));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].voice_key, "default");
    assert_eq!(rows[1].voice_key, "demo0001");
}
#[tokio::test]
async fn voicestudio_ensure_reference_uploads_profile_with_bearer_and_pin() {
    for mode in ["bearer", "pin"] {
        let mut f = profile_fixture().await;
        f.settings = json!({"auth_header":mode});
        let audio = b"RIFFsynthetic-wav-bytes".to_vec();
        let hash = hash_of("synthetic-vs-binding");
        let binding = VoiceStudioAdapter
            .ensure_reference_voice(&f.ctx(), &reference_payload(&audio, &hash))
            .await
            .unwrap_or_else(|_| panic!("profile registration"));
        assert_eq!(binding.remote_voice_id, "synthetic-vs-profile-9");
        assert_eq!(binding.remote_file_id, None);
        let (path, h, observed) = f.rx.recv().await.unwrap();
        assert_eq!(path, "/profiles");
        if mode == "bearer" {
            assert_eq!(h["authorization"], "Bearer synthetic-secret");
            assert!(!h.contains_key("x-omnivoice-pin"));
        } else {
            assert_eq!(h["x-omnivoice-pin"], "synthetic-secret");
            assert!(!h.contains_key("authorization"));
        }
        assert_eq!(observed["name"], clone_profile_name(&hash));
        assert_eq!(observed["language"], "zh");
        assert_eq!(observed["ref_text"], "参考文本");
        assert_eq!(observed["ref_text_present"], true);
        assert_eq!(observed["legacy_field"], false);
        assert_eq!(observed["file_name"], "reference.wav");
        assert_eq!(
            observed["audio_sha"],
            format!("{:x}", sha2::Sha256::digest(&audio))
        );
        assert_eq!(observed["byte_len"], audio.len());
        assert_eq!(observed["magic"], "52494646");
        assert!(
            f.rx.try_recv().is_err(),
            "exactly one upload per registration"
        );
    }
}
#[tokio::test]
async fn voicestudio_ensure_reference_rejects_bad_payloads() {
    let mut f = profile_fixture().await;
    let audio = b"RIFF".to_vec();
    let hash = hash_of("synthetic-vs-reject");
    for bad in [vec![], vec![0u8; 33 * 1024 * 1024]] {
        assert!(matches!(
            VoiceStudioAdapter
                .ensure_reference_voice(&f.ctx(), &reference_payload(&bad, &hash))
                .await,
            Err(AdapterError::InvalidRequest(_))
        ));
    }
    for bad_hash in ["short".to_owned(), format!("{hash}0")] {
        assert!(matches!(
            VoiceStudioAdapter
                .ensure_reference_voice(&f.ctx(), &reference_payload(&audio, &bad_hash))
                .await,
            Err(AdapterError::InvalidRequest(_))
        ));
    }
    assert!(f.rx.try_recv().is_err());
}
#[tokio::test]
async fn voicestudio_ensure_reference_prefers_top_level_id_over_legacy_voice_id() {
    // The VoiceStudio contract answers with the full profile object;
    // the top-level `id` wins even when a legacy `voice_id` rides along.
    let f = profile_fixture_with(ProfileReply::Fixed(
        200,
        json!({"id":"primary-profile-id","voice_id":"secondary-voice-id","engines":["qwen3-tts"],"name":"ts_ref_x","language":"zh","ref_text":""}),
    ))
    .await;
    let audio = b"RIFFsynthetic-wav-bytes".to_vec();
    let binding = VoiceStudioAdapter
        .ensure_reference_voice(
            &f.ctx(),
            &reference_payload(&audio, &hash_of("vs-id-priority")),
        )
        .await
        .unwrap_or_else(|_| panic!("profile registration"));
    assert_eq!(binding.remote_voice_id, "primary-profile-id");
    assert_eq!(binding.engines, Some(vec!["qwen3-tts".into()]));
}
#[tokio::test]
async fn voicestudio_ensure_reference_falls_back_to_legacy_voice_id() {
    // Older mocks/engines answered `voice_id` only; keep that compatibility.
    let mut f = profile_fixture_with(ProfileReply::Fixed(
        200,
        json!({"voice_id":"legacy-vs-profile-3"}),
    ))
    .await;
    let audio = b"RIFFsynthetic-wav-bytes".to_vec();
    let binding = VoiceStudioAdapter
        .ensure_reference_voice(
            &f.ctx(),
            &reference_payload(&audio, &hash_of("vs-id-fallback")),
        )
        .await
        .unwrap_or_else(|_| panic!("profile registration"));
    assert_eq!(binding.remote_voice_id, "legacy-vs-profile-3");
    let (_, _, observed) = f.rx.recv().await.unwrap();
    assert_eq!(observed["ref_text_present"], true);
}
#[tokio::test]
async fn voicestudio_ensure_reference_sends_empty_ref_text_when_transcript_missing() {
    // Qwen cloning needs a valid transcript, but the field is always sent:
    // an empty transcript leaves as an empty `ref_text`, never omitted.
    let mut f = profile_fixture().await;
    let audio = b"RIFFsynthetic-wav-bytes".to_vec();
    let hash = hash_of("vs-empty-ref-text");
    let payload = ReferenceVoicePayload {
        audio: &audio,
        language: "zh",
        transcript: "",
        duration_ms: 6_400,
        content_hash: &hash,
    };
    VoiceStudioAdapter
        .ensure_reference_voice(&f.ctx(), &payload)
        .await
        .unwrap_or_else(|_| panic!("profile registration"));
    let (_, _, observed) = f.rx.recv().await.unwrap();
    assert_eq!(observed["ref_text_present"], true);
    assert_eq!(observed["ref_text"], "");
}
#[tokio::test]
async fn voicestudio_ensure_reference_never_silently_succeeds_on_422() {
    // A contract mismatch (e.g. the remote still enforcing, or newly
    // enforcing, field names) must surface as an error, never a binding.
    let f = profile_fixture_with(ProfileReply::Fixed(
        422,
        json!({"detail":{"code":"contract","message":"synthetic error"}}),
    ))
    .await;
    let audio = b"RIFFsynthetic-wav-bytes".to_vec();
    let e = VoiceStudioAdapter
        .ensure_reference_voice(&f.ctx(), &reference_payload(&audio, &hash_of("vs-422")))
        .await
        .err()
        .unwrap_or_else(|| panic!("422 must not yield a binding"));
    assert_eq!(tag(&e), "invalid");
    assert!(!e.safe_message().contains("synthetic"));
}
#[tokio::test]
async fn voicestudio_profiles_route_rejects_legacy_field_names() {
    // The fixture mirrors the PC host and mock-tts: legacy `file` /
    // `reference_text` names answer 422 on the wire.
    let f = profile_fixture().await;
    let form = reqwest::multipart::Form::new()
        .text("name", clone_profile_name(&hash_of("vs-legacy-probe")))
        .text("language", "zh")
        .text("reference_text", "参考文本")
        .part(
            "file",
            reqwest::multipart::Part::bytes(b"RIFFsynthetic".to_vec())
                .file_name("reference.wav")
                .mime_str("audio/wav")
                .unwrap(),
        );
    let response = f
        .client
        .post(format!("{}/profiles", f.url.as_str().trim_end_matches('/')))
        .bearer_auth("synthetic-secret")
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 422);
}
#[tokio::test]
async fn voicestudio_speech_maps_missing_clone_profile_to_voice_not_found() {
    for status in [400, 404] {
        for key in ["error", "detail"] {
            let f = fixture(vec![reply(
                status,
                json!({key:{"code":"voice_not_found","message":"synthetic-secret private body"}}),
            )])
            .await;
            let e = synth(&f, json!({})).await.err().unwrap();
            assert_eq!(tag(&e), "voice_not_found", "{status} {key}");
            assert_eq!(e.health_status(), "error");
            assert!(!e.safe_message().contains("synthetic-secret"));
        }
    }
    // Any other 400/404 shape keeps the plain invalid-request mapping.
    let f = fixture(vec![reply(
        404,
        json!({"detail":{"code":"model_not_found","message":"private"}}),
    )])
    .await;
    assert_eq!(
        synth(&f, json!({})).await.err().unwrap().safe_message(),
        "来源不接受这些参数"
    );
}

#[tokio::test]
async fn voicestudio_model_matrix_matches_wire_for_named_voices() {
    let mut f = fixture(vec![(200, "audio/mpeg", b"ID3synthetic".to_vec())]).await;
    for (id, speed, prompt, clone) in [
        ("omnivoice", true, false, true),
        ("qwen3-tts", false, false, true),
        ("moss-tts-nano", false, false, true),
        ("cosyvoice", true, true, true),
        ("indextts2", true, true, true),
        ("voxcpm2", true, true, true),
        ("omnivoice-subprocess", true, true, true),
        ("kittentts", true, false, false),
        ("mlx-audio", true, true, false),
        ("future-engine", true, true, false),
    ] {
        let m=models(&json!({"data":[{"id":id,"voicestudio":{"kind":"tts","alias_for_active_engine":false}}]})).ok().unwrap().remove(0);
        let mut expected = vec!["zh", "en", "ja", "ko"];
        match id {
            "qwen3-tts" => expected.extend(["de", "fr", "es", "it", "pt", "ru"]),
            "indextts2" => expected.truncate(3),
            "kittentts" => expected = vec!["en"],
            _ => {}
        }
        assert_eq!(engine(id).cloning(), clone);
        assert_eq!(m.capabilities.languages, expected);
        assert_eq!(languages(&m.option_schema), expected);
        assert_eq!(m.default_options["language"], expected[0]);
        assert_eq!(m.default_options.contains_key("speed"), speed);
        assert_eq!(m.default_options.contains_key("instructions"), prompt);
        let voice = if id == "kittentts" {
            "default"
        } else {
            "named"
        };
        for language in expected {
            let mut input = json!({"language":language});
            let mut wire = json!({"model":id,"voice":voice,"input":"test","response_format":"mp3"});
            if id != "moss-tts-nano" {
                wire["language"] = json!(language);
                wire["speed"] = json!(1.0);
            }
            if speed {
                input["speed"] = json!(1.15);
                wire["speed"] = json!(1.15);
            }
            if prompt {
                input["instructions"] = json!("轻声");
                wire["instructions"] = json!("轻声");
            }
            let options = schema::validate(&m.option_schema, &input).unwrap();
            assert!(VoiceStudioAdapter
                .synthesize(
                    &f.ctx(),
                    SynthRequest {
                        model_key: id,
                        voice_key: voice,
                        text: "test",
                        options: &options
                    }
                )
                .await
                .is_ok());
            assert_eq!(f.rx.recv().await.unwrap().2, wire);
        }
        for (key, value) in [
            ("instructions", json!("style")),
            ("speed", json!(1.2)),
            ("seed", json!(1)),
            ("num_step", json!(12)),
            ("language", json!("ko")),
        ] {
            if m.default_options.contains_key(key) && key != "language"
                || key == "language" && m.capabilities.languages.iter().any(|v| v == "ko")
                || id == "omnivoice" && matches!(key, "seed" | "num_step")
            {
                continue;
            }
            assert!(VoiceStudioAdapter
                .synthesize(
                    &f.ctx(),
                    SynthRequest {
                        model_key: id,
                        voice_key: voice,
                        text: "test",
                        options: json!({key:value}).as_object().unwrap()
                    }
                )
                .await
                .is_err());
        }
        for bad in [
            json!({"language":"yue"}),
            json!({"duration":1}),
            json!({"num_steps":8}),
            json!({"guidance_scale":2}),
            json!({"instruct":"test"}),
            json!({"language":if id=="qwen3-tts" {"auto"}else{"de"}}),
        ] {
            assert!(schema::validate(&m.option_schema, &bad).is_err());
            assert!(
                matches!(VoiceStudioAdapter.synthesize(&f.ctx(),SynthRequest{model_key:id,voice_key:"named",text:"test",options:bad.as_object().unwrap()}).await,Err(AdapterError::InvalidRequest(s)) if !s.is_empty())
            );
        }
        assert!(f.rx.try_recv().is_err());
    }
}

#[tokio::test]
async fn voicestudio_private_engines_stay_out_of_shared_voices() {
    let f = fixture(vec![
        reply(200, json!({"data":[]})),
        reply(
            200,
            json!({"voices":[
                {"type":"profile","name":"ts_ref_x","voice_id":"private","engines":["voxcpm2"]},
                {"type":"profile","name":"ts_ref_y","voice_id":"unknown","engines":null},
                {"type":"profile","name":"ordinary","voice_id":"named","engines":["voxcpm2"]}
            ]}),
        ),
    ])
    .await;
    let c = VoiceStudioAdapter.discover(&f.ctx()).await.ok().unwrap();
    assert_eq!(c.profiles.len(), 3);
    assert!(c.profiles[0].reserved);
    assert!(c.profiles[1].engines.is_none());
    assert!(!c.profiles[2].reserved);
    assert_eq!(c.profiles[2].engines, Some(vec!["voxcpm2".into()]));
    assert_eq!(c.voices.len(), 2);
    assert_eq!(c.voices[1].voice_key, "named");
}

#[tokio::test]
async fn omnivoice_optional_integers_are_exact_top_level_and_private() {
    let mut f = fixture(vec![(200, "audio/mpeg", b"ID3synthetic".to_vec())]).await;
    for supplied in [
        json!({}),
        json!({"num_step":16}),
        json!({"seed":0}),
        json!({"num_step":1,"seed":0}),
        json!({"num_step":128,"seed":2147483647}),
    ] {
        assert!(synth(&f, supplied.clone()).await.is_ok());
        let (path, _, body) = f.rx.recv().await.unwrap();
        assert_eq!(path, "/v1/audio/speech");
        let mut expected = json!({"model":"omnivoice","input":"合成测试。","voice":"default","language":"zh","speed":1.0,"response_format":"mp3"});
        expected
            .as_object_mut()
            .unwrap()
            .extend(supplied.as_object().unwrap().clone());
        assert_eq!(body, expected);
        let mut safe = json!({"source":"frozen_options","upstream_confirmed":false});
        safe.as_object_mut()
            .unwrap()
            .extend(supplied.as_object().unwrap().clone());
        assert_eq!(omnivoice_request(&body), safe);
    }
    for key in ["seed", "num_step"] {
        for value in [
            "null",
            "false",
            "true",
            "\"1\"",
            "[]",
            "{}",
            "-1",
            "-0",
            "1.5",
            "1.0",
            "1e1",
            "1.0000000000000000001",
            "1e999",
            "2147483648",
        ] {
            let bad = serde_json::from_str(&format!(r#"{{"{key}":{value}}}"#)).unwrap();
            assert!(matches!(
                synth(&f, bad).await,
                Err(AdapterError::InvalidRequest(_))
            ));
        }
        for model in [
            "omnivoice-subprocess",
            "OmniVoice",
            "voxcpm2",
            "qwen3-tts",
            "future",
        ] {
            let opts = json!({(key):1});
            let req = SynthRequest {
                model_key: model,
                voice_key: "default",
                text: "synthetic",
                options: opts.as_object().unwrap(),
            };
            assert!(matches!(
                VoiceStudioAdapter.synthesize(&f.ctx(), req).await,
                Err(AdapterError::InvalidRequest(_))
            ));
        }
    }
    for bad in [
        json!({"num_step":0}),
        json!({"num_step":129}),
        json!({"seed":0,"private-key":1}),
    ] {
        let errors = schema::validate(&options("omnivoice"), &bad).unwrap_err();
        assert!(!json!(errors).to_string().contains("private-key"));
        assert!(matches!(
            synth(&f, bad).await,
            Err(AdapterError::InvalidRequest(_))
        ));
    }
    assert!(f.rx.try_recv().is_err());
    let mut f = fixture(vec![reply(
        400,
        json!({"error":{"message":"synthetic-secret private-text private-style private-voice"}}),
    )])
    .await;
    let e = synth(&f, json!({"seed":0})).await.err().unwrap();
    assert!(!e.safe_message().contains("private"));
    assert!(!e.safe_message().contains("synthetic-secret"));
    let (_, _, body) = f.rx.recv().await.unwrap();
    assert_eq!(
        omnivoice_request(&body),
        json!({"source":"frozen_options","upstream_confirmed":false,"seed":0})
    );
}

#[tokio::test]
async fn unsafe_voice_and_control_never_reach_speech() {
    let mut f = fixture(vec![(200, "audio/mpeg", b"ID3synthetic".to_vec())]).await;
    for (key, voice, text) in [
        ("kittentts", "named", "test"),
        ("moss-tts-nano", "default", "test"),
        ("moss-tts-nano", " alloy ", "test"),
        ("indextts2", "default", "test"),
        ("qwen3-tts", "default", "test"),
        ("voxcpm2", "named", " \n(aside)正文"),
        ("voxcpm2", "named", "()"),
    ] {
        assert!(VoiceStudioAdapter
            .synthesize(
                &f.ctx(),
                SynthRequest {
                    model_key: key,
                    voice_key: voice,
                    text,
                    options: &Map::new()
                }
            )
            .await
            .is_err());
    }
    assert!(f.rx.try_recv().is_err());
    for text in ["（旁白）正文", "正文(aside)", "(unclosed"] {
        assert!(VoiceStudioAdapter
            .synthesize(
                &f.ctx(),
                SynthRequest {
                    model_key: "voxcpm2",
                    voice_key: "named",
                    text,
                    options: &Map::new()
                }
            )
            .await
            .is_ok());
        assert_eq!(f.rx.recv().await.unwrap().2["input"], text);
    }
    for key in ["OmniVoice", "omnivoice ", "omnivoice-new", "future-engine"] {
        assert!(!engine(key).cloning());
        assert!(validate_options(key, &json!({"seed":1}), false).is_err());
    }
    assert!(voice_allowed("fake", "kittentts", "named"));
    let mut v = json!({});
    annotate(&mut v, "xai", "omnivoice");
    assert_eq!(v, json!({}));
}
