use super::*;
use sha2::Digest as _;
#[test]
fn voice_metadata_fills_missing_fields_and_preserves_supplied_fields() {
    let rows=voices(&json!({"system_voice":[
        {"voice_id":"English_CalmWoman","voice_name":"Calm Woman","language":"fr","gender":"source-gender"},
        {"voice_id":"Korean_AirheadedGirl","voice_name":"Airheaded Girl"}
    ]})).unwrap_or_else(|_| panic!("synthetic voice metadata"));
    let supplied = rows
        .iter()
        .find(|v| v.voice_key == "English_CalmWoman")
        .unwrap_or_else(|| panic!("synthetic voice metadata"));
    assert_eq!(supplied.language.as_deref(), Some("fr"));
    assert_eq!(supplied.gender.as_deref(), Some("source-gender"));
    let inferred = rows
        .iter()
        .find(|v| v.voice_key == "Korean_AirheadedGirl")
        .unwrap_or_else(|| panic!("synthetic voice metadata"));
    assert_eq!(inferred.language.as_deref(), Some("ko"));
    assert_eq!(inferred.gender.as_deref(), Some("female"));
    assert!(fallback().iter().all(|v| v.language.is_some()));
}
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};
struct Fixture {
    url: Url,
    secret: Zeroizing<String>,
    client: reqwest::Client,
    rx: mpsc::UnboundedReceiver<(HeaderMap, Value)>,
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
            settings: &Value::Null,
            http: &self.client,
        }
    }
}
async fn fixture(status: u16, value: Value) -> Fixture {
    let (tx, rx) = mpsc::unbounded_channel();
    let app = Router::new()
        .route("/v1/t2a_v2", post(handler))
        .route("/v1/get_voice", post(handler))
        .with_state(Arc::new((tx, Mutex::new((status, value)))));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Fixture {
        url,
        secret: Zeroizing::new("synthetic-secret".into()),
        client: registry::http_client(2).unwrap(),
        rx,
        task,
    }
}
type Server = Arc<(
    mpsc::UnboundedSender<(HeaderMap, Value)>,
    Mutex<(u16, Value)>,
)>;
async fn handler(
    State(s): State<Server>,
    h: HeaderMap,
    Json(v): Json<Value>,
) -> (StatusCode, Json<Value>) {
    s.0.send((h, v)).unwrap();
    let r = s.1.lock().await;
    (StatusCode::from_u16(r.0).unwrap(), Json(r.1.clone()))
}
fn response() -> Value {
    json!({"base_resp":{"status_code":0},"data":{"audio":"494433ff"},"extra_info":{"audio_length":1234}})
}
async fn synth(f: &Fixture, o: Map<String, Value>) -> Result<SynthOutput, AdapterError> {
    MinimaxAdapter
        .synthesize(
            &f.ctx(),
            SynthRequest {
                model_key: "speech-2.8-hd",
                voice_key: "Calm_Woman",
                text: "合成测试。",
                options: &o,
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
#[tokio::test]
async fn minimax_request_shape() {
    let mut f = fixture(200, response()).await;
    assert!(synth(
        &f,
        json!({"emotion":"","language_boost":"auto"})
            .as_object()
            .unwrap()
            .clone()
    )
    .await
    .is_ok());
    let (h, v) = f.rx.recv().await.unwrap();
    assert_eq!(h["authorization"], "Bearer synthetic-secret");
    assert_eq!(
        v,
        json!({"model":"speech-2.8-hd","text":"合成测试。","stream":false,"output_format":"hex","voice_setting":{"voice_id":"Calm_Woman","speed":1.0,"vol":1.0,"pitch":0},"audio_setting":{"format":"mp3","sample_rate":32000,"bitrate":128000,"channel":1}})
    );
    assert!(
        synth(&f, json!({"emotion":"calm"}).as_object().unwrap().clone())
            .await
            .is_ok()
    );
    let (_, v) = f.rx.recv().await.unwrap();
    assert_eq!(v["language_boost"], "Chinese");
    assert_eq!(v["voice_setting"]["emotion"], "calm");
    assert!(synth(
        &f,
        json!({"emotion":"whisper"}).as_object().unwrap().clone()
    )
    .await
    .is_err());
}
#[tokio::test]
async fn minimax_hex_audio_and_duration() {
    let f = fixture(200, response()).await;
    let output = synth(&f, Map::new())
        .await
        .unwrap_or_else(|_| panic!("synthesis failed"));
    assert_eq!(output.mp3, vec![73, 68, 51, 255]);
    assert_eq!(output.duration_ms, Some(1234));
    assert!(output.char_timestamps.is_none());
    for hex in ["", "1", "gg", "é"] {
        assert!(decode(&json!({"data":{"audio":hex}})).is_err());
    }
    assert!(decode(&json!({"data":null})).is_err());
}
#[tokio::test]
async fn minimax_error_mapping() {
    for (http, code, expected) in [
        (401, 0, "auth"),
        (403, 0, "auth"),
        (429, 0, "rate"),
        (500, 0, "unavailable"),
        (503, 0, "unavailable"),
        (422, 0, "invalid"),
        (302, 0, "bad"),
        (200, 1004, "auth"),
        (200, 1002, "rate"),
        (200, 1039, "rate"),
        (200, 1000, "unavailable"),
        (200, 1001, "unavailable"),
        (200, 1024, "unavailable"),
        (200, 2013, "invalid"),
        // 只有明确的缺失码才触发音色重建，未知码不能触发重传。
        (200, 2054, "voice_not_found"),
        (200, 2049, "bad"),
        (200, 1033, "bad"),
        (200, 12345, "bad"),
    ] {
        let f = fixture(
            http,
            json!({"base_resp":{"status_code":code,"status_msg":"private upstream message"}}),
        )
        .await;
        let e = synth(&f, Map::new()).await.err().unwrap();
        assert_eq!(tag(&e), expected, "http={http} code={code}");
    }
    let mut f = fixture(200, response()).await;
    f.task.abort();
    tokio::task::yield_now().await;
    assert_eq!(tag(&synth(&f, Map::new()).await.err().unwrap()), "offline");
    f.client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(25))
        .no_proxy()
        .build()
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    f.url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let hold = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    });
    assert_eq!(tag(&synth(&f, Map::new()).await.err().unwrap()), "timeout");
    hold.abort();
}
#[tokio::test]
async fn minimax_voice_catalog_and_fallback() {
    let mut f=fixture(200,json!({"base_resp":{"status_code":0},"system_voice":[{"voice_id":"narrator","voice_name":"温柔旁白","description":["第一句","第二句"]}],"voice_cloning":[{"voice_id":"clone"}],"voice_generation":[{"voice_id":"designed"}]})).await;
    assert!(MinimaxAdapter.health(&f.ctx()).await.is_ok());
    assert_eq!(f.rx.recv().await.unwrap().1, json!({"voice_type":"system"}));
    let catalog = MinimaxAdapter
        .discover(&f.ctx())
        .await
        .unwrap_or_else(|_| panic!());
    assert_eq!(f.rx.recv().await.unwrap().1, json!({"voice_type":"all"}));
    assert_eq!(catalog.models.len(), 6);
    assert_eq!(catalog.voices.len(), 3);
    assert!(catalog.warning.is_none());
    assert!(catalog
        .voices
        .iter()
        .any(|v| v.description.as_deref() == Some("第一句；第二句")));
    assert!(catalog
        .voices
        .iter()
        .any(|v| matches!(v.kind, VoiceKind::Cloned) && v.display_name == "clone"));
    let f = fixture(403, json!({})).await;
    let c = MinimaxAdapter
        .discover(&f.ctx())
        .await
        .unwrap_or_else(|_| panic!());
    assert_eq!(c.voices.len(), 8);
    assert_eq!(c.warning, Some(FALLBACK_WARNING));
}
#[tokio::test]
async fn minimax_secret_not_in_errors() {
    for v in [
        json!({"base_resp":{"status_code":2013,"status_msg":"synthetic-secret 合成测试。"}}),
        json!({"data":{"audio":"synthetic-secret"}}),
    ] {
        let f = fixture(200, v).await;
        let e = synth(&f, Map::new()).await.err().unwrap();
        assert!(!e.safe_message().contains("synthetic-secret"));
        match e {
            AdapterError::InvalidRequest(s) | AdapterError::BadResponse(s) => assert!(s.is_empty()),
            _ => panic!(),
        }
    }
}

