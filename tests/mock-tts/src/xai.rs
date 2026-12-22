use super::*;
use axum::{
    extract::{Query, State as Extract},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
fn error(status: StatusCode) -> Response {
    (status, Json(json!({"error":{"message":"synthetic error"}}))).into_response()
}
async fn begin(s: &State, h: &HeaderMap, body: &Value, path: &str) -> Result<f64, Response> {
    let (delay, failure, seconds, offline) = {
        let mut data = s.data.lock().await;
        let count = body["text"].as_str().unwrap_or("").chars().count();
        // Observations contain shape/counts only, never text, keys or raw payloads.
        data.requests.push_back(json!({"target":"xai","path":path,"authorization_present":h.contains_key("authorization"),"char_count":count,
            "language_present":body.get("language").is_some(),"model_present":body.get("model").is_some(),"timestamps_present":body.get("with_timestamps").is_some()}));
        while data.requests.len() > 100 {
            data.requests.pop_front();
        }
        let t = data.targets.entry("xai".into()).or_default();
        let failure = t.failures.front_mut().map(|(kind, n)| {
            *n -= 1;
            kind.clone()
        });
        if t.failures.front().is_some_and(|(_, n)| *n == 0) {
            t.failures.pop_front();
        }
        (
            t.latency_ms,
            failure,
            t.seconds_per_char.unwrap_or(0.05),
            t.offline,
        )
    };
    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    if offline {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE));
    }
    if h.get("authorization").and_then(|v| v.to_str().ok())
        != Some(format!("Bearer {}", s.key).as_str())
    {
        return Err(error(StatusCode::UNAUTHORIZED));
    }
    if let Some(f) = failure {
        return Err(match f.as_str() {
            "http_429" | "biz_1002" => (
                StatusCode::TOO_MANY_REQUESTS,
                [("retry-after", "1")],
                Json(json!({})),
            )
                .into_response(),
            "auth" => error(StatusCode::UNAUTHORIZED),
            "bad_audio" => (StatusCode::OK, Json(json!({}))).into_response(),
            _ => error(StatusCode::INTERNAL_SERVER_ERROR),
        });
    }
    Ok(seconds)
}
pub async fn voices(Extract(s): Extract<State>, h: HeaderMap) -> Response {
    if let Err(e) = begin(&s, &h, &json!({}), "/v1/tts/voices").await {
        return e;
    }
    Json(json!({"voices":[{"voice_id":"eve","name":"Eve","language":"en"},{"voice_id":"ara","name":"Ara","language":"zh"},
        {"voice_id":"rex","name":"Rex","language":"en"},{"voice_id":"sal","name":"Sal","language":"en"},{"voice_id":"demo","name":"Demo","language":"en"}]})).into_response()
}
pub async fn custom(
    Extract(s): Extract<State>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(e) = begin(&s, &h, &json!({}), "/v1/custom-voices").await {
        return e;
    }
    if std::env::var("MOCK_XAI_CUSTOM").as_deref() != Ok("1") {
        return error(StatusCode::FORBIDDEN);
    }
    if q.get("limit").map(String::as_str) != Some("100") {
        return error(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Json(if q.contains_key("pagination_token"){json!({"voices":[],"pagination_token":null})}else{json!({"voices":[{"voice_id":"synthetic-clone","name":"合成克隆声音","language":"en"}],"pagination_token":"synthetic-page-2"})}).into_response()
}
pub async fn synthesize(
    Extract(s): Extract<State>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let seconds = match begin(&s, &h, &body, "/v1/tts").await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(text) = body["text"].as_str() else {
        return error(StatusCode::UNPROCESSABLE_ENTITY);
    };
    if text.chars().count() > 15000 || text.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST);
    }
    if !body["language"].as_str().is_some_and(|v| {
        [
            "auto", "zh", "en", "ja", "ko", "fr", "de", "es-ES", "es-MX", "pt-BR", "ru", "it",
            "ar-SA", "hi", "id", "tr", "vi",
        ]
        .contains(&v)
    }) || !body["speed"]
        .as_f64()
        .is_some_and(|v| (0.7..=1.5).contains(&v))
        || !body["text_normalization"].is_boolean()
        || body["output_format"] != json!({"codec":"mp3","sample_rate":24000,"bit_rate":128000})
        || body.get("model").is_some()
        || body.get("with_timestamps").is_some()
        || body["voice_id"].as_str().is_none_or(|v| v.is_empty())
    {
        return error(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let duration = (text.chars().count() as f64 * seconds).clamp(0.1, 600.0);
    let Ok(_permit) = s.tones.acquire().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    };
    match tone::mp3_at_rate(body["voice_id"].as_str().unwrap(), duration, 24000).await {
        Some(mp3) => ([("content-type", "audio/mpeg")], mp3).into_response(),
        None => error(StatusCode::INTERNAL_SERVER_ERROR),
    }
}
