use super::*;
use crate::{crypto::MasterKeyRing, stt::KeyAction, tts::secrets};
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

const KIND: &str = "reading-ai";
const COLUMNS:&str="service,base_url,id,name,model,max_output_tokens,timeout_seconds,enabled,shared,version,repair_limit,secret_envelope IS NOT NULL AS has_api_key";

fn missing_key() -> ApiError {
    fail(
        StatusCode::UNPROCESSABLE_ENTITY,
        "READING_AI_KEY_REQUIRED",
        "请先填写该服务的 API 密钥",
    )
}
fn unavailable() -> ApiError {
    fail(
        StatusCode::SERVICE_UNAVAILABLE,
        "KEYRING_UNAVAILABLE",
        "密钥存储暂时不可用",
    )
}
fn ring() -> Result<MasterKeyRing, ApiError> {
    #[cfg(test)]
    if let Ok(path) = tests::RING.try_with(Clone::clone) {
        return MasterKeyRing::load(&path).map_err(|_| unavailable());
    }
    let path = std::env::var_os("TALESHELF_MASTER_KEYRING_PATH").ok_or_else(unavailable)?;
    MasterKeyRing::load(std::path::Path::new(&path)).map_err(|_| unavailable())
}
pub(super) fn valid_key(k: &str) -> bool {
    (1..=4096).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_graphic())
}
pub(super) fn valid_model(m: &str) -> bool {
    (1..=256).contains(&m.len())
        && !m.starts_with("sk-")
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
}
#[derive(Serialize, sqlx::FromRow)]
pub(in crate::tts) struct Profile {
    pub service: String,
    pub base_url: String,
    pub repair_limit: i64,
    pub id: String,
    pub name: String,
    pub model: String,
    pub max_output_tokens: i64,
    pub timeout_seconds: i64,
    pub enabled: bool,
    pub shared: bool,
    pub version: i64,
    pub has_api_key: bool,
}
#[derive(Serialize)]
pub(super) struct Choice {
    repair_limit: i64,
    id: String,
    name: String,
    model: String,
    recipient: String,
    version: i64,
    max_output_tokens: i64,
}
impl Profile {
    pub(super) fn choice(self) -> Choice {
        Choice {
            repair_limit: self.repair_limit,
            id: self.id,
            name: self.name,
            model: self.model,
            recipient: reqwest::Url::parse(&self.base_url)
                .map(|u| u.origin().ascii_serialization())
                .unwrap_or_default(),
            version: self.version,
            max_output_tokens: self.max_output_tokens,
        }
    }
}
pub(super) async fn list(c: &mut SqliteConnection) -> Result<Vec<Profile>, ApiError> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM reading_models ORDER BY name,id"
    ))
    .fetch_all(c)
    .await
    .map_err(internal)
}