#[tokio::test]
async fn minimax_bounded_malformed_and_redirect_responses() {
    let f = fixture(200, response()).await;
    assert!(matches!(
        super::post(&f.ctx(), "v1/get_voice", json!({}), 8).await,
        Err(AdapterError::BadResponse(_))
    ));
    for raw in [
        "not json",
        "{}",
        "{\"base_resp\":{\"status_code\":0},\"data\":null}",
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = Router::new().route("/v1/t2a_v2", post(move || async move { raw }));
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ctx = ProviderCtx {
            base_url: &url,
            ..f.ctx()
        };
        let e = MinimaxAdapter
            .synthesize(
                &ctx,
                SynthRequest {
                    model_key: "speech-2.8-hd",
                    voice_key: "Calm_Woman",
                    text: "合成",
                    options: &Map::new(),
                },
            )
            .await
            .err()
            .unwrap();
        assert_eq!(tag(&e), "bad");
        task.abort();
    }
}

// ---- lazy reference-voice cloning ----

/// 生成内容固定的单声道 PCM WAV，不依赖外部媒体工具。
fn wav_bytes(sample_rate: u32, seconds: f64) -> Vec<u8> {
    let samples = (sample_rate as f64 * seconds) as usize;
    let mut data = Vec::with_capacity(samples * 2);
    for i in 0..samples {
        let value = ((i as f64 * 0.05).sin() * 12_000.0) as i16;
        data.extend_from_slice(&value.to_le_bytes());
    }
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}
fn hash_of(seed: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(seed.as_bytes()))
}
struct CloneFixture {
    url: Url,
    secret: Zeroizing<String>,
    client: reqwest::Client,
    rx: mpsc::UnboundedReceiver<(String, HeaderMap, Value)>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for CloneFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl CloneFixture {
    fn ctx(&self) -> ProviderCtx<'_> {
        ProviderCtx {
            base_url: &self.url,
            secret: Some(&self.secret),
            settings: &Value::Null,
            http: &self.client,
        }
    }
}
type CloneServer = Arc<(
    mpsc::UnboundedSender<(String, HeaderMap, Value)>,
    Mutex<Value>,
    Mutex<Value>,
)>;
// Real MiniMax returns an integer file_id.
const DEFAULT_UPLOAD_REPLY: &str =
    r#"{"base_resp":{"status_code":0,"status_msg":"success"},"file":{"file_id":472337450717441}}"#;
