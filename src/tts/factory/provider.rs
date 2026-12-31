//! 语音工厂共用来源存储和显式的个人模型授权机制。它按整节处理，
//! 不通过 `TtsAdapter` 分块合成或注册声音。
use super::{input, Client, Error, Model};
use crate::{
    files::Files,
    http::ApiError,
    library::{internal, invalid},
    tts::{
        schema, worker::reference::content_hash, Capabilities, Catalog, CountRule, KindInfo,
        ModelSpec, ProviderKind, ReferenceVoicePolicy, TimestampKind,
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::sync::LazyLock;

const MODELS: [(Model, &str); 3] = [
    (Model::Qwen3Tts, "Qwen3-TTS"),
    (Model::CosyVoice3, "CosyVoice3"),
    (Model::BreezeTts2, "Breeze TTS 2"),
];
const CA_PATH: &str = "/run/secrets/taleshelf_factory_ca.pem";

pub static INFO: LazyLock<KindInfo> = LazyLock::new(|| KindInfo {
    kind: ProviderKind::Factory,
    display_name: "Speech Factory",
    default_base_url: "",
    needs_secret: true,
    allow_http: false,
    default_max_concurrency: 1,
    // Required legacy storage fields. Factory owns segmentation and timeouts.
    default_chunk_chars: 100,
    max_chunk_chars: 100,
    default_timeout_s: 300,
    settings_schema: serde_json::from_value(json!({"fields":[
        {"key":"use_custom_ca","label":"使用专属根证书","type":"boolean","default":false}
    ]}))
    .unwrap(),
    reference_voice_policy: ReferenceVoicePolicy::Supported {
        min_duration_ms: 3000,
        max_duration_ms: 30000,
        uses_transcript: true,
    },
});

pub fn options() -> schema::OptionSchema {
    serde_json::from_value(json!({"fields":[
        {"key":"speed","label":"语速","type":"number","default":1.0,"min":0.8,"max":1.3},
        {"key":"max_failed_char_percent","label":"未通过质检字数上限（%，留空采用服务设置）",
         "type":"number","default":null,"min":0,"max":100}
    ]}))
    .unwrap()
}

pub(crate) fn model(key: &str) -> Option<Model> {
    MODELS
        .into_iter()
        .map(|(model, _)| model)
        .find(|m| m.key() == key)
}

pub fn supported(key: &str) -> bool {
    model(key).is_some()
}

pub fn catalog() -> Catalog {
    Catalog {
        profiles: vec![],
        warning: None,
        voices: vec![],
        models: MODELS
            .into_iter()
            .map(|(model, name)| ModelSpec {
                model_key: model.key().into(),
                display_name: name.into(),
                capabilities: Capabilities {
                    max_input_chars: input::INPUT_LIMIT as u32,
                    count_rule: CountRule::Chars,
                    timestamps: TimestampKind::Sentence,
                    languages: vec!["zh".into()],
                },
                option_schema: options(),
                default_options: schema::validate(&options(), &json!({})).unwrap(),
            })
            .collect(),
    }
}

/// 在网址规范化可能消去凭据或点路径段之前，先校验原始输入。
pub fn origin(base: &str, exceptions: &str) -> Result<String, Error> {
    let (scheme, authority) = base.split_once("://").ok_or(Error::Configuration)?;
    let url = super::endpoint(base, exceptions)?;
    if !scheme.eq_ignore_ascii_case(url.scheme()) {
        return Err(Error::Configuration);
    }
    let (host, path) = authority.split_once('/').unwrap_or((authority, ""));
    if host.is_empty() || !matches!(path, "" | "v1" | "v1/") {
        return Err(Error::Configuration);
    }
    Ok(url.origin().ascii_serialization())
}

pub async fn client(
    base: &str,
    exceptions: &str,
    token: &str,
    settings: &Value,
) -> Result<Client, Error> {
    let target = Target::read(base, exceptions, settings).await?;
    target.client(exceptions, token)
}

pub(crate) struct Target {
    pub origin: String,
    ca: Option<Vec<u8>>,
}

impl Target {
    pub async fn read(base: &str, exceptions: &str, settings: &Value) -> Result<Self, Error> {
        let origin = origin(base, exceptions)?;
        let values =
            schema::validate(&INFO.settings_schema, settings).map_err(|_| Error::Configuration)?;
        let ca = if values["use_custom_ca"] == true {
            Some(
                tokio::fs::read(CA_PATH)
                    .await
                    .map_err(|_| Error::Configuration)?,
            )
        } else {
            None
        };
        Ok(Self { origin, ca })
    }

    pub fn fingerprint(&self) -> String {
        self.ca
            .as_ref()
            .map(|pem| format!("{:x}", Sha256::digest(pem)))
            .unwrap_or_default()
    }

    pub fn client(&self, exceptions: &str, token: &str) -> Result<Client, Error> {
        if token.chars().any(char::is_whitespace) {
            return Err(Error::Configuration);
        }
        Client::new(&self.origin, exceptions, token, self.ca.as_deref())
    }
}

/// 将这些字段与私有任务一并保存。派发前在写事务中重新比对全部选择。
/// 修改模型会递增 `provider_version`。
#[derive(PartialEq, Eq)]
pub struct Binding {
    pub owner_id: String,
    pub provider_id: String,
    pub provider_version: i64,
    pub model_id: String,
    pub model_key: String,
    pub reference_id: String,
    pub reference_version: i64,
    pub reference_hash: String,
}

/// 单独判断磁盘上的私有录音状态，与数据库授权分开。文件问题不表示用户主动变更。
/// 原用户仍持有已冻结的声音，不得因此撤权、删除或替换。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// 文件缺失或无法读取，可修复存储或从备份恢复。
    Missing,
    /// 文件存在，但其内容与保存此声音时记录的摘要不符。
    Damaged,
}

pub(crate) struct Recording {
    path: String,
    size: usize,
    pub digest: String,
}

impl Recording {
    pub(crate) fn cache_key(&self) -> (String, String) {
        (self.path.clone(), self.digest.clone())
    }
    /// 仅在准入、上传和发布时需要实际文件。
    pub async fn load(&self, files: &Files) -> Result<Vec<u8>, Fault> {
        use std::io::Read;
        let path = files.resolve(&self.path).map_err(|_| Fault::Missing)?;
        let size = self.size;
        let digest = self.digest.clone();
        tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(path).map_err(|_| Fault::Missing)?;
            let mut wav = Vec::new();
            file.take(size as u64 + 1)
                .read_to_end(&mut wav)
                .map_err(|_| Fault::Missing)?;
            if wav.len() != size
                || !input::valid_wav(&wav)
                || format!("{:x}", Sha256::digest(&wav)) != digest
            {
                return Err(Fault::Damaged);
            }
            Ok(wav)
        })
        .await
        .map_err(|_| Fault::Missing)?
    }
}

