//! 由管理员维护并加密保存的外部转写配置。
pub(crate) mod openai;
mod routes;
use crate::{crypto::MasterKeyRing, tts::secrets};
pub use openai::wav;
pub use openai::OpenAiCompatibleTimestamper;
pub use openai::PROBE_TEXT;
pub use routes::rewrap;
pub use routes::routes;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection};
use zeroize::{Zeroize, Zeroizing};
pub const ID: &str = "5f351c9a-9878-45e1-88ab-f239846c62b6";
pub type Result<T> = std::result::Result<T, &'static str>;
#[cfg(test)]
mod tests;

#[derive(Clone, Serialize, Deserialize)]
pub struct View {
    pub generation_quality: bool,
    pub enabled: bool,
    pub endpoint_url: String,
    pub model: String,
    pub has_api_key: bool,
    pub segment_max_seconds: i64,
    pub timeout_seconds: i64,
    pub health_status: String,
    pub last_checked_at_ms: Option<i64>,
    pub last_latency_ms: Option<i64>,
    pub last_observation_id: Option<String>,
    pub last_test_at_ms: Option<i64>,
    pub last_test_result: Option<String>,
    pub version: i64,
}
/// 参考声音转写请求发出前，检查配置已启用、端点非空且没有未解除的鉴权失败。与对齐流程相同，
/// 仅 `auth_failed` 会提前终止。`offline` 或 `unknown` 状态仍尝试一次有超时限制的请求，
/// 便于服务恢复后自动更新状态。
pub fn transcribe_available(view: &View) -> bool {
    view.enabled && !view.endpoint_url.trim().is_empty() && view.health_status != "auth_failed"
}

