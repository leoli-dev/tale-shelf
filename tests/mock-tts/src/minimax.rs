use super::*;
use axum::{
    extract::State as Extract,
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::json;
type Reply = (StatusCode, Json<Value>);
fn business(code: i64) -> Reply {
    (
        StatusCode::OK,
        Json(json!({"base_resp":{"status_code":code,"status_msg":"synthetic error"}})),
    )
}
/// 此处与 MiniMax 适配器的 VOICE_NOT_FOUND_STATUS 保持一致。
pub const VOICE_NOT_FOUND: i64 = 2054;
/// 记录一次观测，应用延迟、离线或失败设置，并检查 Bearer 密钥。记录只含结构和数量，
/// 不保留原始请求体。
async fn observe(s: &State, h: &HeaderMap, record: Value) -> Result<f64, Reply> {
    let (delay, failure, seconds, offline) = {
        let mut d = s.data.lock().await;
        d.requests.push_back(record);
        while d.requests.len() > 100 {
            d.requests.pop_front();
        }
        let t = d.targets.entry("minimax".into()).or_default();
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
    // Close any reused HTTP/1 connection too: listener handles fresh connections.
    if offline {
        return Err((StatusCode::SERVICE_UNAVAILABLE, Json(json!({}))));
    }
    if h.get("authorization").and_then(|h| h.to_str().ok())
        != Some(format!("Bearer {}", s.key).as_str())
    {
        return Err(business(1004));
    }
    if let Some(f) = failure {
        return Err(match f.as_str() {
            "http_429" => (StatusCode::TOO_MANY_REQUESTS, Json(json!({}))),
            "http_500" => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({}))),
            "auth" => business(1004),
            "biz_1002" => business(1002),
            "voice_not_found" => business(VOICE_NOT_FOUND),
            "bad_audio" => (
                StatusCode::OK,
                Json(json!({"base_resp":{"status_code":0},"data":{"audio":"not-hex"}})),
            ),
            _ => business(1000),
        });
    }
    Ok(seconds)
}
async fn begin(s: &State, h: &HeaderMap, body: &Value, path: &str) -> Result<f64, Reply> {
    let text = body["text"].as_str().unwrap_or("");
    observe(
        s,
        h,
        json!({"target":"minimax","path":path,"authorization_present":h.contains_key("authorization"),
            "text":text.chars().take(50).collect::<String>(),"char_count":text.chars().count(),"model":body["model"],"voice_id":body["voice_setting"]["voice_id"],"voice_type":body["voice_type"]}),
    )
    .await
}
/// 按容器内解析规则读取 RIFF WAVE 的整数毫秒时长。上传 MP3 时不报告时长。
fn wav_duration_ms(bytes: &[u8]) -> Option<i64> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate = 0u32;
    let mut data: Option<usize> = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let kind = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
        let body = offset + 8;
        if kind == b"fmt " && size >= 12 && body + 12 <= bytes.len() {
            byte_rate = u32::from_le_bytes(bytes[body + 8..body + 12].try_into().ok()?);
        } else if kind == b"data" {
            data = Some(size.min(bytes.len().saturating_sub(body)));
            break;
        }
        offset = body.saturating_add(size).saturating_add(size % 2);
    }
    let data = data?;
    if byte_rate == 0 {
        return None;
    }
    Some((((data as i64) * 1000) + (byte_rate as i64 / 2)) / byte_rate as i64)
}
/// MiniMax 的 `voice_id` 至少为 8 个字符，且以字母开头。
fn voice_id_ok(voice_id: &str) -> bool {
    let mut chars = voice_id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && voice_id.len() >= 8
        && voice_id.len() <= 64
        && voice_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}