async fn clone_fixture() -> CloneFixture {
    clone_fixture_with_replies(
        serde_json::from_str(DEFAULT_UPLOAD_REPLY).unwrap(),
        json!({"base_resp":{"status_code":0,"status_msg":"success"}}),
    )
    .await
}
async fn clone_fixture_with_clone_reply(clone_reply: Value) -> CloneFixture {
    clone_fixture_with_replies(
        serde_json::from_str(DEFAULT_UPLOAD_REPLY).unwrap(),
        clone_reply,
    )
    .await
}
async fn clone_fixture_with_replies(upload_reply: Value, clone_reply: Value) -> CloneFixture {
    let (tx, rx) = mpsc::unbounded_channel();
    let state: CloneServer = Arc::new((tx, Mutex::new(clone_reply), Mutex::new(upload_reply)));
    let app = Router::new()
        .route(
            "/v1/files/upload",
            post(|State(s): State<CloneServer>, h: HeaderMap, mut mp: axum::extract::multipart::Multipart| async move {
                let mut purpose = String::new();
                let mut file_name = String::new();
                let mut content_type = String::new();
                let mut audio = Vec::new();
                let mut audio_sha = String::new();
                let mut magic = String::new();
                while let Some(mut field) = mp.next_field().await.unwrap() {
                    match field.name() {
                        Some("purpose") => purpose = field.text().await.unwrap(),
                        Some("file") => {
                            file_name = field.file_name().unwrap_or("").to_owned();
                            content_type = field
                                .content_type()
                                .map(|v| v.to_string())
                                .unwrap_or_default();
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
                        _ => {}
                    }
                }
                s.0
                    .send((
                        "/v1/files/upload".into(),
                        h,
                        json!({"purpose":purpose,"file_name":file_name,"content_type":content_type,"audio_sha":audio_sha,"magic":magic,"byte_len":audio.len()}),
                    ))
                    .unwrap();
                (StatusCode::OK, Json(s.2.lock().await.clone()))
            }),
        )
        .route(
            "/v1/voice_clone",
            post(|State(s): State<CloneServer>, h: HeaderMap, Json(v): Json<Value>| async move {
                s.0
                    .send(("/v1/voice_clone".into(), h, v))
                    .unwrap();
                (StatusCode::OK, Json(s.1.lock().await.clone()))
            }),
        )
        .layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    CloneFixture {
        url,
        secret: Zeroizing::new("synthetic-secret".into()),
        client: registry::http_client(30).unwrap(),
        rx,
        task,
    }
}
fn payload<'a>(
    audio: &'a [u8],
    hash: &'a str,
) -> (ReferenceVoicePayload<'a>, String, String, String, u64) {
    (
        ReferenceVoicePayload {
            audio,
            language: "zh",
            transcript: "参考文本",
            duration_ms: 15_000,
            content_hash: hash,
        },
        "zh".into(),
        "参考文本".into(),
        hash.into(),
        15_000,
    )
}
#[test]
fn clone_voice_ids_are_unique_letter_starting_and_hash_free() {
    // ids carry fresh randomness per registration so two
    // accounts (or a reclaimed-clone rebind) sharing one MiniMax key can
    // never collide on `voice_id`.
    let mut seen = std::collections::HashSet::new();
    for _ in 0..200 {
        let id = new_clone_voice_id();
        assert!(is_clone_voice_id(&id));
        let suffix = id.strip_prefix("ts_ref_").unwrap();
        assert_eq!(suffix.chars().count(), 16);
        assert!(suffix.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(suffix
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase()));
        assert!(seen.insert(id));
    }
    assert!(!is_clone_voice_id("Calm_Woman"));
}
#[tokio::test]
async fn minimax_ensure_reference_uploads_then_clones_once() {
    let mut f = clone_fixture().await;
    let audio = wav_bytes(24_000, 15.0);
    let hash = hash_of("synthetic-binding");
    let (p, language, transcript, expected_hash, duration) = payload(&audio, &hash);
    let binding = MinimaxAdapter
        .ensure_reference_voice(&f.ctx(), &p)
        .await
        .unwrap_or_else(|_| panic!("clone registration"));
    assert!(is_clone_voice_id(&binding.remote_voice_id));
    assert_eq!(binding.remote_file_id.as_deref(), Some("472337450717441"));
    let (path, h, upload) = f.rx.recv().await.unwrap();
    assert_eq!(path, "/v1/files/upload");
    assert_eq!(h["authorization"], "Bearer synthetic-secret");
    assert_eq!(upload["purpose"], "voice_clone");
    assert_eq!(upload["file_name"], "reference.wav");
    assert_eq!(upload["content_type"], "audio/wav");
    assert_eq!(
        upload["audio_sha"],
        format!("{:x}", sha2::Sha256::digest(&audio))
    );
    assert_eq!(upload["byte_len"], audio.len());
    assert_eq!(upload["magic"], "52494646");
    let (path, h, cloned) = f.rx.recv().await.unwrap();
    assert_eq!(path, "/v1/voice_clone");
    assert_eq!(h["authorization"], "Bearer synthetic-secret");
    // Round-2 review (Major): the wire form must be a JSON integer, not a
    // string — serde_json equality compares number vs string types.
    assert!(
        cloned["file_id"].is_number(),
        "voice_clone file_id must be an integer on the wire"
    );
    assert_eq!(
        cloned,
        json!({"file_id":472337450717441i64,"voice_id":binding.remote_voice_id})
    );
    assert_eq!(p.language, language);
    assert_eq!(p.transcript, transcript);
    assert_eq!(p.content_hash, expected_hash);
    assert_eq!(p.duration_ms, duration);
    assert!(
        f.rx.try_recv().is_err(),
        "exactly one upload per registration"
    );
}
#[tokio::test]
async fn minimax_ensure_reference_transcodes_oversized_wav_to_mp3() {
    let mut f = clone_fixture().await;
    // 240 s at 44.1 kHz mono 16-bit PCM is ~21 MB, above the 20 MB provider
    // limit; the adapter must convert to 192 kbit/s MP3 before upload.
    let audio = wav_bytes(44_100, 240.0);
    assert!(audio.len() > 20 * 1024 * 1024);
    let hash = hash_of("synthetic-oversized");
    let (p, ..) = payload(&audio, &hash);
    MinimaxAdapter
        .ensure_reference_voice(&f.ctx(), &p)
        .await
        .unwrap_or_else(|_| panic!("transcoded clone registration"));
    let (_, _, upload) = f.rx.recv().await.unwrap();
    assert_eq!(upload["file_name"], "reference.mp3");
    assert_eq!(upload["content_type"], "audio/mpeg");
    let magic = upload["magic"].as_str().unwrap();
    assert!(
        magic.starts_with("494433") || magic.starts_with("ff"),
        "uploaded part must be an MP3 container, got {magic}"
    );
    assert!(upload["byte_len"].as_u64().unwrap() < 12 * 1024 * 1024);
}
#[tokio::test]
async fn minimax_ensure_reference_rejects_bad_payloads_without_uploading() {
    let mut f = clone_fixture().await;
    let hash = hash_of("synthetic-reject");
    for audio in [vec![], vec![0u8; 33 * 1024 * 1024]] {
        let (p, ..) = payload(&audio, &hash);
        assert!(matches!(
            MinimaxAdapter.ensure_reference_voice(&f.ctx(), &p).await,
            Err(AdapterError::InvalidRequest(_))
        ));
    }
    let audio = wav_bytes(24_000, 3.0);
    for bad in ["short".to_owned(), format!("{}0", hash_of("x"))] {
        let (p, ..) = payload(&audio, &bad);
        assert!(matches!(
            MinimaxAdapter.ensure_reference_voice(&f.ctx(), &p).await,
            Err(AdapterError::InvalidRequest(_))
        ));
    }
    assert!(f.rx.try_recv().is_err());
}
#[tokio::test]
async fn minimax_discover_filters_ts_ref_clones_from_public_catalog() {
    let value = json!({"base_resp":{"status_code":0},
        "system_voice":[{"voice_id":"Calm_Woman","voice_name":"平静女声"}],
        "voice_cloning":[
            {"voice_id":"my-clone-01","voice_name":"我的克隆"},
            {"voice_id":"ts_ref_0123456789abcdef","voice_name":"ts_ref_0123456789abcdef"}],
        "voice_generation":[]});
    let f = fixture(200, value.clone()).await;
    let catalog = MinimaxAdapter
        .discover(&f.ctx())
        .await
        .unwrap_or_else(|_| panic!("discover"));
    assert!(catalog.warning.is_none());
    assert!(catalog.voices.iter().any(|v| v.voice_key == "my-clone-01"));
    assert!(catalog
        .voices
        .iter()
        .all(|v| !v.voice_key.starts_with("ts_ref_")));
    let filtered = voices(&value).unwrap_or_else(|_| panic!("voices"));
    assert_eq!(filtered.len(), 2);
}