pub struct Config {
    pub view: View,
    pub envelope: Option<Vec<u8>>,
    credential_id: Option<String>,
}
impl Config {
    pub async fn load(c: &mut SqliteConnection) -> std::result::Result<Self, sqlx::Error> {
        let r = sqlx::query("SELECT * FROM stt_settings WHERE singleton=1")
            .fetch_one(c)
            .await?;
        let envelope: Option<Vec<u8>> = r.get("secret_envelope");
        Ok(Self {
            credential_id: None,
            view: View {
                generation_quality: r.get("generation_quality"),
                enabled: r.get("enabled"),
                endpoint_url: r.get("endpoint_url"),
                model: r.get("model"),
                has_api_key: envelope.is_some(),
                segment_max_seconds: r.get("segment_max_seconds"),
                timeout_seconds: r.get("timeout_seconds"),
                health_status: r.get("health_status"),
                last_checked_at_ms: r.get("last_checked_at_ms"),
                last_latency_ms: r.get("last_latency_ms"),
                last_observation_id: r.get("last_observation_id"),
                last_test_at_ms: r.get("last_test_at_ms"),
                last_test_result: r.get("last_test_result"),
                version: r.get("version"),
            },
            envelope,
        })
    }
    // Route by purpose at the same revision used by the upload lease. Never
    // copy a shared OpenAI key into the editable local STT configuration.
    pub async fn routed(
        c: &mut SqliteConnection,
        purpose: &str,
    ) -> std::result::Result<Self, sqlx::Error> {
        let mut cfg = Self::load(c).await?;
        let r = sqlx::query("SELECT * FROM speech_stt WHERE purpose=? AND version=?")
            .bind(purpose)
            .bind(cfg.view.version)
            .fetch_one(c)
            .await?;
        cfg.view.enabled = r.get("enabled");
        cfg.view.model = r.get("model");
        cfg.view.endpoint_url = r.get("endpoint_url");
        cfg.view.health_status = r.get("health_status");
        cfg.envelope = r.get("secret_envelope");
        cfg.credential_id = r.get("credential_id");
        cfg.view.has_api_key = cfg.envelope.is_some();
        Ok(cfg)
    }
    pub fn official(&self) -> bool {
        self.credential_id.is_some()
    }
    pub fn secret(&self) -> Result<Option<Zeroizing<String>>> {
        self.envelope
            .as_ref()
            .map(|e| {
                let (id, kind) = match self.credential_id.as_deref() {
                    Some(id) => (id, "reading-ai"),
                    None => (ID, "stt"),
                };
                secrets::decrypt(
                    &ring()?,
                    uuid::Uuid::parse_str(id).map_err(|_| "stt key unavailable")?,
                    kind,
                    e,
                )
                .map_err(|_| "stt key unavailable")
            })
            .transpose()
    }
}
fn ring() -> Result<MasterKeyRing> {
    MasterKeyRing::load(std::path::Path::new(
        &std::env::var("TALESHELF_MASTER_KEYRING_PATH").map_err(|_| "stt key unavailable")?,
    ))
    .map_err(|_| "stt key unavailable")
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyAction {
    Keep,
    Replace,
    Clear,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    #[serde(default)]
    pub generation_quality: bool,
    pub enabled: bool,
    pub endpoint_url: String,
    pub model: String,
    pub api_key_action: KeyAction,
    #[serde(default, deserialize_with = "non_null")]
    pub api_key: Option<String>,
    pub segment_max_seconds: i64,
    pub timeout_seconds: i64,
}
fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
impl Drop for Edit {
    fn drop(&mut self) {
        if let Some(v) = &mut self.api_key {
            v.zeroize();
        }
    }
}
impl Edit {
    pub fn apply(&self, old: &Config) -> Result<Config> {
        if !(10..=300).contains(&self.segment_max_seconds)
            || !(15..=1800).contains(&self.timeout_seconds)
            || self.model.len() > 4096
            || self.model.chars().any(char::is_control)
            || ((self.enabled || !self.endpoint_url.is_empty())
                && (endpoint(&self.endpoint_url).is_err() || self.model.trim().is_empty()))
        {
            return Err("invalid stt settings");
        }
        let envelope = match self.api_key_action {
            KeyAction::Keep => {
                if self.api_key.is_some() {
                    return Err("invalid stt settings");
                }
                if old.envelope.is_some()
                    && !same_origin(&old.view.endpoint_url, &self.endpoint_url)
                {
                    return Err("stt credential decision required");
                }
                old.envelope.clone()
            }
            KeyAction::Clear => {
                if self.api_key.is_some() {
                    return Err("invalid stt settings");
                }
                None
            }
            KeyAction::Replace => {
                let key = self.api_key.as_deref().ok_or("invalid stt settings")?;
                if key.is_empty()
                    || key.len() > 4096
                    || key.trim() != key
                    || key.chars().any(char::is_control)
                {
                    return Err("invalid stt settings");
                }
                Some(
                    secrets::encrypt(&ring()?, uuid::Uuid::parse_str(ID).unwrap(), "stt", key)
                        .map_err(|_| "stt key unavailable")?,
                )
            }
        };
        Ok(Config {
            credential_id: None,
            view: View {
                generation_quality: self.generation_quality,
                enabled: self.enabled,
                endpoint_url: self.endpoint_url.clone(),
                model: self.model.clone(),
                has_api_key: envelope.is_some(),
                segment_max_seconds: self.segment_max_seconds,
                timeout_seconds: self.timeout_seconds,
                health_status: "unknown".into(),
                last_checked_at_ms: None,
                last_latency_ms: None,
                last_observation_id: None,
                last_test_at_ms: None,
                last_test_result: None,
                version: old.view.version,
            },
            envelope,
        })
    }
}
pub fn same_origin(a: &str, b: &str) -> bool {
    match (reqwest::Url::parse(a), reqwest::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}
pub async fn observe_alignment(
    c: &mut SqliteConnection,
    version: i64,
    started: i64,
    status: &str,
    latency: i64,
    _: bool,
) -> std::result::Result<bool, sqlx::Error> {
    if !sqlx::query_scalar::<_, bool>("SELECT service='local' FROM alignment_stt")
        .fetch_one(&mut *c)
        .await?
    {
        return Ok(false);
    }
    observe(c, version, started, status, latency, false).await
}
pub async fn observe(
    c: &mut SqliteConnection,
    version: i64,
    started: i64,
    status: &str,
    latency: i64,
    successful_saved_test: bool,
) -> std::result::Result<bool, sqlx::Error> {
    observe_with_id(
        c,
        version,
        started,
        status,
        latency,
        successful_saved_test,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
}
pub async fn observe_with_id(
    c: &mut SqliteConnection,
    version: i64,
    started: i64,
    status: &str,
    latency: i64,
    successful_saved_test: bool,
    observation_id: &str,
) -> std::result::Result<bool, sqlx::Error> {
    // Credential rejection is independent of connectivity observation ordering.
    // Only a newer successful saved probe (or changed config version) supersedes it.
    if status == "auth_failed" {
        let result=sqlx::query("UPDATE stt_settings SET health_status='auth_failed',auth_failed_at_ms=max(coalesce(auth_failed_at_ms,0),?),last_checked_at_ms=max(coalesce(last_checked_at_ms,0),?),last_latency_ms=?,last_observation_id=? WHERE singleton=1 AND version=? AND (last_successful_test_at_ms IS NULL OR last_successful_test_at_ms<=?)")
            .bind(started).bind(started).bind(latency).bind(observation_id).bind(version).bind(started).execute(c).await?;
        return Ok(result.rows_affected() > 0);
    }
    if successful_saved_test && status == "ok" {
        sqlx::query("UPDATE stt_settings SET last_successful_test_at_ms=max(coalesce(last_successful_test_at_ms,0),?) WHERE singleton=1 AND version=?").bind(started).bind(version).execute(&mut *c).await?;
    }
    let result=sqlx::query("UPDATE stt_settings SET connectivity_status=?,last_checked_at_ms=?,last_latency_ms=?,last_observation_id=? WHERE singleton=1 AND version=? AND (last_checked_at_ms IS NULL OR last_checked_at_ms<=?)")
        .bind(status).bind(started).bind(latency).bind(observation_id).bind(version).bind(started).execute(&mut *c).await?;
    sqlx::query("UPDATE stt_settings SET health_status=CASE WHEN auth_failed_at_ms IS NOT NULL AND coalesce(last_successful_test_at_ms,-1)<=auth_failed_at_ms THEN 'auth_failed' ELSE connectivity_status END WHERE singleton=1 AND version=?").bind(version).execute(c).await?;
    Ok(result.rows_affected() > 0)
}
pub fn allowed_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            !v.is_loopback()
                && !v.is_link_local()
                && !v.is_unspecified()
                && !v.is_multicast()
                && !v.is_broadcast()
                && v.octets()[0] != 0
                && v.octets()[0] < 224
                && v.octets() != [100, 100, 100, 200]
        }
        std::net::IpAddr::V6(v) => v
            .to_ipv4_mapped()
            .map(|v| allowed_ip(v.into()))
            .unwrap_or_else(|| {
                !v.is_loopback()
                    && !v.is_unspecified()
                    && !v.is_multicast()
                    && (v.segments()[0] & 0xffc0 != 0xfe80)
                    && v != "fd00:ec2::254".parse::<std::net::Ipv6Addr>().unwrap()
            }),
    }
}
pub fn endpoint(value: &str) -> Result<reqwest::Url> {
    let u = reqwest::Url::parse(value).map_err(|_| "invalid stt endpoint")?;
    let host = u
        .host_str()
        .ok_or("invalid stt endpoint")?
        .trim_matches(['[', ']']);
    if value.len() > 4096
        || !matches!(u.scheme(), "http" | "https")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || u.path() != "/v1/audio/transcriptions"
        || host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
        || host.ends_with(".localhost")
        || host.eq_ignore_ascii_case("metadata.google.internal")
        || (host
            .trim_end_matches('.')
            .eq_ignore_ascii_case("host.docker.internal")
            && std::env::var("TALESHELF_STT_ALLOW_DOCKER_HOST").as_deref() != Ok("1"))
        || host.parse().is_ok_and(|ip| !allowed_ip(ip))
    {
        return Err("invalid stt endpoint");
    }
    Ok(u)
}
#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_SPEECH_ADDR: std::net::SocketAddr;
}

