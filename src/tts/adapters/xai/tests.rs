use super::*;
#[test]
fn xai_voice_metadata_preserves_sources_and_only_fills_missing() {
    let rows=voices(&json!({"voices":[{"voice_id":"English_CalmWoman","name":"Calm Woman","language":"es","gender":"source-gender"},{"voice_id":"Korean_AirheadedGirl","name":"Airheaded Girl"}]}),VoiceKind::Builtin).unwrap_or_else(|_| panic!("synthetic voice metadata"));
    assert_eq!(rows[0].language.as_deref(), Some("es"));
    assert_eq!(rows[0].gender.as_deref(), Some("source-gender"));
    assert_eq!(rows[1].language.as_deref(), Some("ko"));
    assert_eq!(rows[1].gender.as_deref(), Some("female"));
}
use axum::{
    body::Body,
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};
type Observation = (String, HeaderMap, Value);
struct Fixture {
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
            settings: &Value::Null,
            http: &self.client,
        }
    }
}
type Server = Arc<(
    mpsc::UnboundedSender<Observation>,
    Mutex<Vec<(u16, String, Vec<u8>)>>,
)>;
async fn handler(
    State(s): State<Server>,
    OriginalUri(uri): OriginalUri,
    h: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    s.0.send((uri.to_string(), h, body.map(|v| v.0).unwrap_or(Value::Null)))
        .unwrap();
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
async fn fixture(replies: Vec<(u16, &str, Vec<u8>)>) -> Fixture {
    let (tx, rx) = mpsc::unbounded_channel();
    let state: Server = Arc::new((
        tx,
        Mutex::new(
            replies
                .into_iter()
                .map(|(s, c, b)| (s, c.into(), b))
                .collect(),
        ),
    ));
    let app = Router::new()
        .route("/v1/tts", post(handler))
        .route("/v1/tts/voices", get(handler))
        .route("/v1/custom-voices", get(handler))
        .with_state(state);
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
fn reply(status: u16, value: Value) -> (u16, &'static str, Vec<u8>) {
    (
        status,
        "application/json",
        serde_json::to_vec(&value).unwrap(),
    )
}
async fn synth(f: &Fixture, o: Value) -> Result<SynthOutput, AdapterError> {
    XaiAdapter
        .synthesize(
            &f.ctx(),
            SynthRequest {
                model_key: "grok-tts",
                voice_key: "eve",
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
#[tokio::test]
async fn xai_request_shape() {
    let mut f = fixture(vec![(200, "audio/mpeg", b"ID3".to_vec())]).await;
    assert!(synth(&f, json!({})).await.is_ok());
    let (path, h, v) = f.rx.recv().await.unwrap();
    assert_eq!(path, "/v1/tts");
    assert_eq!(h["authorization"], "Bearer synthetic-secret");
    assert_eq!(
        v,
        json!({"text":"合成测试。","voice_id":"eve","language":"zh","speed":1.0,"text_normalization":false,"output_format":{"codec":"mp3","sample_rate":24000,"bit_rate":128000}})
    );
    for o in [
        json!({"language":null}),
        json!({"language":"bn"}),
        json!({"speed":0.65}),
        json!({"speed":1.51}),
        json!({"speed":1.01}),
        json!({"model":"other"}),
    ] {
        assert!(matches!(
            synth(&f, o).await,
            Err(AdapterError::InvalidRequest(_))
        ))
    }
    assert!(synth(
        &f,
        json!({"language":"auto","speed":1.5,"text_normalization":true})
    )
    .await
    .is_ok());
    let m = models().remove(0);
    assert_eq!(m.capabilities.languages.len(), 16);
    assert_eq!(m.capabilities.max_input_chars, 15000);
    for text in [String::new(), "字".repeat(15001)] {
        assert!(matches!(
            XaiAdapter
                .synthesize(
                    &f.ctx(),
                    SynthRequest {
                        model_key: "grok-tts",
                        voice_key: "eve",
                        text: &text,
                        options: &Map::new()
                    }
                )
                .await,
            Err(AdapterError::InvalidRequest(_))
        ))
    }
}
#[tokio::test]
async fn xai_raw_audio_response() {
    let f = fixture(vec![(
        200,
        "audio/mpeg; charset=binary",
        b"ID3\xff".to_vec(),
    )])
    .await;
    let out = synth(&f, json!({})).await.unwrap_or_else(|_| panic!());
    assert_eq!(out.mp3, b"ID3\xff");
    assert!(out.duration_ms.is_none() && out.char_timestamps.is_none());
    for (content, bytes) in [
        ("audio/mpeg", vec![]),
        ("application/json", b"{}".to_vec()),
        ("text/plain", b"private".to_vec()),
    ] {
        let f = fixture(vec![(200, content, bytes)]).await;
        assert_eq!(tag(&synth(&f, json!({})).await.err().unwrap()), "bad");
    }
    let response = request(&f.ctx(), "v1/tts", Some(json!({})), None)
        .await
        .unwrap_or_else(|_| panic!());
    assert!(matches!(
        bytes(response, 1).await,
        Err(AdapterError::BadResponse(_))
    ));
}
#[tokio::test]
async fn xai_error_mapping() {
    for (status, expected) in [
        (401, "auth"),
        (403, "auth"),
        (429, "rate"),
        (500, "unavailable"),
        (502, "unavailable"),
        (503, "unavailable"),
        (504, "unavailable"),
        (400, "invalid"),
        (404, "invalid"),
        (422, "invalid"),
        (302, "bad"),
    ] {
        let f = fixture(vec![reply(
            status,
            json!({"error":{"message":"private synthetic-secret 合成测试。"}}),
        )])
        .await;
        let e = synth(&f, json!({})).await.err().unwrap();
        assert_eq!(tag(&e), expected);
        if let AdapterError::RateLimited { retry_after_s, .. } = e {
            assert_eq!(retry_after_s, Some(7));
        }
    }
    let mut f = fixture(vec![reply(200, json!({}))]).await;
    f.task.abort();
    tokio::task::yield_now().await;
    assert_eq!(tag(&synth(&f, json!({})).await.err().unwrap()), "offline");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    f.url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    f.client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(25))
        .no_proxy()
        .build()
        .unwrap();
    let task = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    });
    assert_eq!(tag(&synth(&f, json!({})).await.err().unwrap()), "timeout");
    task.abort();
}
#[tokio::test]
async fn xai_voices_and_optional_custom() {
    let builtin = json!({"voices":[{"voice_id":"eve","name":"Eve","language":"en"}]});
    for status in [403, 404] {
        let f = fixture(vec![reply(200, builtin.clone()), reply(status, json!({}))]).await;
        let c = XaiAdapter
            .discover(&f.ctx())
            .await
            .unwrap_or_else(|_| panic!());
        assert_eq!(c.voices.len(), 1);
        assert_eq!(c.voices[0].language.as_deref(), Some("en"));
        assert_eq!(c.voices[0].model_key, "");
        assert!(c.warning.is_none());
    }
    let mut f = fixture(vec![
        reply(200, builtin.clone()),
        reply(
            200,
            json!({"voices":[{"voice_id":"clone-1","name":"一"}],"pagination_token":"a &?"}),
        ),
        reply(
            200,
            json!({"voices":[{"voice_id":"clone-2","name":"二"}],"pagination_token":null}),
        ),
    ])
    .await;
    let c = XaiAdapter
        .discover(&f.ctx())
        .await
        .unwrap_or_else(|_| panic!());
    assert_eq!(c.voices.len(), 3);
    assert!(matches!(c.voices[2].kind, VoiceKind::Cloned));
    f.rx.recv().await.unwrap();
    assert_eq!(f.rx.recv().await.unwrap().0, "/v1/custom-voices?limit=100");
    assert_eq!(
        f.rx.recv().await.unwrap().0,
        "/v1/custom-voices?limit=100&pagination_token=a+%26%3F"
    );
    let f = fixture(vec![
        reply(200, builtin.clone()),
        reply(200, json!({"voices":[],"pagination_token":"same"})),
    ])
    .await;
    assert!(matches!(
        XaiAdapter.discover(&f.ctx()).await,
        Err(AdapterError::BadResponse(_))
    ));
    for status in [403, 404, 503] {
        let f = fixture(vec![
            reply(200, builtin.clone()),
            reply(
                200,
                json!({"voices":[{"voice_id":"clone-1"}],"pagination_token":"next"}),
            ),
            reply(status, json!({})),
        ])
        .await;
        assert!(XaiAdapter.discover(&f.ctx()).await.is_err());
    }
    for status in [401, 429, 500] {
        let f = fixture(vec![reply(200, builtin.clone()), reply(status, json!({}))]).await;
        assert!(XaiAdapter.discover(&f.ctx()).await.is_err());
    }
    let f = fixture(vec![reply(200, json!({"voices":[]}))]).await;
    assert!(XaiAdapter.discover(&f.ctx()).await.is_err());
}

#[test]
fn xai_retry_after_seconds_and_http_dates() {
    use std::time::{Duration, UNIX_EPOCH};
    let now = UNIX_EPOCH + Duration::from_secs(784111777);
    // All three HTTP-date representations denote Sunday 6 Nov 1994 08:49:37 GMT.
    for date in [
        "Sun, 06 Nov 1994 08:49:37 GMT",
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
    ] {
        assert_eq!(retry_after(date, now - Duration::from_secs(90)), Some(90));
        assert_eq!(retry_after(date, now - Duration::from_millis(1)), Some(1));
        assert_eq!(retry_after(date, now), Some(0));
        assert_eq!(retry_after(date, now + Duration::from_secs(90)), Some(0));
        assert_eq!(
            retry_after(date, now - Duration::from_secs(7200)),
            Some(3600)
        );
    }
    for (value, expected) in [
        ("0", Some(0)),
        ("90", Some(90)),
        ("\t 0090 \t", Some(90)),
        ("3600", Some(3600)),
        ("3601", Some(3600)),
        ("999999999999999999999999999999", Some(3600)),
        ("", None),
        (" ", None),
        ("-1", None),
        ("+1", None),
        ("1.5", None),
        ("1e2", None),
        ("90, 100", None),
        ("Sun, 32 Nov 1994 08:49:37 GMT", None),
        ("invalid", None),
    ] {
        assert_eq!(retry_after(value, now), expected, "{value:?}");
    }
}
#[test]
fn xai_retry_after_leap_second_scheduling() {
    use chrono::{TimeZone, Utc};
    use std::time::{Duration, SystemTime};
    let now: SystemTime = Utc
        .with_ymd_and_hms(2016, 12, 31, 23, 59, 30)
        .unwrap()
        .into();
    for leap in [
        "Sat, 31 Dec 2016 23:59:60 GMT",
        "Saturday, 31-Dec-16 23:59:60 GMT",
        "Sat Dec 31 23:59:60 2016",
    ] {
        assert_eq!(retry_after(&leap.replace(":60", ":59"), now), Some(29));
        assert_eq!(retry_after(leap, now), Some(30), "{leap}");
        assert_eq!(retry_after(&leap.replace(":60", ":61"), now), None);
        assert_eq!(retry_after(leap, now + Duration::from_millis(1)), Some(30));
        assert_eq!(
            retry_after(leap, now - Duration::from_secs(7200)),
            Some(3600)
        );
        assert_eq!(retry_after(leap, now + Duration::from_secs(30)), Some(0));
        assert_eq!(retry_after(leap, now + Duration::from_secs(31)), Some(0));
        // Validate Saturday Dec 31 before conversion to Sunday Jan 1.
        assert_eq!(retry_after(&leap.replace("Sat", "Sun"), now), None);
        assert_eq!(retry_after(&leap.replace("31", "32"), now), None);
        assert_eq!(retry_after(&leap.replace("Dec", "Feb"), now), None);
        assert_eq!(retry_after(&leap.replace("23:", "24:"), now), None);
        assert_eq!(retry_after(&leap.replace(":59:", ":61:"), now), None);
    }
}
#[test]
fn xai_rfc850_calendar_window_and_strict_grammar() {
    use chrono::{TimeZone, Utc};
    use std::time::{Duration, SystemTime};
    let clock = |year, month, day, hour, minute, second| {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
            .unwrap()
    };
    let header = |date: chrono::DateTime<Utc>| date.format("%A, %d-%b-%y %H:%M:%S GMT").to_string();
    for year in [1969, 1970, 1999, 2000, 2069, 2070, 2099, 2100, 2399, 2400] {
        let date = clock(year, 1, 1, 0, 0, 0);
        let now = clock(year - 44, 11, 29, 12, 0, 0).into();
        assert_eq!(rfc850_date(&header(date), now), Some(date.into()));
        assert_eq!(retry_after(&header(date), now), Some(3600));
    }
    let now: SystemTime = clock(2026, 11, 29, 12, 34, 56).into();
    let cutoff = clock(2076, 11, 29, 12, 34, 56);
    for date in [cutoff - chrono::Duration::seconds(1), cutoff] {
        assert_eq!(rfc850_date(&header(date), now), Some(date.into()));
    }
    let past = clock(1976, 11, 29, 12, 34, 57);
    assert_eq!(rfc850_date(&header(past), now), Some(past.into()));
    assert_eq!(retry_after(&header(past), now), Some(0));
    // A weekday from the rejected future century cannot rescue the date.
    assert_eq!(
        rfc850_date(&header(cutoff + chrono::Duration::seconds(1)), now),
        None
    );
    assert_eq!(
        rfc850_date(&header(cutoff), now - Duration::from_nanos(1)),
        None
    );
    assert_eq!(
        rfc850_date(&header(cutoff), now + Duration::from_nanos(1)),
        Some(cutoff.into())
    );
    let leap = clock(2000, 2, 29, 0, 0, 0);
    assert_eq!(
        rfc850_date(&header(leap), clock(1950, 2, 28, 0, 0, 0).into()),
        None
    );
    assert_eq!(
        rfc850_date(&header(leap), clock(1950, 3, 1, 0, 0, 0).into()),
        Some(leap.into())
    );
    // The resolved year 2100 is not a leap year; 2000's valid date is irrelevant.
    assert_eq!(
        rfc850_date(&header(leap), clock(2099, 1, 1, 0, 0, 0).into()),
        None
    );
    let leap_now: SystemTime = clock(2024, 2, 29, 12, 0, 0).into();
    let feb = clock(2074, 2, 28, 12, 0, 0);
    assert_eq!(rfc850_date(&header(feb), leap_now), Some(feb.into()));
    let march = clock(1974, 3, 1, 0, 0, 0);
    assert_eq!(rfc850_date(&header(march), leap_now), Some(march.into()));
    let valid = "Wednesday, 01-Jan-70 00:00:00 GMT";
    assert_eq!(retry_after(valid, now), Some(3600));
    for invalid in [
        valid.replace("70 ", "70X"),
        valid.replace("70 ", "70\t"),
        valid.replace("70 ", "70"),
        valid.replace("70 ", "70  "),
        valid.replace(", ", ","),
        valid.replace(", ", ",\t"),
        valid.replace("Jan", "jan"),
        valid.replace("GMT", "gmt"),
        valid.replace("Wednesday", "Thursday"),
        valid.replace("01-Jan", "32-Jan"),
        valid.replace("00:00:00", "24:00:00"),
        valid.replace("00:00:00", "00:60:00"),
        valid.replace("00:00:00", "00:00:61"),
        valid.replace("70", "2070"),
        valid.replace("01", "1"),
        format!("{valid} trailing"),
    ] {
        assert_eq!(retry_after(&invalid, now), None, "{invalid:?}");
    }
}
#[tokio::test]
async fn xai_secret_not_in_errors() {
    for status in [400, 401, 403, 404, 422, 429, 500, 200] {
        let f = fixture(vec![reply(
            status,
            json!({"error":{"message":"synthetic-secret 合成测试。"}}),
        )])
        .await;
        let e = synth(&f, json!({})).await.err().unwrap();
        assert!(!e.safe_message().contains("synthetic-secret"));
        match e {
            AdapterError::Auth(s)
            | AdapterError::InvalidRequest(s)
            | AdapterError::Unavailable(s)
            | AdapterError::BadResponse(s) => assert!(s.is_empty()),
            AdapterError::RateLimited { message, .. } => assert!(message.is_empty()),
            _ => panic!(),
        }
    }
}

#[tokio::test]
async fn xai_catalog_bounds_and_malformed_pagination() {
    let builtin = json!({"voices":[{"voice_id":"eve"}]});
    for page in [
        json!({"voices":[],"pagination_token":42}),
        json!({"voices":[],"pagination_token":"x".repeat(4097)}),
        json!({"voices":[{}]}),
        json!({"voices":vec![json!({"voice_id":"x"});10000]}),
    ] {
        let f = fixture(vec![reply(200, builtin.clone()), reply(200, page)]).await;
        assert!(matches!(
            XaiAdapter.discover(&f.ctx()).await,
            Err(AdapterError::BadResponse(_))
        ));
    }
    let mut replies = vec![reply(200, builtin)];
    replies.extend(
        (0..101).map(|i| reply(200, json!({"voices":[],"pagination_token":i.to_string()}))),
    );
    let f = fixture(replies).await;
    assert!(matches!(
        XaiAdapter.discover(&f.ctx()).await,
        Err(AdapterError::BadResponse(_))
    ));
    for raw in [b"not json".to_vec(), vec![b' '; 2 * 1024 * 1024 + 1]] {
        let f = fixture(vec![(200, "application/json", raw)]).await;
        assert!(matches!(
            XaiAdapter.health(&f.ctx()).await,
            Err(AdapterError::BadResponse(_))
        ));
    }
}