#[tokio::test]
async fn minimax_voice_codes_are_verified_and_auth_never_self_heals() {
    // 凭据、限流和余额错误不会因消息中包含音色关键词而触发重传。
    for (code, msg, expected) in [
        (2054, "voice id not exist", "voice_not_found"),
        (1004, "invalid api key", "auth"),
        (1004, "voice key invalid", "auth"),
        (1002, "voice rate limited", "rate"),
        (1024, "voice balance", "unavailable"),
        (2013, "voice parameter", "invalid"),
        // Unconfirmed codes stay ordinary unknowns even with voice wording.
        (2049, "voice does not exist", "bad"),
        (12345, "Invalid Voice_id", "bad"),
        (12345, "音色不存在或已回收", "bad"),
    ] {
        let f = fixture(
            200,
            json!({"base_resp":{"status_code":code,"status_msg":msg}}),
        )
        .await;
        let e = synth(&f, Map::new()).await.err().unwrap();
        assert_eq!(tag(&e), expected, "code={code} msg={msg}");
        if let AdapterError::VoiceNotFound { code: found } = e {
            assert_eq!(found, 2054);
            assert_eq!(code, 2054);
        }
    }
}

#[tokio::test]
async fn minimax_registration_never_maps_codes_to_voice_not_found_by_wording() {
    // with the keyword heuristic removed, only the
    // verified 2054 code maps to VoiceNotFound; an upload/clone failure with
    // voice wording stays a plain BadResponse.
    let mut f = clone_fixture_with_clone_reply(json!({
        "base_resp":{"status_code":12345,"status_msg":"voice does not exist"}
    }))
    .await;
    let audio = wav_bytes(24_000, 15.0);
    let hash = hash_of("synthetic-heuristic");
    let (p, ..) = payload(&audio, &hash);
    let e = MinimaxAdapter
        .ensure_reference_voice(&f.ctx(), &p)
        .await
        .err()
        .unwrap();
    assert_eq!(tag(&e), "bad");
    // The upload still happened before the clone call failed.
    let (_, _, upload) = f.rx.recv().await.unwrap();
    assert_eq!(upload["purpose"], "voice_clone");
}

