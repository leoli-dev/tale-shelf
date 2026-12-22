//! 仅模拟转写，不保留音频或鉴权信息。
use super::*;
use axum::{
    extract::{Multipart, State as Extract},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::json;
pub async fn transcribe(
    Extract(s): Extract<State>,
    h: HeaderMap,
    mut parts: Multipart,
) -> (StatusCode, Json<Value>) {
    let mut model = String::new();
    let mut language = String::new();
    let mut bytes = 0;
    let mut valid = false;
    let mut duration = 1.;
    let mut format = String::new();
    let mut word_timestamps = String::new();
    let mut granularity = String::new();
    let mut sample = false;
    while let Ok(Some(field)) = parts.next_field().await {
        let name = field.name().unwrap_or("").to_owned();
        if name == "file" {
            sample = field.file_name() == Some("probe.wav");
            let Ok(wav) = field.bytes().await else {
                return (StatusCode::BAD_REQUEST, Json(json!({})));
            };
            bytes = wav.len();
            valid = wav.len() >= 44
                && &wav[..4] == b"RIFF"
                && &wav[8..12] == b"WAVE"
                && wav[22..24] == [1, 0]
                && wav[24..28] == 16000u32.to_le_bytes()
                && wav[34..36] == [16, 0];
            let mut cursor = 12;
            while cursor + 8 <= wav.len() {
                let name = &wav[cursor..cursor + 4];
                let size =
                    u32::from_le_bytes(wav[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
                cursor += 8;
                if name == b"data" {
                    let count = if size == u32::MAX as usize {
                        wav.len() - cursor
                    } else {
                        size
                    };
                    valid &= count > 0 && cursor + count <= wav.len() && count % 2 == 0;
                    duration = count as f64 / 32000.;
                    break;
                }
                cursor = cursor.saturating_add(size + size % 2);
            }
        } else {
            let text = field.text().await.unwrap_or_default();
            match name.as_str() {
                "model" => model = text,
                "language" => language = text,
                "response_format" => format = text,
                "word_timestamps" => word_timestamps = text,
                "timestamp_granularities[]" => granularity = text,
                _ => {}
            }
        }
    }
    let (delay, offline, failure, first, injected) = {
        let mut d = s.data.lock().await;
        d.requests.push_back(json!({"target":"stt","model":model,"language":language,"sample":sample,"wav_bytes":bytes,"wav_valid":valid,"duration_s":duration,"authorization_present":h.contains_key("authorization"),"response_format":format,"word_timestamps":word_timestamps,"granularity":granularity}));
        while d.requests.len() > 100 {
            d.requests.pop_front();
        }
        let first = d
            .requests
            .iter()
            .filter(|r| r["target"] == "stt" && r["model"] == model)
            .count()
            == 1;
        let t = d.targets.entry("stt".into()).or_default();
        let failure = t.failures.front_mut().map(|(f, n)| {
            *n -= 1;
            f.clone()
        });
        if t.failures.front().is_some_and(|(_, n)| *n == 0) {
            t.failures.pop_front();
        }
        (t.latency_ms, t.offline, failure, first, t.text.clone())
    };
    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    if offline {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
    }
    if failure.as_deref() == Some("auth")
        || model != "keyless"
            && h.get("authorization").and_then(|v| v.to_str().ok())
                != Some(format!("Bearer {}", s.key).as_str())
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"private":"never expose upstream details"})),
        );
    }
    if !valid || format != "verbose_json" || word_timestamps != "true" || granularity != "word" {
        return (StatusCode::BAD_REQUEST, Json(json!({})));
    }
    if model == "timeout-408" {
        return (StatusCode::REQUEST_TIMEOUT, Json(json!({})));
    }
    if model == "timeout-504" {
        return (StatusCode::GATEWAY_TIMEOUT, Json(json!({})));
    }
    if model == "invalid" || failure.as_deref() == Some("bad_audio") {
        return (
            StatusCode::OK,
            Json(json!({"invalid":"synthetic malformed response"})),
        );
    }
    if model == "silent" || model == "silence-first" && first {
        return (StatusCode::OK, Json(json!({"text":"","segments":[]})));
    }
    // Cohere Transcribe 2 reports a silent window as HTTP 200 with a
    // non-empty segments array whose text is blank and whose word list is
    // empty. `empty-segment-first` reproduces the production failure where
    // only one window of a multi-window job answers with that shape.
    if model == "empty-segment" || model == "empty-segment-first" && first {
        return (
            StatusCode::OK,
            Json(json!({"text":"","segments":[{"start":0.,"end":duration,"text":"","words":[]}]})),
        );
    }
    let text = if model == "unrelated" {
        "unrelated zzzz"
    } else if model == "punctuation" {
        "。。。"
    } else if sample {
        "北京今天的天气很好，我们一起出去走走。"
    } else if !injected.is_empty() {
        &injected
    } else {
        "合成正文"
    };
    let count = text.chars().count();
    let words:Vec<_>=text.chars().enumerate().map(|(i,c)|json!({"word":c.to_string(),"text":c.to_string(),"start":duration*i as f64/count as f64,"end":duration*(i+1) as f64/count as f64})).collect();
    let body = if model == "openai" {
        json!({"words":words})
    } else if model == "segments" {
        json!({"segments":[{"text":text,"start":0.,"end":duration}]})
    } else {
        json!({"segments":[{"words":words}]})
    };
    (StatusCode::OK, Json(body))
}