#[derive(sqlx::FromRow)]
pub(in crate::tts) struct Connection {
    #[sqlx(flatten)]
    pub view: Profile,
    #[sqlx(rename = "secret_envelope")]
    envelope: Option<Vec<u8>>,
}
impl Connection {
    pub async fn load(c: &mut SqliteConnection, id: &str) -> Result<Self, ApiError> {
        sqlx::query_as(&format!(
            "SELECT {COLUMNS},secret_envelope FROM reading_models WHERE id=?"
        ))
        .bind(id)
        .fetch_optional(c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
    }
    pub async fn service(c: &mut SqliteConnection, service: &str) -> Result<Self, ApiError> {
        sqlx::query_as(&format!(
            "SELECT {COLUMNS},secret_envelope FROM reading_models WHERE service=? AND enabled"
        ))
        .bind(service)
        .fetch_optional(c)
        .await
        .map_err(internal)?
        .ok_or_else(stale)
    }
    pub fn key(&self) -> Result<Zeroizing<String>, ApiError> {
        self.envelope
            .as_ref()
            .map(|bytes| {
                secrets::decrypt(
                    &ring()?,
                    Uuid::parse_str(&self.view.id).map_err(internal)?,
                    KIND,
                    bytes,
                )
                .map_err(|_| unavailable())
            })
            .transpose()?
            .ok_or_else(missing_key)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    name: String,
    model: String,
    max_output_tokens: i64,
    timeout_seconds: i64,
    #[serde(default)]
    repair_limit: i64,
    enabled: bool,
    shared: bool,
    api_key_action: KeyAction,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    api_key: Option<String>,
}
impl Drop for Edit {
    fn drop(&mut self) {
        self.api_key.zeroize();
    }
}
impl Edit {
    pub async fn save(
        &self,
        c: &mut SqliteConnection,
        old: Option<Connection>,
    ) -> Result<Profile, ApiError> {
        let service = self.service.as_deref().unwrap_or("openai");
        let base = service_base(service, self.base_url.as_deref())?;
        if let Some(ref prior) = old {
            if prior.view.service != service
                || (matches!(self.api_key_action, KeyAction::Keep)
                    && prior.envelope.is_some()
                    && prior.view.base_url != base)
            {
                return Err(fail(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "CONNECTION_CHANGED",
                    "更换连接地址时必须重新填写或清除密钥",
                ));
            }
        } else if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM reading_models WHERE service=?)",
        )
        .bind(service)
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?
        {
            return Err(fail(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CONNECTION_EXISTS",
                "该服务已配置，请编辑现有连接",
            ));
        }
        if self.name.is_empty()
            || self.name != self.name.trim()
            || self.name.starts_with("sk-")
            || self.name.chars().any(char::is_control)
            || self.name.chars().count() > 64
            || !model_for(service, &self.model)
            || self.shared && !self.enabled
            || self.repair_limit != 0
            || !(128..=8192).contains(&self.max_output_tokens)
            || !(5..=300).contains(&self.timeout_seconds)
        {
            return Err(invalid());
        }
        let id = match &old {
            Some(a) => Uuid::parse_str(&a.view.id).map_err(internal)?,
            None => Uuid::new_v4(),
        };
        let envelope = match (&self.api_key_action, self.api_key.as_deref()) {
            (KeyAction::Clear, None) => None,
            (KeyAction::Keep, None) => old.and_then(|o| o.envelope),
            (KeyAction::Replace, Some(k)) if valid_key(k) => {
                Some(secrets::encrypt(&ring()?, id, KIND, k).map_err(|_| unavailable())?)
            }
            _ => return Err(invalid()),
        };
        if self.enabled && envelope.is_none() && service != "hanziflow" {
            return Err(missing_key());
        }
        let id = id.to_string();
        sqlx::query("INSERT INTO reading_models(id,name,model,max_output_tokens,timeout_seconds,secret_envelope,enabled,shared,repair_limit,service,base_url)
            VALUES (?,?,?,?,?,?,?,?,?,?,?)
            ON CONFLICT(id) DO UPDATE SET base_url=excluded.base_url,name=excluded.name,model=excluded.model,
            max_output_tokens=excluded.max_output_tokens,timeout_seconds=excluded.timeout_seconds,
            secret_envelope=excluded.secret_envelope,enabled=excluded.enabled,shared=excluded.shared,repair_limit=excluded.repair_limit,version=reading_models.version+1")
            .bind(&id).bind(&self.name).bind(&self.model)
            .bind(self.max_output_tokens).bind(self.timeout_seconds).bind(envelope)
            .bind(self.enabled).bind(self.shared).bind(self.repair_limit).bind(service).bind(base)
            .execute(&mut *c).await.map_err(internal)?;
        Ok(Connection::load(c, &id).await?.view)
    }
}

pub(crate) async fn rewrap(
    c: &mut SqliteConnection,
    ring: &MasterKeyRing,
) -> Result<(), Box<dyn std::error::Error>> {
    let rows = sqlx::query(
        "SELECT id,secret_envelope FROM reading_models WHERE secret_envelope IS NOT NULL",
    )
    .fetch_all(&mut *c)
    .await?;
    for row in rows {
        let key: &str = row.get("id");
        let id = Uuid::parse_str(key)?;
        let token = secrets::decrypt(ring, id, KIND, row.get("secret_envelope"))?;
        let bytes = secrets::encrypt(ring, id, KIND, &token)?;
        sqlx::query("UPDATE reading_models SET secret_envelope=? WHERE id=?")
            .bind(bytes)
            .bind(key)
            .execute(&mut *c)
            .await?;
    }
    Ok(())
}

pub(super) fn model_for(service: &str, model: &str) -> bool {
    match service {
        "local" | "deepseek" => {
            (1..=256).contains(&model.len())
                && !model.starts_with("sk-")
                && !model.contains("..")
                && model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-:/@+".contains(&b))
        }
        "openai" => valid_model(model),
        "hanziflow" => model == "hanziflow",
        _ => false,
    }
}
pub(super) fn service_base(service: &str, given: Option<&str>) -> Result<String, ApiError> {
    let input = given.map(|v| v.trim_end_matches('/'));
    match service {
        "openai" | "deepseek" => {
            let base = if service == "openai" {
                "https://api.openai.com/v1"
            } else {
                "https://api.deepseek.com"
            };
            if input.is_some_and(|s| s != base) {
                return Err(invalid());
            }
            Ok(base.into())
        }
        "local" | "hanziflow" => {
            let base = input.ok_or_else(invalid)?;
            if base.len() > 512
                || base.chars().any(|c| c.is_control() || c.is_whitespace())
                || base.contains(['?', '#', '@', '\\'])
            {
                return Err(invalid());
            }
            let mut url = reqwest::Url::parse(base).map_err(|_| invalid())?;
            let normalized = url.as_str().trim_end_matches('/').to_string();
            url.set_path("/v1/audio/transcriptions");
            crate::stt::endpoint(url.as_str()).map_err(|_| invalid())?;
            Ok(normalized)
        }
        _ => Err(invalid()),
    }
}
