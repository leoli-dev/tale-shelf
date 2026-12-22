use super::*;
use axum::{
    extract::State as Extract,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
const ENGINES: [&str; 10] = [
    "omnivoice",
    "qwen3-tts",
    "moss-tts-nano",
    "indextts2",
    "cosyvoice",
    "voxcpm2",
    "kittentts",
    "omnivoice-subprocess",
    "mlx-audio",
    "future-engine",
];
const ALIASES: [&str; 13] = [
    "alloy", "ash", "ballad", "coral", "echo", "fable", "onyx", "nova", "sage", "shimmer", "verse",
    "marin", "cedar",
];
fn error(status: StatusCode, code: &str) -> Response {
    (
        status,
        Json(json!({"detail":{"code":code,"message":"synthetic error"}})),
    )
        .into_response()
}
async fn begin(s: &State, h: &HeaderMap, path: &str, body: &Value) -> Result<f64, Response> {
    let (delay, failure, seconds, offline, switch) = {
        let mut data = s.data.lock().await;
        data.requests.push_back(json!({"target":"voicestudio","path":path,"authorization_present":h.contains_key("authorization"),"pin_present":h.contains_key("x-omnivoice-pin"),"char_count":body["input"].as_str().unwrap_or("").chars().count(),"model":body["model"].as_str().filter(|v|ENGINES.contains(v)),"voice":body["voice"].as_str().filter(|v|!v.is_empty()&&v.len()<=200),"at_ms":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64}));
        if body["model"] == "omnivoice" {
            for key in ["num_step", "seed"] {
                if let Some(n) = body[key].as_u64() {
                    data.requests.back_mut().unwrap()[key] = json!(n);
                }
            }
        }
        while data.requests.len() > 100 {
            data.requests.pop_front();
        }
        let t = data.targets.entry("voicestudio".into()).or_default();
        let failure = if path == "/v1/audio/speech" {
            let f = t.failures.front_mut().map(|(kind, n)| {
                *n -= 1;
                kind.clone()
            });
            if t.failures.front().is_some_and(|(_, n)| *n == 0) {
                t.failures.pop_front();
            }
            f
        } else {
            None
        };
        let switch = if let Some(model) = body["model"].as_str() {
            let changed = t.last_model.as_deref().is_some_and(|m| m != model);
            t.last_model = Some(model.into());
            changed
        } else {
            false
        };
        (
            t.latency_ms,
            failure,
            t.seconds_per_char.unwrap_or(0.05),
            t.offline,
            switch,
        )
    };
    tokio::time::sleep(std::time::Duration::from_millis(
        delay + if switch { 2000 } else { 0 },
    ))
    .await;
    if offline {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "offline"));
    }
    let open = path == "/health" && std::env::var("MOCK_HEALTH_OPEN").as_deref() == Ok("1");
    if !open
        && !s.key.is_empty()
        && h.get("authorization").and_then(|v| v.to_str().ok())
            != Some(format!("Bearer {}", s.key).as_str())
        && h.get("x-omnivoice-pin").and_then(|v| v.to_str().ok()) != Some(s.key.as_str())
    {
        return Err(error(StatusCode::UNAUTHORIZED, "auth"));
    }
    if let Some(f) = failure {
        return Err(match f.as_str() {
            "http_429" | "biz_1002" => (
                StatusCode::TOO_MANY_REQUESTS,
                [("retry-after", "1")],
                Json(json!({})),
            )
                .into_response(),
            "auth" => error(StatusCode::UNAUTHORIZED, "auth"),
            "licence_required" => error(StatusCode::FORBIDDEN, "model_licence_required"),
            "voice_not_found" => error(StatusCode::NOT_FOUND, "voice_not_found"),
            "bad_audio" => (StatusCode::OK, Json(json!({}))).into_response(),
            _ => error(StatusCode::INTERNAL_SERVER_ERROR, "unavailable"),
        });
    }
    Ok(seconds)
}
pub async fn health(Extract(s): Extract<State>, h: HeaderMap) -> Response {
    if let Err(e) = begin(&s, &h, "/health", &json!({})).await {
        return e;
    }
    Json(json!({"status":"ok"})).into_response()
}
pub async fn discovery(Extract(s): Extract<State>, h: HeaderMap) -> Response {
    if let Err(e) = begin(&s, &h, "/.well-known/voicestudio-speech", &json!({})).await {
        return e;
    }
    Json(json!({"models":"/v1/models","voices":"/v1/audio/voices","speech":"/v1/audio/speech"}))
        .into_response()
}
pub async fn models(Extract(s): Extract<State>, h: HeaderMap) -> Response {
    if let Err(e) = begin(&s, &h, "/v1/models", &json!({})).await {
        return e;
    }
    let data:Vec<Value>=["tts-1","tts-1-hd","gpt-4o-mini-tts"].into_iter().map(|id|json!({"id":id,"object":"model","voicestudio":{"kind":"tts","alias_for_active_engine":true}})).chain(ENGINES.into_iter().map(|id|json!({"id":id,"object":"model","voicestudio":{"kind":"tts","alias_for_active_engine":false}}))).collect();
    Json(json!({"object":"list","data":data})).into_response()
}
pub async fn voices(Extract(s): Extract<State>, h: HeaderMap) -> Response {
    if let Err(e) = begin(&s, &h, "/v1/audio/voices", &json!({})).await {
        return e;
    }
    let mut voices: Vec<Value> = ALIASES
        .into_iter()
        .map(|id| json!({"voice_id":id,"name":id,"type":"openai_alias","language":"en"}))
        .collect();
    voices.extend(
        [
            ("demo0001", "合成档案"),
            ("synthetic-narrator", "旁白-温柔女声"),
            ("synthetic-storyteller", "说书-男声"),
        ]
        .map(|(id, name)| json!({"voice_id":id,"name":name,"type":"profile","language":"zh"})),
    );
    // Profiles created through POST /profiles plus two static `ts_ref_` decoys
    // (one per filter dimension) prove the consumer-side catalog isolation.
    // The stored profile keeps the real PC shape (top-level `id`); the voices
    // list exposes the same value as `voice_id`, exactly like the real host.
    for profile in s.data.lock().await.vs_profiles.clone() {
        voices.push(json!({
            "voice_id": profile["id"],
            // The operator renamed the clone after re-registration.
            "name": if profile["id"] == "vs-mock-profile-2" { json!("合成改名") } else { profile["name"].clone() },
            "type": "profile",
            "language": profile["language"],
            // Synthetic capability learned on refresh, absent at creation.
            "engines": ["omnivoice"],
        }));
    }
    voices.push(json!({"voice_id":"ts_ref_0123456789abcdef","name":"ts_ref_0123456789abcdef","type":"profile","language":"zh"}));
    voices.push(json!({"voice_id":"profile-decoy","name":"ts_ref_fedcba9876543210","type":"profile","language":"zh"}));
    Json(json!({"voices":voices})).into_response()
}
pub async fn synthesize(
    Extract(s): Extract<State>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let seconds = match begin(&s, &h, "/v1/audio/speech", &body).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(text) = body["input"].as_str() else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "input");
    };
    if text.trim().is_empty() || text.chars().count() > 4096 {
        return error(StatusCode::BAD_REQUEST, "input");
    }
    if !body["model"].as_str().is_some_and(|m| ENGINES.contains(&m)) {
        return error(StatusCode::BAD_REQUEST, "model_not_found");
    }
    let metadata_only = body["model"] == "moss-tts-nano"
        && body.get("language").is_none()
        && body.get("speed").is_none();
    if body["response_format"] != "mp3"
        || body["voice"].as_str().is_none_or(|s| s.is_empty())
        || !metadata_only
            && !body["speed"]
                .as_f64()
                .is_some_and(|n| (0.5..=2.0).contains(&n))
        || !metadata_only
            && !body["language"].as_str().is_some_and(|lang| {
                matches!(lang, "zh" | "en" | "ja" | "ko")
                    || (body["model"] == "qwen3-tts"
                        && matches!(lang, "de" | "fr" | "es" | "it" | "pt" | "ru"))
            })
        || [("num_step", 1..=128), ("seed", 0..=2147483647)]
            .iter()
            .any(|(key, range)| {
                body.get(*key).is_some_and(|v| {
                    body["model"] != "omnivoice" || !v.as_u64().is_some_and(|n| range.contains(&n))
                })
            })
        || ["duration", "num_steps", "guidance_scale", "instruct"]
            .iter()
            .any(|key| body.get(key).is_some())
        || body
            .get("instructions")
            .is_some_and(|v| v.as_str().is_none_or(|s| s.chars().count() > 500))
    {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "parameters");
    }
    let Ok(_permit) = s.tones.acquire().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "busy");
    };
    match tone::mp3(
        body["voice"].as_str().unwrap(),
        (text.chars().count() as f64 * seconds).clamp(0.1, 600.0),
    )
    .await
    {
        Some(mp3) => ([("content-type", "audio/mpeg")], mp3).into_response(),
        None => error(StatusCode::INTERNAL_SERVER_ERROR, "audio"),
    }
}

