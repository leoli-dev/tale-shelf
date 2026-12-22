use super::*;
use axum::{
    extract::{Query, State as Extract},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    kind: String,
    times: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    target: String,
    offline: Option<bool>,
    latency_ms: Option<u64>,
    fail_next: Option<Vec<Failure>>,
    seconds_per_char: Option<f64>,
    text: Option<String>,
}
pub async fn update(Extract(s): Extract<State>, Json(v): Json<Update>) -> StatusCode {
    if !["minimax", "xai", "voicestudio", "stt"].contains(&v.target.as_str())
        || v.latency_ms.is_some_and(|v| v > 300_000)
        || v.seconds_per_char
            .is_some_and(|v| !v.is_finite() || v <= 0.0 || v > 0.1)
        || v.text
            .as_ref()
            .is_some_and(|t| t.chars().count() > 4000 || t.chars().any(char::is_control))
        || v.fail_next.as_ref().is_some_and(|a| {
            a.len() > 100
                || a.iter().any(|f| {
                    f.times == 0
                        || f.times > 100
                        || ![
                            "http_429",
                            "http_500",
                            "auth",
                            "bad_audio",
                            "biz_1002",
                            "licence_required",
                            "voice_not_found",
                        ]
                        .contains(&f.kind.as_str())
                })
        })
    {
        return StatusCode::UNPROCESSABLE_ENTITY;
    }
    let mut data = s.data.lock().await;
    let t = data.targets.entry(v.target).or_default();
    if let Some(v) = v.offline {
        t.offline = v;
    }
    if let Some(v) = v.latency_ms {
        t.latency_ms = v;
    }
    if let Some(v) = v.seconds_per_char {
        t.seconds_per_char = Some(v);
    }
    if let Some(v) = v.text {
        t.text = v;
    }
    if let Some(v) = v.fail_next {
        t.failures = v.into_iter().map(|f| (f.kind, f.times)).collect();
    }
    StatusCode::NO_CONTENT
}
pub async fn requests(
    Extract(s): Extract<State>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<Value> {
    let data = s.data.lock().await;
    Json(
        serde_json::json!({"items":data.requests.iter().filter(|v|q.get("target").is_none_or(|t|v["target"]==*t)).collect::<Vec<_>>()}),
    )
}
pub async fn reset(Extract(s): Extract<State>) -> StatusCode {
    *s.data.lock().await = Data::default();
    StatusCode::NO_CONTENT
}
