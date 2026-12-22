//! MiniMax 同步 HTTP 适配器。上游载荷和消息不得进入错误信息。
use super::super::*;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub struct MinimaxAdapter;
const MAX_BODY: usize = 64 * 1024 * 1024;
/// MiniMax 接受的克隆源文件最大为 20 MB。
/// 超过上限的规范化 WAV 在容器内转为 192 kbit/s MP3 后再上传。
const MAX_CLONE_UPLOAD_BYTES: usize = 20 * 1024 * 1024;
/// 转码后的克隆素材大小上限。300 秒、192 kbit/s 的 MP3 约占 7.2 MB，超限视为转换异常。
const MAX_TRANSCODED_BYTES: usize = 12 * 1024 * 1024;
/// MiniMax 在克隆音色不存在时返回的业务码，与模拟服务一致。
pub const VOICE_NOT_FOUND_STATUS: i64 = 2054;
/// 传给 MiniMax 的声音标识由专用前缀和 16 个随机字母数字组成，按命名要求以字母开头，
/// 不含用户身份信息。每次注册使用新的随机值，
/// 避免共用密钥的账号之间或回收后重新注册时出现 `voice_id` 冲突。所选标识存入绑定记录。
pub const CLONE_PREFIX: &str = "ts_ref_";
pub fn new_clone_voice_id() -> String {
    let mut id: String = uuid::Uuid::new_v4()
        .as_simple()
        .to_string()
        .chars()
        .take(16)
        .collect();
    if id.as_bytes()[0].is_ascii_digit() {
        id.replace_range(0..1, "v");
    }
    format!("{CLONE_PREFIX}{id}")
}
pub fn is_clone_voice_id(voice_id: &str) -> bool {
    voice_id.starts_with(CLONE_PREFIX)
}
pub const FALLBACK_WARNING: &str = "声音列表读取失败，已使用内置声音";
static INFO: std::sync::LazyLock<KindInfo> = std::sync::LazyLock::new(|| KindInfo {
    kind: ProviderKind::Minimax,
    display_name: "MiniMax",
    default_base_url: "https://api.minimax.io",
    needs_secret: true,
    allow_http: false,
    default_max_concurrency: 4,
    default_chunk_chars: 3000,
    max_chunk_chars: 9000,
    default_timeout_s: 300,
    settings_schema: OptionSchema::default(),
    reference_voice_policy: ReferenceVoicePolicy::Supported {
        min_duration_ms: 10_000,
        max_duration_ms: 300_000,
        uses_transcript: true,
    },
});
fn options() -> OptionSchema {
    serde_json::from_value(json!({"fields":[
        {"key":"speed","label":"语速","type":"number","min":0.5,"max":2.0,"step":0.05,"default":1.0},
        {"key":"vol","label":"音量","type":"number","min":0.1,"max":10.0,"step":0.1,"default":1.0},
        {"key":"pitch","label":"音调","type":"integer","min":-12,"max":12,"default":0},
        {"key":"emotion","label":"情绪","type":"enum","default":"","choices":[
            {"value":"","label":"自动"},{"value":"happy","label":"开心"},{"value":"sad","label":"悲伤"},
            {"value":"angry","label":"愤怒"},{"value":"fearful","label":"害怕"},{"value":"disgusted","label":"厌恶"},
            {"value":"surprised","label":"惊讶"},{"value":"calm","label":"平静"}]},
        {"key":"language_boost","label":"语言增强","type":"enum","default":"Chinese","choices":[
            {"value":"auto","label":"自动"},{"value":"Chinese","label":"普通话"},{"value":"Chinese,Yue","label":"粤语"},
            {"value":"English","label":"英语"},{"value":"Japanese","label":"日语"},{"value":"Korean","label":"韩语"}]}
    ]})).expect("static MiniMax schema")
}
pub(crate) fn supports_model(key: &str) -> bool {
    models().iter().any(|m| m.model_key == key)
}
fn models() -> Vec<ModelSpec> {
    ["2.8", "2.6", "02"]
        .into_iter()
        .flat_map(|version| ["hd", "turbo"].map(move |quality| (version, quality)))
        .map(|(version, quality)| {
            let schema = options();
            ModelSpec {
                model_key: format!("speech-{version}-{quality}"),
                display_name: format!(
                    "Speech {version} {}",
                    if quality == "hd" { "HD" } else { "Turbo" }
                ),
                capabilities: Capabilities {
                    max_input_chars: 9000,
                    count_rule: CountRule::Chars,
                    timestamps: TimestampKind::Sentence,
                    languages: ["zh", "en", "ja", "ko", "yue"].map(String::from).to_vec(),
                },
                default_options: schema
                    .fields
                    .iter()
                    .map(|f| (f.key.clone(), f.default.clone()))
                    .collect(),
                option_schema: schema,
            }
        })
        .collect()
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
/// 各接口先映射鉴权、限流和余额错误，避免误触发声音重传。
/// 错误只含业务码，不透传上游响应正文。
fn business(code: i64) -> Result<(), AdapterError> {
    Err(match code {
        0 => return Ok(()),
        1004 => AdapterError::Auth(String::new()),
        1002 | 1039 => AdapterError::RateLimited {
            retry_after_s: None,
            message: String::new(),
        },
        1000 | 1001 | 1024 => AdapterError::Unavailable(String::new()),
        2013 => AdapterError::InvalidRequest(String::new()),
        _ if code == VOICE_NOT_FOUND_STATUS => AdapterError::VoiceNotFound { code },
        _ => AdapterError::BadResponse(String::new()),
    })
}
fn business_value(value: &Value) -> Result<(), AdapterError> {
    business(
        value["base_resp"]["status_code"]
            .as_i64()
            .ok_or_else(|| AdapterError::BadResponse(String::new()))?,
    )
}
async fn post(
    ctx: &ProviderCtx<'_>,
    path: &str,
    body: Value,
    limit: usize,
) -> Result<Value, AdapterError> {
    let secret = ctx
        .secret
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AdapterError::Auth(String::new()))?;
    let url = format!("{}/{path}", ctx.base_url.as_str().trim_end_matches('/'));
    let mut response = ctx
        .http
        .post(url)
        .bearer_auth(secret.as_str())
        .json(&body)
        .send()
        .await
        .map_err(network)?;
    let status = response.status();
    if !status.is_success() {
        return Err(match status.as_u16() {
            401 | 403 => AdapterError::Auth(String::new()),
            429 => AdapterError::RateLimited {
                retry_after_s: response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .map(|s: u32| s.min(3600)),
                message: String::new(),
            },
            500..=599 => AdapterError::Unavailable(String::new()),
            400..=499 => AdapterError::InvalidRequest(String::new()),
            _ => AdapterError::BadResponse(String::new()),
        });
    }
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(AdapterError::BadResponse(String::new()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(AdapterError::BadResponse(String::new()));
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| AdapterError::BadResponse(String::new()))?;
    business_value(&value)?;
    Ok(value)
}
fn voices(value: &Value) -> Result<Vec<VoiceSpec>, AdapterError> {
    let mut result = Vec::new();
    for (field, kind) in [
        ("system_voice", VoiceKind::Builtin),
        ("voice_cloning", VoiceKind::Cloned),
        ("voice_generation", VoiceKind::Designed),
    ] {
        if value[field].is_null() {
            continue;
        }
        let rows = value[field]
            .as_array()
            .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
        for row in rows {
            let id = row["voice_id"]
                .as_str()
                .filter(|v| !v.is_empty() && v.chars().count() <= 200)
                .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
            // Cross-account isolation: lazily synced private clones carry the
            // internal `ts_ref_` prefix and must never enter a shared catalog.
            if is_clone_voice_id(id) {
                continue;
            }
            if result.iter().any(|v: &VoiceSpec| v.voice_key == id) {
                continue;
            }
            let name = row["voice_name"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(id);
            let description = row["description"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("；")
                })
                .or_else(|| row["description"].as_str().map(String::from));
            result.push(VoiceSpec {
                model_key: String::new(),
                voice_key: id.into(),
                display_name: name.chars().take(200).collect(),
                language: row["language"]
                    .as_str()
                    .map(|s| s.chars().take(80).collect()),
                gender: row["gender"].as_str().map(|s| s.chars().take(80).collect()),
                description: description.map(|s| s.chars().take(2000).collect()),
                kind: kind.clone(),
            });
        }
    }
    if result.is_empty() {
        return Err(AdapterError::BadResponse(String::new()));
    }
    result.sort_by(|a, b| {
        a.display_name
            .cmp(&b.display_name)
            .then(a.voice_key.cmp(&b.voice_key))
    });
    for voice in &mut result {
        voice_meta::fill(voice);
    }
    Ok(result)
}
fn fallback() -> Vec<VoiceSpec> {
    [
        "Wise_Woman",
        "Calm_Woman",
        "Friendly_Person",
        "Deep_Voice_Man",
        "Casual_Guy",
        "Lively_Girl",
        "male-qn-qingse",
        "female-shaonv",
    ]
    .into_iter()
    .map(|id| {
        let mut voice = VoiceSpec {
            model_key: String::new(),
            voice_key: id.into(),
            display_name: id.into(),
            language: None,
            gender: None,
            description: None,
            kind: VoiceKind::Builtin,
        };
        voice_meta::fill(&mut voice);
        voice
    })
    .collect()
}
fn decode(value: &Value) -> Result<SynthOutput, AdapterError> {
    let hex = value["data"]["audio"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() % 2 == 0)
        .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
    let mut mp3 = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let digit = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        };
        let a = digit(pair[0]).ok_or_else(|| AdapterError::BadResponse(String::new()))?;
        let b = digit(pair[1]).ok_or_else(|| AdapterError::BadResponse(String::new()))?;
        mp3.push(a * 16 + b);
    }
    Ok(SynthOutput {
        mp3,
        duration_ms: value["extra_info"]["audio_length"].as_u64(),
        char_timestamps: None,
    })
}
/// 用容器内的 FFmpeg 将超限 WAV 转为 192 kbit/s 单声道 MP3，限制读写量。
/// 两个媒体解析器都会处理上传内容，按 `reference_voices` 的约定仅允许本地管道协议。
async fn transcode_mp3(wav: Vec<u8>) -> Result<Vec<u8>, AdapterError> {
    let mut child = tokio::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-xerror",
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "1",
            "-b:a",
            "192k",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| AdapterError::Unavailable(String::new()))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(&wav).await;
        stdin.shutdown().await
    });
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| AdapterError::BadResponse(String::new()))?;
    let mut mp3 = Vec::new();
    let read = async {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let n = stdout
                .read(&mut chunk)
                .await
                .map_err(|_| AdapterError::Unavailable(String::new()))?;
            if n == 0 {
                return Ok::<(), AdapterError>(());
            }
            if mp3.len() + n > MAX_TRANSCODED_BYTES {
                return Err(AdapterError::BadResponse(String::new()));
            }
            mp3.extend_from_slice(&chunk[..n]);
        }
    };
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(300), read).await;
    // Only a fully consumed read may join the writer. On any early exit
    // (timeout, size cap, read error) ffmpeg can block on full pipes, so
    // tear the child down first and abandon the writer instead of awaiting
    // it with both ends still open.
    match &outcome {
        Ok(Ok(())) => {
            let _ = writer.await;
        }
        _ => {
            drop(stdout);
            let _ = child.start_kill();
            writer.abort();
        }
    }
    let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
        .await
        .map_err(|_| AdapterError::Timeout(String::new()))?;
    outcome.map_err(|_| AdapterError::Timeout(String::new()))??;
    if !status.map(|s| s.success()).unwrap_or(false) || mp3.is_empty() {
        return Err(AdapterError::BadResponse(String::new()));
    }
    Ok(mp3)
}

