//! 对接 VoiceStudio HTTP 协议，不链接或复制上游代码。
use super::super::*;
use serde_json::json;

pub struct VoiceStudioAdapter;
pub const LICENCE_MESSAGE: &str = "引擎的模型许可尚未在 VoiceStudio 中确认";
/// 延迟同步个人克隆配置时使用的内部标记。传给本地 VoiceStudio 的标识不能含用户身份信息，
/// 也不能进入共享目录。
pub const CLONE_PREFIX: &str = "ts_ref_";
pub fn is_clone_profile(row_name: Option<&str>, voice_id: &str) -> bool {
    let reserved = |s: &str| s.trim().to_ascii_lowercase().starts_with(CLONE_PREFIX);
    reserved(voice_id) || row_name.is_some_and(reserved)
}

pub(crate) struct Profile {
    pub id: String,
    pub reserved: bool,
    pub engines: Option<Vec<String>>,
    pub checked_at_ms: i64,
}
pub fn clone_profile_name(content_hash: &str) -> String {
    format!("{CLONE_PREFIX}{}", &content_hash[..16])
}
static INFO: std::sync::LazyLock<KindInfo> = std::sync::LazyLock::new(|| KindInfo {
    kind: ProviderKind::VoiceStudio,
    display_name: "VoiceStudio（本地）",
    default_base_url: "http://voicestudio.invalid:3901",
    needs_secret: true,
    allow_http: true,
    default_max_concurrency: 1,
    // Provider-wide default. Qwen section requests have a lower worker cap.
    default_chunk_chars: 240,
    max_chunk_chars: 4000,
    default_timeout_s: 900,
    settings_schema: serde_json::from_value(json!({"fields":[
        {"key":"auth_header","label":"鉴权方式","type":"enum","default":"bearer",
         "choices":[{"value":"bearer","label":"Bearer (API key)"},{"value":"pin","label":"PIN"}]}
    ]}))
    .expect("static VoiceStudio settings"),
    reference_voice_policy: ReferenceVoicePolicy::Supported {
        min_duration_ms: 3_000,
        max_duration_ms: 300_000,
        uses_transcript: true,
    },
});
mod policy;
pub(crate) use policy::*;
/// 只记录两个可安全保存的整型请求参数。包括历史快照在内，缺少键均表示未传该参数。
/// 无法据此确认引擎实际采用了该值。
pub(crate) fn omnivoice_request(options: &Value) -> Value {
    let mut record = json!({"source":"frozen_options","upstream_confirmed":false});
    for key in ["num_step", "seed"] {
        if let Some(n) = options[key].as_u64() {
            record[key] = json!(n);
        }
    }
    record
}

pub(crate) fn languages(schema: &OptionSchema) -> Vec<String> {
    schema
        .fields
        .iter()
        .find(|f| f.key == "language")
        .expect("VoiceStudio language")
        .choices
        .iter()
        .map(|c| c.value.clone())
        .collect()
}

pub(crate) fn parameter_message(errors: &[schema::FieldError]) -> &'static str {
    if errors.iter().any(|e| e.key == "language") {
        "当前模型不支持所选生成语言。请修改预设或选择其他模型，参考音频的语言仅用于建档。"
    } else {
        "VoiceStudio 生成参数无效，请检查当前模型支持的参数及取值范围。"
    }
}

pub(crate) fn validate_options(
    model: &str,
    input: &Value,
    legacy: bool,
) -> Result<Map<String, Value>, AdapterError> {
    schema::validate(&frozen_schema(model, legacy), input)
        .map_err(|errors| AdapterError::InvalidRequest(parameter_message(&errors).into()))
}