pub async fn voices(Extract(s): Extract<State>, h: HeaderMap, Json(body): Json<Value>) -> Reply {
    if let Err(e) = begin(&s, &h, &body, "/v1/get_voice").await {
        return e;
    }
    // Registered `ts_ref_` clones are served back like any platform clone so
    // the consumer's public-catalog filter is exercised end to end.
    let cloning: Vec<Value> = if body["voice_type"] == "system" {
        Vec::new()
    } else {
        let mut rows = vec![json!({"voice_id":"my-clone-01","description":[]})];
        rows.extend(
            s.data
                .lock()
                .await
                .cloned_voices
                .iter()
                .map(|id| json!({"voice_id":id,"description":[]})),
        );
        rows
    };
    (
        StatusCode::OK,
        Json(
            json!({"base_resp":{"status_code":0,"status_msg":"success"},"system_voice":[
        {"voice_id":"Calm_Woman","voice_name":"平静女声","description":["平静的合成测试声音"]},
        {"voice_id":"Deep_Voice_Man","voice_name":"低沉男声","description":["低沉的合成测试声音"]},
        {"voice_id":"旁白_温柔","voice_name":"温柔旁白","description":["旁白合成测试声音"]}],
        "voice_cloning":cloning,"voice_generation":[]}),
        ),
    )
}
/// `POST /v1/files/upload` 按 MiniMax 规则校验克隆素材，WAV 须为 10 至 300 秒。
/// 记录仅包含用途、大小和时长。
pub async fn upload(
    Extract(s): Extract<State>,
    h: HeaderMap,
    mut mp: axum::extract::multipart::Multipart,
) -> Reply {
    let mut purpose = String::new();
    let mut audio: Vec<u8> = Vec::new();
    let mut malformed = false;
    loop {
        let mut field = match mp.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(_) => {
                malformed = true;
                break;
            }
        };
        match field.name() {
            Some("purpose") => purpose = field.text().await.unwrap_or_default(),
            Some("file") => {
                while let Ok(Some(chunk)) = field.chunk().await {
                    audio.extend_from_slice(&chunk);
                    if audio.len() > 24 * 1024 * 1024 {
                        malformed = true;
                        break;
                    }
                }
            }
            _ => {
                let _ = field.text().await;
            }
        }
    }
    if malformed {
        return (StatusCode::BAD_REQUEST, Json(json!({})));
    }
    let duration_ms = wav_duration_ms(&audio);
    if let Err(e) = observe(
        &s,
        &h,
        json!({"target":"minimax","path":"/v1/files/upload","authorization_present":h.contains_key("authorization"),
            "purpose":purpose,"byte_len":audio.len(),"duration_ms":duration_ms}),
    )
    .await
    {
        return e;
    }
    if purpose != "voice_clone" || audio.is_empty() {
        return business(2013);
    }
    // The provider rejects clone sources outside 10 s–5 min; TaleShelf enforces
    // the same gate at enqueue and before upload, so a short WAV reaching here
    // means a bypassed client and must fail like the real service does.
    if let Some(d) = duration_ms {
        if !(10_000..=300_000).contains(&d) {
            return business(2013);
        }
    }
    // Real MiniMax returns `file_id` as a JSON integer.
    let file_id = {
        let mut d = s.data.lock().await;
        d.minimax_uploads += 1;
        472337450717440u64 + d.minimax_uploads as u64
    };
    (
        StatusCode::OK,
        Json(
            json!({"base_resp":{"status_code":0,"status_msg":"success"},"file":{"file_id":file_id}}),
        ),
    )
}
/// `POST /v1/voice_clone` 为已上传文件注册自定义 `voice_id`。
pub async fn clone_voice(
    Extract(s): Extract<State>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Reply {
    let voice_id = body["voice_id"].as_str().unwrap_or("");
    if let Err(e) = observe(
        &s,
        &h,
        json!({"target":"minimax","path":"/v1/voice_clone","authorization_present":h.contains_key("authorization"),
            "voice_id_valid":voice_id_ok(voice_id),"voice_id_clone_prefix":voice_id.starts_with("ts_ref_"),
            "file_id_integer":body["file_id"].is_number()}),
    )
    .await
    {
        return e;
    }
    // The real voice_clone schema is int64: a non-integer file_id is a
    // protocol error, exactly like the measured service.
    if !body["file_id"].is_number() || !voice_id_ok(voice_id) {
        return business(2013);
    }
    let mut d = s.data.lock().await;
    if !d.cloned_voices.iter().any(|v| v == voice_id) {
        d.cloned_voices.push(voice_id.to_owned());
    }
    (
        StatusCode::OK,
        Json(json!({"base_resp":{"status_code":0,"status_msg":"success"}})),
    )
}
pub async fn synthesize(
    Extract(s): Extract<State>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Reply {
    let seconds = match begin(&s, &h, &body, "/v1/t2a_v2").await {
        Ok(s) => s,
        Err(e) => return e,
    };
    let Some(text) = body["text"].as_str() else {
        return business(2013);
    };
    if text.chars().count() > 10000
        || text.trim().is_empty()
        || body["stream"] != false
        || body["output_format"] != "hex"
    {
        return business(2013);
    }
    let duration = (text.chars().count() as f64 * seconds).max(1.0);
    let Ok(_permit) = s.tones.acquire().await else {
        return business(1000);
    };
    let Some(mp3) = tone::mp3(
        body["voice_setting"]["voice_id"].as_str().unwrap_or(""),
        duration,
    )
    .await
    else {
        return business(1000);
    };
    let hex = mp3.iter().map(|b| format!("{b:02x}")).collect::<String>();
    (
        StatusCode::OK,
        Json(
            json!({"data":{"audio":hex,"status":2},"extra_info":{"audio_length":(duration*1000.0).round() as u64},"base_resp":{"status_code":0,"status_msg":"success"}}),
        ),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn wav(rate: u32, seconds: f64) -> Vec<u8> {
        let samples = (rate as f64 * seconds) as usize;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + samples * 2) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&((samples * 2) as u32).to_le_bytes());
        out.extend_from_slice(&vec![0u8; samples * 2]);
        out
    }
    #[test]
    fn wav_durations_drive_the_clone_gate() {
        assert_eq!(wav_duration_ms(&wav(24000, 6.4)), Some(6400));
        assert_eq!(wav_duration_ms(&wav(24000, 10.0)), Some(10_000));
        assert_eq!(wav_duration_ms(b"ID3synthetic mp3"), None);
        assert_eq!(wav_duration_ms(b"not a wav"), None);
    }
    #[test]
    fn clone_voice_ids_follow_the_provider_naming_rule() {
        assert!(voice_id_ok("ts_ref_0123456789abcdef"));
        assert!(voice_id_ok("Abcdef12"));
        assert!(!voice_id_ok("1ts_ref_0123456789"));
        assert!(!voice_id_ok("short"));
        assert!(!voice_id_ok("ts ref with space"));
        assert!(!voice_id_ok(""));
    }
}