#[tokio::test]
async fn minimax_ensure_reference_accepts_integer_file_ids() {
    // /v1/files/upload returns `file_id` as a JSON integer;
    // the adapter must normalize it to a string and still reach /v1/voice_clone.
    let mut f = clone_fixture_with_replies(
        json!({"base_resp":{"status_code":0,"status_msg":"success"},"file":{"file_id":472337450717448u64}}),
        json!({"base_resp":{"status_code":0,"status_msg":"success"}}),
    )
    .await;
    let audio = wav_bytes(24_000, 15.0);
    let hash = hash_of("synthetic-integer-file-id");
    let (p, ..) = payload(&audio, &hash);
    let binding = MinimaxAdapter
        .ensure_reference_voice(&f.ctx(), &p)
        .await
        .unwrap_or_else(|_| panic!("clone registration"));
    assert_eq!(binding.remote_file_id.as_deref(), Some("472337450717448"));
    let (_, _, upload) = f.rx.recv().await.unwrap();
    assert_eq!(upload["purpose"], "voice_clone");
    let (_, _, cloned) = f.rx.recv().await.unwrap();
    assert!(
        cloned["file_id"].is_number(),
        "an integer file_id stays an integer on the wire"
    );
    assert_eq!(cloned["file_id"], json!(472337450717448i64));
    assert!(is_clone_voice_id(cloned["voice_id"].as_str().unwrap()));
}

