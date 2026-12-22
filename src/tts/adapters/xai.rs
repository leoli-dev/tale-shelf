//! xAI 同步语音合成。错误中不得保留上游消息、网址或响应体。
use super::super::*;
use serde_json::json;

pub struct XaiAdapter;
const LANGUAGES: [(&str, &str); 16] = [
    ("zh", "中文（简体）"),
    ("en", "英语"),
    ("ja", "日语"),
    ("ko", "韩语"),
    ("fr", "法语"),
    ("de", "德语"),
    ("es-ES", "西班牙语（西班牙）"),
    ("es-MX", "西班牙语（墨西哥）"),
    ("pt-BR", "葡萄牙语（巴西）"),
    ("ru", "俄语"),
    ("it", "意大利语"),
    ("ar-SA", "阿拉伯语（沙特）"),
    ("hi", "印地语"),
    ("id", "印度尼西亚语"),
    ("tr", "土耳其语"),
    ("vi", "越南语"),
];
static INFO: std::sync::LazyLock<KindInfo> = std::sync::LazyLock::new(|| KindInfo {
    kind: ProviderKind::Xai,
    display_name: "xAI Grok",
    default_base_url: "https://api.x.ai",
    needs_secret: true,
    allow_http: false,
    default_max_concurrency: 4,
    default_chunk_chars: 3000,
    max_chunk_chars: 15000,
    default_timeout_s: 300,
    settings_schema: OptionSchema::default(),
    // xAI Grok offers no zero-shot audio-upload cloning; the frontend hides
    // the reference picker and the backend rejects the combination.
    reference_voice_policy: ReferenceVoicePolicy::Unsupported,
});
fn options() -> OptionSchema {
    let mut choices = vec![json!({"value":"auto","label":"自动识别"})];
    choices.extend(LANGUAGES.map(|(value, label)| json!({"value":value,"label":label})));
    serde_json::from_value(json!({"fields":[
        {"key":"language","label":"语言","type":"enum","default":"zh","choices":choices},
        {"key":"speed","label":"语速","type":"number","min":0.7,"max":1.5,"step":0.05,"default":1.0},
        {"key":"text_normalization","label":"文本规范化","type":"boolean","default":false}
    ]})).expect("static xAI schema")
}
fn models() -> Vec<ModelSpec> {
    let schema = options();
    vec![ModelSpec {
        model_key: "grok-tts".into(),
        display_name: "Grok TTS".into(),
        capabilities: Capabilities {
            max_input_chars: 15000,
            count_rule: CountRule::Chars,
            timestamps: TimestampKind::Char,
            languages: LANGUAGES.map(|(v, _)| v.into()).to_vec(),
        },
        default_options: schema
            .fields
            .iter()
            .map(|f| (f.key.clone(), f.default.clone()))
            .collect(),
        option_schema: schema,
    }]
}
fn network(e: reqwest::Error) -> AdapterError {
    if e.is_connect() {
        AdapterError::Offline(String::new())
    } else if e.is_timeout() {
        AdapterError::Timeout(String::new())
    } else {
        AdapterError::Offline(String::new())
    }
}
async fn request(
    ctx: &ProviderCtx<'_>,
    path: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> Result<reqwest::Response, AdapterError> {
    let secret = ctx
        .secret
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AdapterError::Auth(String::new()))?;
    let url = format!("{}/{path}", ctx.base_url.as_str().trim_end_matches('/'));
    let request = if let Some(body) = body {
        ctx.http.post(url).json(&body)
    } else {
        let request = ctx.http.get(url);
        if path == "v1/custom-voices" {
            let request = request.query(&[("limit", "100")]);
            if let Some(token) = token {
                request.query(&[("pagination_token", token)])
            } else {
                request
            }
        } else {
            request
        }
    };
    request
        .bearer_auth(secret.as_str())
        .send()
        .await
        .map_err(network)
}
fn rfc850_date(value: &str, now: std::time::SystemTime) -> Option<std::time::SystemTime> {
    use chrono::{Datelike, Timelike};
    let (weekday, rest) = value.split_once(", ")?;
    let weekday = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ]
    .iter()
    .position(|day| *day == weekday)?;
    let b = rest.as_bytes();
    if b.len() != 22
        || b[2] != b'-'
        || b[6] != b'-'
        || b[9] != b' '
        || b[12] != b':'
        || b[15] != b':'
        || &b[18..] != b" GMT"
    {
        return None;
    }
    let number = |start: usize| {
        let digits = &b[start..start + 2];
        digits
            .iter()
            .all(u8::is_ascii_digit)
            .then(|| u32::from(digits[0] - b'0') * 10 + u32::from(digits[1] - b'0'))
    };
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|month| month.as_bytes() == &b[3..6])? as u32
        + 1;
    let (day, yy, hour, minute, second) = (
        number(0)?,
        number(7)?,
        number(10)?,
        number(13)?,
        number(16)?,
    );
    let now: chrono::DateTime<chrono::Utc> = now.into();
    // RFC 9110 §5.6.7: resolve against the full calendar timestamp 50 years
    // ahead, before validating the resolved year's calendar and weekday.
    let upper_year = now.year().checked_add(50)?;
    let mut year = upper_year.div_euclid(100) * 100 + yy as i32;
    if (year, month, day, hour, minute, second)
        > (
            upper_year,
            now.month(),
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
        )
    {
        year -= 100;
    }
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    if date.weekday().num_days_from_monday() != weekday as u32 {
        return None;
    }
    // Validate the original date and weekday before moving a leap second to
    // its scheduling instant (the following POSIX second).
    let leap_second = second == 60;
    let second = if leap_second { 59 } else { second };
    let date: std::time::SystemTime = date.and_hms_opt(hour, minute, second)?.and_utc().into();
    date.checked_add(std::time::Duration::from_secs(u64::from(leap_second)))
}
pub(super) fn retry_after(value: &str, now: std::time::SystemTime) -> Option<u32> {
    let value = value.trim_matches([' ', '\t']);
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        return Some(
            value
                .bytes()
                .fold(0u32, |n, b| {
                    n.saturating_mul(10).saturating_add((b - b'0') as u32)
                })
                .min(3600),
        );
    }
    let date = if value.contains('-') {
        rfc850_date(value, now)?
    } else {
        // httpdate rejects :60. Parse :59 to validate the original calendar
        // date and weekday, then advance to the leap second's scheduling instant.
        let value = value.trim_ascii();
        let second = match value.len() {
            29 => 23, // IMF-fixdate
            24 => 17, // asctime
            _ => return None,
        };
        if value.as_bytes().get(second..second + 2) == Some(b"60") {
            let mut normalized = value.as_bytes().to_vec();
            normalized[second..second + 2].copy_from_slice(b"59");
            httpdate::parse_http_date(std::str::from_utf8(&normalized).ok()?)
                .ok()?
                .checked_add(std::time::Duration::from_secs(1))?
        } else {
            httpdate::parse_http_date(value).ok()?
        }
    };
    let delay = date.duration_since(now).unwrap_or_default();
    // Round up fractional seconds so a valid future date is never retried early.
    Some(
        (delay
            .as_secs()
            .saturating_add(u64::from(delay.subsec_nanos() != 0)))
        .min(3600) as u32,
    )
}
fn status(response: &reqwest::Response) -> Result<(), AdapterError> {
    if response.status().is_success() {
        return Ok(());
    }
    Err(match response.status().as_u16() {
        401 | 403 => AdapterError::Auth(String::new()),
        429 => AdapterError::RateLimited {
            retry_after_s: response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| retry_after(v, std::time::SystemTime::now())),
            message: String::new(),
        },
        500..=599 => AdapterError::Unavailable(String::new()),
        400..=499 => AdapterError::InvalidRequest(String::new()),
        _ => AdapterError::BadResponse(String::new()),
    })
}
async fn bytes(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, AdapterError> {
    status(&response)?;
    if response.content_length().is_some_and(|v| v > limit as u64) {
        return Err(AdapterError::BadResponse(String::new()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(AdapterError::BadResponse(String::new()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
async fn json_response(response: reqwest::Response) -> Result<Value, AdapterError> {
    serde_json::from_slice(&bytes(response, 2 * 1024 * 1024).await?)
        .map_err(|_| AdapterError::BadResponse(String::new()))
}
fn voices(value: &Value, kind: VoiceKind) -> Result<Vec<VoiceSpec>, AdapterError> {
    let rows = value["voices"]
        .as_array()
        .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
    if rows.len() > 10000 {
        return Err(AdapterError::BadResponse(String::new()));
    }
    rows.iter()
        .map(|row| {
            let id = row["voice_id"]
                .as_str()
                .filter(|v| !v.is_empty() && v.chars().count() <= 200)
                .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
            let metadata =
                |key: &str, max| row[key].as_str().map(|v| v.chars().take(max).collect());
            let mut voice = VoiceSpec {
                model_key: String::new(),
                voice_key: id.into(),
                display_name: metadata("name", 200)
                    .filter(|s: &String| !s.is_empty())
                    .unwrap_or_else(|| id.into()),
                language: metadata("language", 80),
                gender: metadata("gender", 80),
                description: metadata("description", 2000),
                kind: kind.clone(),
            };
            voice_meta::fill(&mut voice);
            Ok(voice)
        })
        .collect()
}
impl TtsAdapter for XaiAdapter {
    fn info(&self) -> &'static KindInfo {
        &INFO
    }
    fn validate_settings(&self, s: &Value) -> Result<(), String> {
        schema::validate(&INFO.settings_schema, s)
            .map(|_| ())
            .map_err(|_| "来源设置无效".into())
    }
    async fn health(&self, ctx: &ProviderCtx<'_>) -> Result<(), AdapterError> {
        voices(
            &json_response(request(ctx, "v1/tts/voices", None, None).await?).await?,
            VoiceKind::Builtin,
        )?;
        Ok(())
    }
    async fn discover(&self, ctx: &ProviderCtx<'_>) -> Result<Catalog, AdapterError> {
        let mut result = voices(
            &json_response(request(ctx, "v1/tts/voices", None, None).await?).await?,
            VoiceKind::Builtin,
        )?;
        if result.is_empty() {
            return Err(AdapterError::BadResponse(String::new()));
        }
        let mut token = None;
        let mut seen = std::collections::HashSet::new();
        loop {
            let response = request(ctx, "v1/custom-voices", None, token.as_deref()).await?;
            if token.is_none() && matches!(response.status().as_u16(), 403 | 404) {
                break;
            }
            let value = json_response(response).await?;
            let page = voices(&value, VoiceKind::Cloned)?;
            if result.len() + page.len() > 10000 {
                return Err(AdapterError::BadResponse(String::new()));
            }
            result.extend(page);
            token = match &value["pagination_token"] {
                Value::Null => None,
                Value::String(v) if v.is_empty() => None,
                Value::String(v) if v.len() <= 4096 => Some(v.clone()),
                _ => return Err(AdapterError::BadResponse(String::new())),
            };
            let Some(next) = &token else { break };
            if !seen.insert(next.clone()) || seen.len() > 100 {
                return Err(AdapterError::BadResponse(String::new()));
            }
        }
        let mut ids = std::collections::HashSet::new();
        result.retain(|v| ids.insert(v.voice_key.clone()));
        Ok(Catalog {
            profiles: vec![],
            models: models(),
            voices: result,
            warning: None,
        })
    }
    async fn synthesize(
        &self,
        ctx: &ProviderCtx<'_>,
        r: SynthRequest<'_>,
    ) -> Result<SynthOutput, AdapterError> {
        if r.model_key != "grok-tts"
            || r.text.trim().is_empty()
            || r.text.chars().count() > 15000
            || r.voice_key.is_empty()
            || r.voice_key.chars().count() > 200
        {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
        let o = schema::validate(&options(), &Value::Object(r.options.clone()))
            .map_err(|_| AdapterError::InvalidRequest(String::new()))?;
        let response=request(ctx,"v1/tts",Some(json!({"text":r.text,"voice_id":r.voice_key,"language":o["language"],"speed":o["speed"],"text_normalization":o["text_normalization"],
            "output_format":{"codec":"mp3","sample_rate":24000,"bit_rate":128000}})),None).await?;
        status(&response)?;
        if !response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("audio/mpeg")
            })
        {
            return Err(AdapterError::BadResponse(String::new()));
        }
        let mp3 = bytes(response, 64 * 1024 * 1024).await?;
        if mp3.is_empty() {
            return Err(AdapterError::BadResponse(String::new()));
        }
        Ok(SynthOutput {
            mp3,
            duration_ms: None,
            char_timestamps: None,
        })
    }
}

#[cfg(test)]
mod tests;