/// 每次请求都解析域名。只要有一个地址不安全就拒绝整组结果，
/// 并在 HTTP 客户端固定通过校验的地址，防止 DNS 重绑定。
pub async fn client(u: &reqwest::Url, timeout: i64) -> Result<reqwest::Client> {
    let host = u
        .host_str()
        .ok_or("invalid stt endpoint")?
        .trim_matches(['[', ']']);
    #[cfg(test)]
    if host == "speech.fixture.invalid" {
        let addr = TEST_SPEECH_ADDR
            .try_with(|v| *v)
            .map_err(|_| "test address not installed")?;
        assert!(addr.ip().is_loopback());
        assert_eq!(u.port(), Some(addr.port()));
        return reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve(host, addr)
            .build()
            .map_err(|_| "test server unavailable");
    }
    let addresses: Vec<_> = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((
            host,
            u.port_or_known_default().ok_or("invalid stt endpoint")?,
        )),
    )
    .await
    .map_err(|_| "stt offline")?
    .map_err(|_| "stt offline")?
    .collect();
    if addresses.is_empty() {
        return Err("stt offline");
    }
    if addresses
        .iter()
        .any(|a| !allowed_ip(a.ip()) || std::net::UdpSocket::bind((a.ip(), 0)).is_ok())
    {
        return Err("invalid stt endpoint");
    }
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(timeout as u64))
        .resolve_to_addrs(host, &addresses)
        .build()
        .map_err(|_| "stt unavailable")
}
