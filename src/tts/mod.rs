pub mod segments;
pub mod adapters {
    pub mod fake;
    pub mod minimax;
    pub mod voicestudio;
    pub mod xai;
}
pub mod catalog;
pub(crate) mod demo;
pub mod factory;
pub(crate) mod presets;
pub mod registry;
pub mod routes;
pub mod schema;
pub mod secrets;
#[cfg(test)]
mod tests;
pub mod voice_meta;
use reqwest::Url;
use schema::OptionSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Minimax,
    Xai,
    VoiceStudio,
    Factory,
    Fake,
}
impl ProviderKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Minimax => "minimax",
            Self::Xai => "xai",
            Self::VoiceStudio => "voicestudio",
            Self::Factory => "factory",
            Self::Fake => "fake",
        }
    }
}
#[derive(Serialize)]
pub struct KindInfo {
    pub kind: ProviderKind,
    pub display_name: &'static str,
    pub default_base_url: &'static str,
    pub needs_secret: bool,
    pub allow_http: bool,
    pub default_max_concurrency: u32,
    pub default_chunk_chars: u32,
    pub max_chunk_chars: u32,
    pub default_timeout_s: u32,
    pub settings_schema: OptionSchema,
    pub reference_voice_policy: ReferenceVoicePolicy,
}
/// 声明来源支持的账号私有参考声音策略。入队和按需注册克隆声音均据此检查。
/// 策略为 `Unsupported` 时不会将参考声音送入合成。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ReferenceVoicePolicy {
    Unsupported,
    Supported {
        min_duration_ms: u64,
        max_duration_ms: u64,
        uses_transcript: bool,
    },
}
impl ReferenceVoicePolicy {
    /// 来源支持克隆时允许的原始录音时长范围。
    pub fn duration_window(&self) -> Option<(u64, u64)> {
        match self {
            Self::Supported {
                min_duration_ms,
                max_duration_ms,
                ..
            } => Some((*min_duration_ms, *max_duration_ms)),
            Self::Unsupported => None,
        }
    }
}
/// 注册一份个人参考声音所需的全部数据。录音使用已存的规范化 WAV，
/// `content_hash` 作为绑定指纹，用于生成确定且不含用户身份信息的远端名称。
pub struct ReferenceVoicePayload<'a> {
    pub audio: &'a [u8],
    pub language: &'a str,
    pub transcript: &'a str,
    pub duration_ms: u64,
    pub content_hash: &'a str,
}
/// 服务商为参考声音创建的远端克隆注册结果。
pub struct RemoteVoiceBinding {
    pub(crate) engines: Option<Vec<String>>,
    pub remote_voice_id: String,
    pub remote_file_id: Option<String>,
}
pub struct ProviderCtx<'a> {
    pub base_url: &'a Url,
    pub secret: Option<&'a Zeroizing<String>>,
    pub settings: &'a Value,
    pub http: &'a reqwest::Client,
}
pub struct Catalog {
    pub(crate) profiles: Vec<adapters::voicestudio::Profile>,
    pub warning: Option<&'static str>,
    pub models: Vec<ModelSpec>,
    pub voices: Vec<VoiceSpec>,
}
pub struct ModelSpec {
    pub model_key: String,
    pub display_name: String,
    pub capabilities: Capabilities,
    pub option_schema: OptionSchema,
    pub default_options: Map<String, Value>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub max_input_chars: u32,
    pub count_rule: CountRule,
    pub timestamps: TimestampKind,
    pub languages: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountRule {
    Chars,
    CjkDouble,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimestampKind {
    None,
    Char,
    Sentence,
}
#[derive(Clone)]
pub struct VoiceSpec {
    pub model_key: String,
    pub voice_key: String,
    pub display_name: String,
    pub language: Option<String>,
    pub gender: Option<String>,
    pub description: Option<String>,
    pub kind: VoiceKind,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceKind {
    Builtin,
    Cloned,
    Designed,
    Profile,
    Manual,
}
pub struct SynthRequest<'a> {
    pub model_key: &'a str,
    pub voice_key: &'a str,
    pub text: &'a str,
    pub options: &'a Map<String, Value>,
}
pub struct SynthOutput {
    pub mp3: Vec<u8>,
    pub duration_ms: Option<u64>,
    pub char_timestamps: Option<Vec<(u32, u32, u32)>>,
}
// Never derive Debug/Serialize for upstream errors: only safe_message crosses a boundary.
pub enum AdapterError {
    Auth(String),
    InvalidRequest(String),
    QwenBudget,
    RateLimited {
        retry_after_s: Option<u32>,
        message: String,
    },
    Unavailable(String),
    Offline(String),
    Timeout(String),
    BadResponse(String),
    /// 重新安装或平台回收后，远端可能已找不到克隆声音。后台任务使缓存绑定失效并重新注册一次。
    /// 再次缺失则任务失败，`code` 保留脱敏后的服务商业务码或 HTTP 状态码。
    VoiceNotFound {
        code: i64,
    },
}
impl AdapterError {
    pub fn health_status(&self) -> &'static str {
        match self {
            Self::Auth(_) => "auth_failed",
            Self::Offline(_) => "offline",
            _ => "error",
        }
    }
    /// 只有此消息可跨边界传递。部分服务对输入错误和预付余额问题均返回 400，
    /// 适配器可将引擎提示附在 `InvalidRequest` 上帮助排查。
    /// 必须先移除凭据与控制字符并限制长度，内容为空时使用通用提示。
    pub fn safe_message(&self) -> String {
        match self {
            Self::Auth(_) => "来源密钥无效".into(),
            Self::InvalidRequest(s) if !s.is_empty() => s.clone(),
            Self::InvalidRequest(_) => "来源不接受这些参数".into(),
            Self::QwenBudget => "Qwen3-TTS 在朗读完成前已达到生成上限。请缩短参考音频并同步更新逐字稿，或换用其他声音。".into(),
            Self::RateLimited { .. } => "来源请求过于频繁".into(),
            Self::Unavailable(_) => "来源暂时不可用".into(),
            Self::Offline(_) => "无法连接来源".into(),
            Self::Timeout(_) => "来源响应超时".into(),
            Self::BadResponse(_) => "来源返回内容无效".into(),
            Self::VoiceNotFound { .. } => "远端参考声音已失效，请重试生成".into(),
        }
    }
}
pub trait TtsAdapter {
    fn info(&self) -> &'static KindInfo;
    fn validate_settings(&self, settings: &Value) -> Result<(), String>;
    async fn discover(&self, ctx: &ProviderCtx<'_>) -> Result<Catalog, AdapterError>;
    async fn health(&self, ctx: &ProviderCtx<'_>) -> Result<(), AdapterError>;
    async fn synthesize(
        &self,
        ctx: &ProviderCtx<'_>,
        req: SynthRequest<'_>,
    ) -> Result<SynthOutput, AdapterError>;
    /// 向远端来源注册一份账号私有参考声音，返回克隆标识。`Unsupported` 来源沿用默认拒绝实现，
    /// 此组合会在入队时被拦截。
    async fn ensure_reference_voice(
        &self,
        _ctx: &ProviderCtx<'_>,
        _payload: &ReferenceVoicePayload<'_>,
    ) -> Result<RemoteVoiceBinding, AdapterError> {
        Err(AdapterError::InvalidRequest(String::new()))
    }
}
// Future variants are added together with their actual implementations, never registered placeholders.
pub enum Adapter {
    Fake(adapters::fake::FakeAdapter),
    Minimax(adapters::minimax::MinimaxAdapter),
    Xai(adapters::xai::XaiAdapter),
    VoiceStudio(adapters::voicestudio::VoiceStudioAdapter),
}
impl TtsAdapter for Adapter {
    fn info(&self) -> &'static KindInfo {
        match self {
            Self::Fake(a) => a.info(),
            Self::Minimax(a) => a.info(),
            Self::Xai(a) => a.info(),
            Self::VoiceStudio(a) => a.info(),
        }
    }
    fn validate_settings(&self, s: &Value) -> Result<(), String> {
        match self {
            Self::Fake(a) => a.validate_settings(s),
            Self::Minimax(a) => a.validate_settings(s),
            Self::Xai(a) => a.validate_settings(s),
            Self::VoiceStudio(a) => a.validate_settings(s),
        }
    }
    async fn discover(&self, c: &ProviderCtx<'_>) -> Result<Catalog, AdapterError> {
        match self {
            Self::Fake(a) => a.discover(c).await,
            Self::Minimax(a) => a.discover(c).await,
            Self::Xai(a) => a.discover(c).await,
            Self::VoiceStudio(a) => a.discover(c).await,
        }
    }
    async fn health(&self, c: &ProviderCtx<'_>) -> Result<(), AdapterError> {
        match self {
            Self::Fake(a) => a.health(c).await,
            Self::Minimax(a) => a.health(c).await,
            Self::Xai(a) => a.health(c).await,
            Self::VoiceStudio(a) => a.health(c).await,
        }
    }
    async fn synthesize(
        &self,
        c: &ProviderCtx<'_>,
        r: SynthRequest<'_>,
    ) -> Result<SynthOutput, AdapterError> {
        match self {
            Self::Fake(a) => a.synthesize(c, r).await,
            Self::Minimax(a) => a.synthesize(c, r).await,
            Self::Xai(a) => a.synthesize(c, r).await,
            Self::VoiceStudio(a) => a.synthesize(c, r).await,
        }
    }
    async fn ensure_reference_voice(
        &self,
        c: &ProviderCtx<'_>,
        p: &ReferenceVoicePayload<'_>,
    ) -> Result<RemoteVoiceBinding, AdapterError> {
        match self {
            Self::Fake(a) => a.ensure_reference_voice(c, p).await,
            Self::Minimax(a) => a.ensure_reference_voice(c, p).await,
            Self::Xai(a) => a.ensure_reference_voice(c, p).await,
            Self::VoiceStudio(a) => a.ensure_reference_voice(c, p).await,
        }
    }
}
pub mod chunker;
mod planner;
pub mod queue;
pub(crate) mod reading_ai;
pub mod worker;