/// 参考声音配置的语言包含粤语，与合成支持的语言单独判断。
fn language_known(language: &str) -> bool {
    ["zh", "yue", "en", "ja", "ko"].contains(&language)
}
/// 独立判断已解析的 `POST /profiles` 表单，便于在没有 HTTP 服务时测试接口规则。
/// 实际服务只接受 `ref_audio` 和 `ref_text`，
/// 使用旧字段 `file` 或 `reference_text` 应返回 422。
enum ProfileForm {
    Legacy,
    Malformed,
    Valid {
        name: String,
        language: String,
        ref_text: String,
    },
}
fn profile_form(
    name: &str,
    language: &str,
    ref_text: &str,
    audio_len: usize,
    legacy_field: bool,
    malformed: bool,
) -> ProfileForm {
    if legacy_field {
        return ProfileForm::Legacy;
    }
    if malformed || audio_len == 0 {
        return ProfileForm::Malformed;
    }
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 80 || language.chars().count() > 8 {
        return ProfileForm::Malformed;
    }
    ProfileForm::Valid {
        name: trimmed.to_owned(),
        language: language.to_owned(),
        ref_text: ref_text.to_owned(),
    }
}
/// `POST /profiles` 按实际接口约定按需注册克隆配置。后台任务以固定规则生成 `ts_ref_` 名称，
/// 用 `ref_audio` 上传规范化 WAV，始终附带 `ref_text`，无逐字稿时传空字符串。
/// 模拟服务返回完整配置对象，顶层 `id` 同时作为声音列表中的 `voice_id`。
/// 使用旧字段 `file` 或 `reference_text` 时返回 422。
pub async fn create_profile(
    Extract(s): Extract<State>,
    h: HeaderMap,
    mut mp: axum::extract::multipart::Multipart,
) -> Response {
    let mut name = String::new();
    let mut language = String::new();
    let mut ref_text = String::new();
    let mut ref_text_present = false;
    let mut audio: Vec<u8> = Vec::new();
    let mut legacy_field = false;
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
            Some("name") => name = field.text().await.unwrap_or_default(),
            Some("language") => language = field.text().await.unwrap_or_default(),
            Some("ref_text") => {
                ref_text_present = true;
                ref_text = field.text().await.unwrap_or_default()
            }
            Some("ref_audio") => {
                while let Ok(Some(chunk)) = field.chunk().await {
                    audio.extend_from_slice(&chunk);
                    if audio.len() > 24 * 1024 * 1024 {
                        malformed = true;
                        break;
                    }
                }
            }
            // Legacy contract: rejected like the real PC host.
            Some("file") | Some("reference_text") => legacy_field = true,
            _ => {
                let _ = field.text().await;
            }
        }
    }
    let form = profile_form(
        &name,
        &language,
        &ref_text,
        audio.len(),
        legacy_field,
        malformed,
    );
    {
        let mut d = s.data.lock().await;
        d.requests.push_back(json!({"target":"voicestudio","path":"/profiles","authorization_present":h.contains_key("authorization"),"pin_present":h.contains_key("x-omnivoice-pin"),"name_clone_prefix":name.starts_with("ts_ref_"),"name_len":name.chars().count(),"language_present":language_known(&language),"ref_text_present":ref_text_present,"ref_text_len":ref_text.chars().count(),"legacy_field":legacy_field,"byte_len":audio.len(),"at_ms":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64}));
        while d.requests.len() > 100 {
            d.requests.pop_front();
        }
    }
    // Auth keeps precedence over the contract check, mirroring the real host
    // (anonymous creation answers 401 even with legacy field names).
    if !s.key.is_empty()
        && h.get("authorization").and_then(|v| v.to_str().ok())
            != Some(format!("Bearer {}", s.key).as_str())
        && h.get("x-omnivoice-pin").and_then(|v| v.to_str().ok()) != Some(s.key.as_str())
    {
        return error(StatusCode::UNAUTHORIZED, "auth");
    }
    match form {
        ProfileForm::Legacy => {
            return error(StatusCode::UNPROCESSABLE_ENTITY, "contract");
        }
        ProfileForm::Malformed => {
            return error(
                StatusCode::BAD_REQUEST,
                if malformed { "multipart" } else { "parameters" },
            );
        }
        ProfileForm::Valid { .. } => {}
    }
    let ProfileForm::Valid {
        name,
        language,
        ref_text,
    } = form
    else {
        unreachable!("validated above")
    };
    let mut d = s.data.lock().await;
    d.vs_profile_uploads += 1;
    let id = format!("vs-mock-profile-{}", d.vs_profile_uploads);
    d.vs_profiles
        .push(json!({"id":id,"name":name,"type":"profile","language":language}));
    drop(d);
    Json(json!({"id":id,"name":name,"language":language,"ref_text":ref_text})).into_response()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_field_names_are_rejected_like_the_pc_host() {
        assert!(matches!(
            profile_form("ts_ref_0123456789abcdef", "zh", "文本", 100, true, false),
            ProfileForm::Legacy
        ));
    }
    #[test]
    fn new_contract_form_is_valid_and_ref_text_may_be_empty() {
        assert!(matches!(
            profile_form("ts_ref_0123456789abcdef", "zh", "", 100, false, false),
            ProfileForm::Valid { .. }
        ));
        // Missing audio, an over-long name or a malformed multipart body
        // stays malformed.
        assert!(matches!(
            profile_form("ts_ref_0123456789abcdef", "zh", "", 0, false, false),
            ProfileForm::Malformed
        ));
        assert!(matches!(
            profile_form(&"x".repeat(81), "zh", "", 100, false, false),
            ProfileForm::Malformed
        ));
        assert!(matches!(
            profile_form("x", "zh", "", 100, false, true),
            ProfileForm::Malformed
        ));
    }
}