#[tokio::test]
async fn minimax_ensure_reference_resends_integer_looking_strings_as_numbers() {
    // Round-2 review (Major): a string that parses as an integer is sent as
    // a number (MiniMax voice_clone schema is int64); a non-numeric string
    // keeps its string form so the provider can reject it visibly.
    for (uploaded, expected) in [
        (json!("472337450717449"), json!(472337450717449i64)),
        (json!("not-an-int"), json!("not-an-int")),
    ] {
        let mut f = clone_fixture_with_replies(
            json!({"base_resp":{"status_code":0,"status_msg":"success"},"file":{"file_id":uploaded}}),
            json!({"base_resp":{"status_code":0,"status_msg":"success"}}),
        )
        .await;
        let audio = wav_bytes(24_000, 15.0);
        let hash = hash_of("synthetic-string-file-id");
        let (p, ..) = payload(&audio, &hash);
        let binding = MinimaxAdapter
            .ensure_reference_voice(&f.ctx(), &p)
            .await
            .unwrap_or_else(|_| panic!("clone registration"));
        assert_eq!(
            binding.remote_file_id.as_deref(),
            Some(uploaded.as_str().unwrap()),
            "the binding stores text"
        );
        let (_, _, _) = f.rx.recv().await.unwrap();
        let (_, _, cloned) = f.rx.recv().await.unwrap();
        assert_eq!(cloned["file_id"], expected, "uploaded {uploaded}");
        if expected.is_number() {
            assert!(cloned["file_id"].is_number());
        } else {
            assert!(cloned["file_id"].is_string());
        }
    }
}