pub struct Authorized<R = Vec<u8>> {
    pub binding: Binding,
    pub model: input::Model,
    pub speed: f64,
    pub max_failed_char_percent: Option<f64>,
    pub transcript: String,
    pub wav: R,
}

/// 使用已认证用户或持久化的任务所有者，不能信任请求体中的所有者。准入时按编辑器版本校验，
/// 此后读取还须核对已存绑定。不查询公共声音或远端绑定。
pub async fn read(
    conn: &mut SqliteConnection,
    files: &Files,
    owner: &str,
    model_id: &str,
    reference_id: &str,
    reference_version: i64,
    expected: Option<&Binding>,
) -> Result<Authorized, ApiError> {
    let data = inspect(
        conn,
        owner,
        model_id,
        reference_id,
        reference_version,
        expected,
    )
    .await?;
    let wav = data.wav.load(files).await.map_err(|fault| match fault {
        Fault::Missing => internal("reference recording unavailable"),
        Fault::Damaged => invalid(),
    })?;
    Ok(Authorized {
        binding: data.binding,
        model: data.model,
        speed: data.speed,
        max_failed_char_percent: data.max_failed_char_percent,
        transcript: data.transcript,
        wav,
    })
}

/// 不读取磁盘，重新核对授权及冻结的声音标识。
pub(crate) async fn inspect(
    conn: &mut SqliteConnection,
    owner: &str,
    model_id: &str,
    reference_id: &str,
    reference_version: i64,
    expected: Option<&Binding>,
) -> Result<Authorized<Recording>, ApiError> {
    let row = sqlx::query(
        "SELECT p.id,p.version,m.model_key,m.default_options_json,
                r.file_path,r.byte_size,r.file_sha256,r.transcript,r.language
         FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
         JOIN reference_voices r ON r.id=? AND r.owner_id=? AND r.version=?
         JOIN users u ON u.id=r.owner_id AND u.active=1
         WHERE m.id=? AND m.present AND m.clone_enabled=1
           AND p.kind='factory' AND p.enabled AND p.secret_envelope IS NOT NULL
           AND r.language='zh' AND r.duration_ms BETWEEN 3000 AND 30000",
    )
    .bind(reference_id)
    .bind(owner)
    .bind(reference_version)
    .bind(model_id)
    .fetch_optional(conn)
    .await
    .map_err(internal)?
    .ok_or_else(invalid)?;
    let transcript: String = row.get("transcript");
    let digest: &str = row.get("file_sha256");
    let binding = Binding {
        owner_id: owner.into(),
        provider_id: row.get("id"),
        provider_version: row.get("version"),
        model_id: model_id.into(),
        model_key: row.get("model_key"),
        reference_id: reference_id.into(),
        reference_version,
        reference_hash: content_hash(digest, row.get("language"), &transcript),
    };
    if expected.is_some_and(|e| e != &binding) {
        return Err(invalid());
    }
    let model = model(&binding.model_key).ok_or_else(invalid)?;
    if let Some(diagnostic) = model.transcript_error(&transcript) {
        return Err(ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_VOICE_INELIGIBLE",
            super::diagnostic_message(&diagnostic),
            crate::http::RequestId,
        )
        .with_diagnostic(diagnostic.json(None, None)));
    }
    let defaults: Value =
        serde_json::from_str(row.get("default_options_json")).map_err(internal)?;
    let values = schema::validate(&options(), &defaults).map_err(|_| invalid())?;
    let path = format!("reference_voices/{owner}/{reference_id}.wav");
    let size: i64 = row.get("byte_size");
    if path != row.get::<&str, _>("file_path") || !(1..=input::INPUT_LIMIT as i64).contains(&size) {
        return Err(invalid());
    }
    Ok(Authorized {
        binding,
        model,
        transcript,
        wav: Recording {
            path,
            size: size as usize,
            digest: digest.into(),
        },
        speed: values["speed"].as_f64().ok_or_else(invalid)?,
        max_failed_char_percent: values
            .get("max_failed_char_percent")
            .and_then(Value::as_f64),
    })
}