pub(crate) fn validate_reference(
    model: &str,
    transcript: &str,
    engines: Option<&[String]>,
) -> Result<(), &'static str> {
    if engine(model).transcript() && transcript.trim().is_empty() {
        return Err(
            "Qwen 克隆需要与录音一致的逐字稿。请为参考声音补充逐字稿，或改用其他可用预设或模型。",
        );
    }
    if let Some(ids) = engines {
        validate_engines(model, ids)?;
    }
    Ok(())
}
pub(crate) fn validate_engines(model: &str, ids: &[String]) -> Result<(), &'static str> {
    if !ids.iter().any(|id| id == model) {
        return Err("此参考声音的远端档案不支持当前模型，请更换参考声音或预设。");
    }
    Ok(())
}

// Malformed or absent metadata is unknown, not evidence of incompatibility.
fn engines(row: &Value) -> Option<Vec<String>> {
    row.get("engines")?
        .as_array()?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty() && s.chars().count() <= 200)
                .map(str::to_owned)
        })
        .collect()
}
fn network(e: reqwest::Error) -> AdapterError {
    if e.is_timeout() && !e.is_connect() {
        AdapterError::Timeout(String::new())
    } else {
        AdapterError::Offline(String::new())
    }
}
async fn request(
    ctx: &ProviderCtx<'_>,
    path: &str,
    body: Option<Value>,
) -> Result<reqwest::Response, AdapterError> {
    let builder = if let Some(body) = body {
        ctx.http.post(url(ctx, path)?).json(&body)
    } else {
        ctx.http.get(url(ctx, path)?)
    };
    let builder = apply_auth(builder, ctx.settings, ctx.secret)?;
    builder.send().await.map_err(network)
}
fn url(ctx: &ProviderCtx<'_>, path: &str) -> Result<String, AdapterError> {
    Ok(format!(
        "{}/{path}",
        ctx.base_url.as_str().trim_end_matches('/')
    ))
}
/// JSON 请求和多部分表单请求共用的鉴权头。
fn apply_auth<'a>(
    builder: reqwest::RequestBuilder,
    settings: &'a Value,
    secret: Option<&'a Zeroizing<String>>,
) -> Result<reqwest::RequestBuilder, AdapterError> {
    let secret = secret
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AdapterError::Auth(String::new()))?;
    let settings = schema::validate(&INFO.settings_schema, settings)
        .map_err(|_| AdapterError::InvalidRequest(String::new()))?;
    Ok(if settings["auth_header"] == "pin" {
        builder.header("X-OmniVoice-Pin", secret.as_str())
    } else {
        builder.bearer_auth(secret.as_str())
    })
}
async fn bytes(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, AdapterError> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(AdapterError::BadResponse(String::new()));
    }
    let mut result = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if chunk.len() > limit.saturating_sub(result.len()) {
            return Err(AdapterError::BadResponse(String::new()));
        }
        result.extend_from_slice(&chunk);
    }
    Ok(result)
}
async fn checked(
    response: reqwest::Response,
    health: bool,
    secret: Option<&str>,
) -> Result<reqwest::Response, AdapterError> {
    let status = response.status().as_u16();
    if response.status().is_success() {
        return Ok(response);
    }
    // Read only a bounded error body to distinguish the documented model-level
    // licence code. No upstream strings (including model IDs) cross this boundary.
    if status == 403 && !health {
        let body = bytes(response, 64 * 1024).await.unwrap_or_default();
        let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        return Err(
            if value["error"]["code"] == "model_licence_required"
                || value["detail"]["code"] == "model_licence_required"
            {
                AdapterError::InvalidRequest(LICENCE_MESSAGE.into())
            } else {
                AdapterError::Auth(String::new())
            },
        );
    }
    // the PC host answers every input or prepaid-balance failure
    // with a bare 400 (`error.code` is null and `type`/`param` are generic),
    // so no condition such as an exhausted prepaid balance can be uniquely
    // recognised. All 400s are therefore
    // permanent input failures that never retry, and the engine's own message
    // (`error.message`, `detail.message` or a plain `detail` string) is the
    // only way an operator can learn what failed. It crosses the boundary
    // sanitized (credential stripped, control characters removed, length
    // capped); an unparseable or absent message keeps the generic text.
    if status == 400 {
        let body = bytes(response, 64 * 1024).await.unwrap_or_default();
        let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        return Err(AdapterError::InvalidRequest(
            upstream_message(&value)
                .map(|m| sanitize_message(secret, m))
                .unwrap_or_default(),
        ));
    }
    Err(match status {
        401 | 403 => AdapterError::Auth(String::new()),
        429 => AdapterError::RateLimited {
            retry_after_s: response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| super::xai::retry_after(v, std::time::SystemTime::now())),
            message: String::new(),
        },
        500..=599 => AdapterError::Unavailable(String::new()),
        400..=499 => AdapterError::InvalidRequest(String::new()),
        _ => AdapterError::BadResponse(String::new()),
    })
}
/// 依次从 `error.message`、`detail.message` 和字符串类型的 `detail` 中提取首条非空可读错误。
fn upstream_message(value: &Value) -> Option<&str> {
    ["error", "detail"].into_iter().find_map(|key| {
        let v = &value[key];
        v["message"]
            .as_str()
            .or_else(|| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}
/// 按固定顺序处理上游 400 错误。先去控制字符以免凭据被拆开，再移除完整配置凭据，
/// 遮蔽其他疑似凭据，最后限制长度，避免截断造成部分泄露。结果只供界面显示，
/// 不写入日志或重放数据。
fn sanitize_message(secret: Option<&str>, raw: &str) -> String {
    let mut out: String = raw.chars().filter(|c| !c.is_control()).collect();
    if let Some(secret) = secret.filter(|s| !s.is_empty()) {
        out = out.replace(secret, "***");
    }
    out = mask_credential_shapes(&out);
    out.chars().take(300).collect::<String>().trim().to_owned()
}
/// 遮蔽配置值以外的疑似凭据，包括 `Bearer <token>`、不区分大小写的 `sk-` 前缀，以及 `key`、
/// `token`、`password`、`api_key`、`access_token` 的赋值。支持等号、
/// 冒号和带引号的 JSON 字段。后两个长字段可带字母数字或下划线前缀。
/// 只匹配单词边界处的关键字以及随后足够长、符合凭据形态的 ASCII 值，避免误伤普通语句、
/// 含相同字母的词或未赋值的字段名。
fn mask_credential_shapes(text: &str) -> String {
    let token = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/');
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // Case-insensitive keyword match at the current position.
        let kw = |kw: &str| {
            i + kw.len() <= chars.len()
                && kw
                    .chars()
                    .enumerate()
                    .all(|(n, c)| chars[i + n].to_ascii_lowercase() == c)
        };
        // The current position must start a word (not sit inside one).
        let word_start = i == 0 || !(chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_');
        // `Bearer <token>`: scheme keyword, whitespace, then a long token run.
        if kw("bearer") && chars.get(i + 6).is_some_and(|c| c.is_whitespace()) {
            let mut j = i + 7;
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j += 1;
            }
            let start = j;
            while chars.get(j).is_some_and(token) {
                j += 1;
            }
            if j - start >= 8 {
                out.extend(&chars[i..start]);
                out.push_str("***");
                i = j;
                continue;
            }
        }
        // `sk-` keys (case-insensitive prefix): word-boundary anchored (so
        // "task-oriented" and "disk-usage" survive), prefix plus a run of at
        // least 8 key chars.
        if word_start
            && matches!(chars[i], 's' | 'S')
            && matches!(chars.get(i + 1), Some('k' | 'K'))
            && chars.get(i + 2) == Some(&'-')
        {
            let mut j = i + 3;
            while chars
                .get(j)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            {
                j += 1;
            }
            if j - (i + 3) >= 8 {
                out.push_str("***");
                i = j;
                continue;
            }
        }
        // Credential field assignments with a long enough value: the plain
        // `key=value` form and the quoted JSON form (`"api_key" : "value"`,
        // recognised by the closing quote followed by ':' — prose never does
        // that). Longer names are matched first. For the two long key names,
        // an identifier prefix (`my_api_key`, `your_access_token`) also
        // counts: the maximal identifier-character run ending at the keyword
        // must start at a word boundary (which the maximal scan guarantees).
        let prefixed_run = |keyword: &str| -> Option<usize> {
            if !matches!(keyword, "api_key" | "access_token") {
                return None;
            }
            let mut s = i;
            while s > 0 && (chars[s - 1].is_ascii_alphanumeric() || chars[s - 1] == '_') {
                s -= 1;
            }
            (s < i).then_some(s)
        };
        let assigned = ["access_token", "api_key", "password", "token", "key"]
            .iter()
            .find_map(|keyword| {
                if !kw(keyword) {
                    return None;
                }
                match prefixed_run(keyword) {
                    Some(start) => Some((*keyword, start)),
                    None if word_start => Some((*keyword, i)),
                    None => None,
                }
            });
        if let Some((keyword, start)) = assigned {
            // The keyword sits at `i`; any prefix precedes it.
            let mut j = i + keyword.chars().count();
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j += 1;
            }
            if chars.get(j) == Some(&'"') {
                // JSON key: optional whitespace before the ':' separator,
                // then optional whitespace and a value quote.
                let mut k = j + 1;
                while chars.get(k).is_some_and(|c| c.is_whitespace()) {
                    k += 1;
                }
                if chars.get(k) != Some(&':') {
                    out.push(chars[i]);
                    i += 1;
                    continue;
                }
                j = k + 1;
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
                if chars.get(j) == Some(&'"') {
                    j += 1;
                }
            } else if chars.get(j) == Some(&'=') || (start != i && chars.get(j) == Some(&':')) {
                // A prefixed identifier also accepts ':' as the separator.
                j += 1;
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
            } else {
                out.push(chars[i]);
                i += 1;
                continue;
            }
            let value_start = j;
            while chars
                .get(j)
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                j += 1;
            }
            if j - value_start >= 6 {
                out.extend(&chars[i..value_start]);
                out.push_str("***");
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
async fn json_response(
    response: reqwest::Response,
    secret: Option<&str>,
) -> Result<Value, AdapterError> {
    serde_json::from_slice(&bytes(checked(response, false, secret).await?, 2 * 1024 * 1024).await?)
        .map_err(|_| AdapterError::BadResponse(String::new()))
}
fn identifier(row: &Value, key: &str) -> Result<String, AdapterError> {
    row[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.chars().count() <= 200)
        .map(str::to_owned)
        .ok_or_else(|| AdapterError::BadResponse(String::new()))
}
fn rows<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, AdapterError> {
    value[key]
        .as_array()
        .filter(|v| v.len() <= 10000)
        .ok_or_else(|| AdapterError::BadResponse(String::new()))
}
fn models(value: &Value) -> Result<Vec<ModelSpec>, AdapterError> {
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in rows(value, "data")? {
        if row["voicestudio"]["kind"] != "tts"
            || row["voicestudio"]["alias_for_active_engine"] != false
        {
            continue;
        }
        let id = identifier(row, "id")?;
        if ["tts-1", "tts-1-hd", "gpt-4o-mini-tts"].contains(&id.as_str())
            || !seen.insert(id.clone())
        {
            continue;
        }
        let name = match id.as_str() {
            "omnivoice" => "OmniVoice",
            "voxcpm2" => "VoxCPM2",
            "cosyvoice" => "CosyVoice 3",
            "indextts2" => "IndexTTS",
            "qwen3-tts" => "Qwen3-TTS",
            "omnivoice-subprocess" => "OmniVoice（子进程）",
            "moss-tts-nano" => "MOSS-TTS-Nano",
            "kittentts" => "KittenTTS",
            "mlx-audio" => "MLX-Audio",
            _ => &id,
        }
        .to_owned();
        let schema = options(&id);
        result.push(ModelSpec {
            model_key: id,
            display_name: name,
            capabilities: Capabilities {
                max_input_chars: 4000,
                count_rule: CountRule::Chars,
                timestamps: TimestampKind::None,
                languages: languages(&schema),
            },
            default_options: schema
                .fields
                .iter()
                .filter(|f| !f.default.is_null())
                .map(|f| (f.key.clone(), f.default.clone()))
                .collect(),
            option_schema: schema,
        });
    }
    // The generation picker follows catalog order on first selection.
    result.sort_by_key(|m| m.model_key != "omnivoice");
    Ok(result)
}
fn voices(value: &Value) -> Result<Vec<VoiceSpec>, AdapterError> {
    let mut result = vec![VoiceSpec {
        model_key: String::new(),
        voice_key: "default".into(),
        display_name: "引擎默认声音".into(),
        language: None,
        gender: None,
        description: None,
        kind: VoiceKind::Builtin,
    }];
    let mut seen = std::collections::HashSet::from(["default".to_owned()]);
    for row in rows(value, "voices")? {
        if row["type"] != "profile" {
            continue;
        }
        let id = identifier(row, "voice_id")?;
        // Cross-account isolation: profiles created by lazy reference-voice
        // sync (voice_id or name carrying the internal prefix) never surface
        // in a shared catalog or the preset editor.
        if is_clone_profile(row["name"].as_str(), &id) {
            continue;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        result.push(VoiceSpec {
            model_key: String::new(),
            voice_key: id.clone(),
            display_name: row["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&id)
                .chars()
                .take(200)
                .collect(),
            language: row["language"]
                .as_str()
                .map(|s| s.chars().take(80).collect()),
            gender: row["gender"].as_str().map(|s| s.chars().take(80).collect()),
            description: row["description"]
                .as_str()
                .map(|s| s.chars().take(2000).collect()),
            kind: VoiceKind::Profile,
        });
    }
    for voice in &mut result {
        voice_meta::fill(voice);
    }
    Ok(result)
}
impl TtsAdapter for VoiceStudioAdapter {
    fn info(&self) -> &'static KindInfo {
        &INFO
    }
    fn validate_settings(&self, s: &Value) -> Result<(), String> {
        schema::validate(&INFO.settings_schema, s)
            .map(|_| ())
            .map_err(|_| "来源设置无效".into())
    }
    async fn health(&self, ctx: &ProviderCtx<'_>) -> Result<(), AdapterError> {
        let response = request(ctx, "v1/models", None).await.map_err(|e| {
            if matches!(e, AdapterError::Timeout(_)) {
                AdapterError::Offline(String::new())
            } else {
                e
            }
        })?;
        checked(response, true, ctx.secret.map(|s| s.as_str())).await?;
        Ok(())
    }
    async fn discover(&self, ctx: &ProviderCtx<'_>) -> Result<Catalog, AdapterError> {
        let secret = ctx.secret.map(|s| s.as_str());
        let models = models(&json_response(request(ctx, "v1/models", None).await?, secret).await?)?;
        let checked_at_ms = crate::auth::now_ms();
        let data = json_response(request(ctx, "v1/audio/voices", None).await?, secret).await?;
        let voices = voices(&data)?;
        let profiles = rows(&data, "voices")?
            .iter()
            .filter_map(|row| {
                let id = row["voice_id"].as_str()?;
                (row["type"] == "profile").then(|| Profile {
                    id: id.to_owned(),
                    reserved: is_clone_profile(row["name"].as_str(), id),
                    engines: engines(row),
                    checked_at_ms,
                })
            })
            .collect();
        Ok(Catalog {
            profiles,
            models,
            voices,
            warning: None,
        })
    }
    async fn synthesize(
        &self,
        ctx: &ProviderCtx<'_>,
        r: SynthRequest<'_>,
    ) -> Result<SynthOutput, AdapterError> {
        synthesize_frozen(ctx, r, false).await
    }
    /// 将个人参考声音注册为 VoiceStudio 克隆配置。服务端须放行 `POST /profiles` 多部分表单。
    /// 使用不含身份信息的 `ts_ref_` 名称，发送语言、录音 `ref_audio` 和逐字稿 `ref_text`。
    /// 旧字段 `file` 和 `reference_text` 会被拒绝并返回 422。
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
        let part = reqwest::multipart::Part::bytes(payload.audio.to_vec())
            .file_name("reference.wav")
            .mime_str("audio/wav")
            .map_err(|_| AdapterError::InvalidRequest(String::new()))?;
        let form = reqwest::multipart::Form::new()
            .text("name", clone_profile_name(payload.content_hash))
            .text("language", payload.language.to_owned())
            // `ref_text` is always sent, even as an empty string: Qwen
            // cloning needs a valid transcript, and the PC contract rejects
            // the legacy field name with 422 either way.
            .text("ref_text", payload.transcript.to_owned())
            .part("ref_audio", part);
        let builder = apply_auth(
            ctx.http.post(url(ctx, "profiles")?),
            ctx.settings,
            ctx.secret,
        )?;
        let response = builder.multipart(form).send().await.map_err(network)?;
        let value = json_response(response, ctx.secret.map(|s| s.as_str())).await?;
        // The VoiceStudio contract answers with the full profile object whose
        // remote id is the top-level `id` (the same value `voice_id` carries
        // in `GET /v1/audio/voices`). Older mocks/engines answered `voice_id`
        // only, so keep that as a compatibility fallback.
        let voice_id = ["id", "voice_id"]
            .into_iter()
            .filter_map(|key| value[key].as_str())
            .find(|s| !s.is_empty() && s.chars().count() <= 200)
            .ok_or_else(|| AdapterError::BadResponse(String::new()))?
            .to_owned();
        Ok(RemoteVoiceBinding {
            engines: engines(&value),
            remote_voice_id: voice_id,
            remote_file_id: None,
        })
    }
}

pub(crate) async fn synthesize_frozen(
    ctx: &ProviderCtx<'_>,
    r: SynthRequest<'_>,
    legacy: bool,
) -> Result<SynthOutput, AdapterError> {
    synthesize_packet(ctx, r, legacy, None).await
}

// A request-local seed or the new seed from an approved repair.
// It does not widen the provider option schema for presets or ordinary jobs.
pub(crate) struct Narration {
    pub seed: Option<i64>,
}
pub(crate) async fn synthesize_packet(
    ctx: &ProviderCtx<'_>,
    r: SynthRequest<'_>,
    legacy: bool,
    narration: Option<Narration>,
) -> Result<SynthOutput, AdapterError> {
    if let Some(mode) = &narration {
        if !matches!(engine(r.model_key), Engine::Cosy | Engine::Qwen)
            || mode
                .seed
                .is_some_and(|n| !crate::tts::planner::cosy::valid_seed(n))
        {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
    }
    if r.model_key.is_empty()
        || r.model_key.chars().count() > 200
        || r.voice_key.is_empty()
        || r.voice_key.chars().count() > 200
        || r.text.trim().is_empty()
        || r.text.chars().count() > 4000
    {
        return Err(AdapterError::InvalidRequest(String::new()));
    }
    let e = engine(r.model_key);
    if e == Engine::Vox && inline_control(r.text) {
        return Err(AdapterError::InvalidRequest(VOX_ERROR.into()));
    }
    if !legacy && !voice_allowed("voicestudio", r.model_key, r.voice_key) {
        return Err(AdapterError::InvalidRequest(
            "请为当前模型选择兼容声音。".into(),
        ));
    }
    let o = validate_options(r.model_key, &Value::Object(r.options.clone()), legacy)?;
    let mut body =
        json!({"model":r.model_key,"input":r.text,"voice":r.voice_key,"response_format":"mp3"});
    if legacy || e != Engine::Moss {
        body["language"] = o["language"].clone();
        body["speed"] = o.get("speed").cloned().unwrap_or(json!(1.0));
    }
    if let Some(v) = o
        .get("instructions")
        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
    {
        body["instructions"] = v.clone();
    }
    if let Some(seed) = narration.as_ref().and_then(|mode| mode.seed) {
        body["seed"] = json!(seed);
    }
    let record = if e == Engine::Omni {
        for key in ["num_step", "seed"] {
            if let Some(value) = o.get(key) {
                body[key] = value.clone();
            }
        }
        Some(omnivoice_request(&body))
    } else {
        None
    };
    // Read field presence from the final payload. Never log text, style,
    // upstream IDs or credentials. HTTP success cannot prove inference use.
    let fields = ["language", "speed", "instructions", "seed", "num_step"]
        .into_iter()
        .filter(|k| body.get(*k).is_some())
        .collect::<Vec<_>>();
    let response = request(ctx, "v1/audio/speech", Some(body)).await?;
    crate::worker_ops::log_raw(&format!(
        "VoiceStudio submitted fields={fields:?} upstream_confirmed=false"
    ));
    if let Some(record) = record {
        crate::worker_ops::log_raw(&format!("VoiceStudio omnivoice submitted: {record}"));
    }
    // A host reinstall or database reset can drop a lazily synced clone
    // profile. The worker invalidates the cached binding and re-registers
    // once; no upstream string crosses this boundary except the sanitized
    // 400 message described in `checked`.
    let response_status = response.status().as_u16();
    if matches!(response_status, 400 | 404) {
        let payload = bytes(response, 64 * 1024).await.unwrap_or_default();
        let value: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
        let code = value["error"]["code"]
            .as_str()
            .or_else(|| value["detail"]["code"].as_str())
            .unwrap_or("");
        return Err(if code == "voice_not_found" {
            AdapterError::VoiceNotFound {
                code: i64::from(response_status),
            }
        } else if response_status == 400 && e == Engine::Qwen && qwen_budget(code, &value) {
            AdapterError::QwenBudget
        } else if response_status == 400
            && (narration.is_some() || o.contains_key("num_step") || o.contains_key("seed"))
        {
            // Parameter errors can echo the entire request, including private text.
            AdapterError::InvalidRequest(
                "VoiceStudio 拒绝了请求，请检查推理参数和来源状态。".into(),
            )
        } else if response_status == 400 {
            // Permanent input failure (includes an exhausted prepaid
            // balance, which
            // is indistinguishable here): surface the sanitized engine
            // message instead of auto-retrying.
            AdapterError::InvalidRequest(
                upstream_message(&value)
                    .filter(|message| {
                        // Preserve balance errors while dropping request echoes.
                        ![
                            r.text,
                            r.voice_key,
                            o.get("instructions").and_then(Value::as_str).unwrap_or(""),
                        ]
                        .into_iter()
                        .any(|v| !v.is_empty() && message.contains(v))
                    })
                    .map(|m| sanitize_message(ctx.secret.map(|s| s.as_str()), m))
                    .unwrap_or_default(),
            )
        } else {
            AdapterError::InvalidRequest(String::new())
        });
    }
    let response = checked(response, false, ctx.secret.map(|s| s.as_str())).await?;
    // Speech POST requests a complete block. Even a decodable MP3 prefix
    // can pass the header and duration checks and be published as complete.
    if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(AdapterError::BadResponse(String::new()));
    }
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
    if !(mp3.starts_with(b"ID3") || mp3.len() >= 2 && mp3[0] == 0xff && mp3[1] & 0xe0 == 0xe0) {
        return Err(AdapterError::BadResponse(String::new()));
    }
    Ok(SynthOutput {
        mp3,
        duration_ms: None,
        char_timestamps: None,
    })
}

// Older VoiceStudio builds have a null code. Match only their exact diagnostic,
// never the generic invalid_request_error type or the input parameter alone.
fn qwen_budget(code: &str, value: &Value) -> bool {
    const LEGACY: &str = "Qwen3-TTS reached its generation budget before confirmed completion. Split the text or shorten the reference audio; the operator can configure VOICESTUDIO_QWEN_MAX_SEQ_LEN and VOICESTUDIO_QWEN_MAX_NEW_TOKENS.";
    code == "qwen_generation_budget_exhausted"
        || (code.is_empty() && upstream_message(value) == Some(LEGACY))
}

#[cfg(test)]
mod tests;