impl TtsAdapter for MinimaxAdapter {
    fn info(&self) -> &'static KindInfo {
        &INFO
    }
    fn validate_settings(&self, s: &Value) -> Result<(), String> {
        schema::validate(&INFO.settings_schema, s)
            .map(|_| ())
            .map_err(|_| "来源设置无效".into())
    }
    async fn health(&self, ctx: &ProviderCtx<'_>) -> Result<(), AdapterError> {
        post(
            ctx,
            "v1/get_voice",
            json!({"voice_type":"system"}),
            2 * 1024 * 1024,
        )
        .await
        .map(|_| ())
    }
    async fn discover(&self, ctx: &ProviderCtx<'_>) -> Result<Catalog, AdapterError> {
        let result = match post(
            ctx,
            "v1/get_voice",
            json!({"voice_type":"all"}),
            2 * 1024 * 1024,
        )
        .await
        {
            Ok(v) => voices(&v),
            Err(e) => Err(e),
        };
        let (voices, warning) = match result {
            Ok(v) => (v, None),
            Err(_) => (fallback(), Some(FALLBACK_WARNING)),
        };
        Ok(Catalog {
            profiles: vec![],
            models: models(),
            voices,
            warning,
        })
    }
    async fn synthesize(
        &self,
        ctx: &ProviderCtx<'_>,
        r: SynthRequest<'_>,
    ) -> Result<SynthOutput, AdapterError> {
        if !models().iter().any(|m| m.model_key == r.model_key)
            || r.text.trim().is_empty()
            || r.text.chars().count() > 9000
            || r.voice_key.is_empty()
            || r.voice_key.chars().count() > 200
        {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
        let o = schema::validate(&options(), &Value::Object(r.options.clone()))
            .map_err(|_| AdapterError::InvalidRequest(String::new()))?;
        let mut voice =
            json!({"voice_id":r.voice_key,"speed":o["speed"],"vol":o["vol"],"pitch":o["pitch"]});
        if o["emotion"] != "" {
            voice["emotion"] = o["emotion"].clone();
        }
        let mut body = json!({"model":r.model_key,"text":r.text,"stream":false,"output_format":"hex","voice_setting":voice,
            "audio_setting":{"format":"mp3","sample_rate":32000,"bitrate":128000,"channel":1}});
        if o["language_boost"] != "auto" {
            body["language_boost"] = o["language_boost"].clone();
        }
        decode(&post(ctx, "v1/t2a_v2", body, MAX_BODY).await?)
    }
    async fn ensure_reference_voice(
        &self,
        ctx: &ProviderCtx<'_>,
        payload: &ReferenceVoicePayload<'_>,
    ) -> Result<RemoteVoiceBinding, AdapterError> {
        if payload.audio.is_empty()
            || payload.audio.len() > 32 * 1024 * 1024
            || payload.content_hash.len() != 64
            || !payload.content_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
        // WAV above the 20 MB provider limit is transcoded to 192 kbit/s MP3;
        // every clone source is bounded again after conversion.
        let (audio, filename, content_type) = if payload.audio.len() > MAX_CLONE_UPLOAD_BYTES {
            let mp3 = transcode_mp3(payload.audio.to_vec()).await?;
            if mp3.len() > MAX_CLONE_UPLOAD_BYTES {
                return Err(AdapterError::BadResponse(String::new()));
            }
            (mp3, "reference.mp3", "audio/mpeg")
        } else {
            (payload.audio.to_vec(), "reference.wav", "audio/wav")
        };
        let secret = ctx
            .secret
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AdapterError::Auth(String::new()))?;
        let url = format!(
            "{}/v1/files/upload",
            ctx.base_url.as_str().trim_end_matches('/')
        );
        let part = reqwest::multipart::Part::bytes(audio)
            .file_name(filename)
            .mime_str(content_type)
            .map_err(|_| AdapterError::InvalidRequest(String::new()))?;
        let form = reqwest::multipart::Form::new()
            .text("purpose", "voice_clone")
            .part("file", part);
        let mut response = ctx
            .http
            .post(url)
            .bearer_auth(secret.as_str())
            .multipart(form)
            .send()
            .await
            .map_err(network)?;
        let status = response.status();
        if !status.is_success() {
            return Err(match status.as_u16() {
                401 | 403 => AdapterError::Auth(String::new()),
                429 => AdapterError::RateLimited {
                    retry_after_s: response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse().ok())
                        .map(|s: u32| s.min(3600)),
                    message: String::new(),
                },
                500..=599 => AdapterError::Unavailable(String::new()),
                _ => AdapterError::InvalidRequest(String::new()),
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
                return Err(AdapterError::BadResponse(String::new()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| AdapterError::BadResponse(String::new()))?;
        business_value(&value)?;
        // Real MiniMax returns `file_id` as a JSON integer and its
        // voice_clone schema is int64:
        // the wire form stays numeric — integers pass through, integer-looking
        // strings are re-sent as numbers — while the binding row stores text.
        let (file_id_wire, file_id_text) = match &value["file"]["file_id"] {
            Value::Number(n) => (Value::Number(n.clone()), n.to_string()),
            Value::String(s) if !s.is_empty() && s.chars().count() <= 200 => {
                match s.parse::<i64>() {
                    Ok(parsed) => (json!(parsed), s.clone()),
                    Err(_) => (Value::String(s.clone()), s.clone()),
                }
            }
            _ => return Err(AdapterError::BadResponse(String::new())),
        };
        let voice_id = new_clone_voice_id();
        post(
            ctx,
            "v1/voice_clone",
            json!({"file_id":file_id_wire,"voice_id":voice_id}),
            2 * 1024 * 1024,
        )
        .await?;
        Ok(RemoteVoiceBinding {
            engines: None,
            remote_voice_id: voice_id,
            remote_file_id: Some(file_id_text),
        })
    }
}

#[cfg(test)]
mod tests;
