#[cfg(test)]
mod lifecycle_tests;
mod voices;
use super::*;
use crate::{
    admin::users::require_admin,
    auth::AuthState,
    http::{ApiError, RequestId, StrictJson, StrictQuery},
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
    Json, Router,
};
use serde_json::json;
use sqlx::{sqlite::SqliteRow, Row, SqliteConnection};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
type Clients = Arc<tokio::sync::Mutex<HashMap<String, (i64, u64, reqwest::Client)>>>;
#[derive(Clone)]
pub struct TtsState {
    pub auth: AuthState,
    pub keyring: Option<PathBuf>,
    pub fake_enabled: bool,
    pub(crate) http_exceptions: String,
    pub files: Option<Arc<crate::files::Files>>,
    clients: Clients,
}
impl axum::extract::FromRef<TtsState> for AuthState {
    fn from_ref(s: &TtsState) -> Self {
        s.auth.clone()
    }
}
impl TtsState {
    pub fn new(auth: AuthState) -> Self {
        Self::configured(
            auth,
            std::env::var_os("TALESHELF_MASTER_KEYRING_PATH").map(PathBuf::from),
            std::env::var("TALESHELF_ENABLE_FAKE_TTS").as_deref() == Ok("1"),
        )
    }
    pub fn configured(auth: AuthState, keyring: Option<PathBuf>, fake_enabled: bool) -> Self {
        Self {
            auth,
            keyring,
            fake_enabled,
            http_exceptions: std::env::var("TALESHELF_TTS_ALLOW_HTTP_HOSTS").unwrap_or_default(),
            files: None,
            clients: Arc::default(),
        }
    }
    async fn client(
        &self,
        id: &str,
        version: i64,
        timeout: u64,
    ) -> Result<reqwest::Client, ApiError> {
        let clients = self.clients.lock().await;
        if let Some((current_version, current_timeout, client)) = clients.get(id) {
            if *current_version == version && *current_timeout == timeout {
                return Ok(client.clone());
            }
        }
        // A speculative config may borrow a committed client, but cannot publish one.
        registry::http_client(timeout).map_err(|_| ApiError::internal(RequestId))
    }
}
// Serialize cache publication/eviction with the successful provider commit.
async fn commit_provider(
    s: &TtsState,
    tx: sqlx::Transaction<'_, sqlx::Sqlite>,
    id: &str,
    version: i64,
    client: Option<(u64, reqwest::Client)>,
) -> Result<(), ApiError> {
    let mut clients = s.clients.lock().await;
    tx.commit().await.map_err(internal)?;
    if let Some((timeout, client)) = client {
        clients.insert(id.to_owned(), (version, timeout, client));
    } else {
        clients.remove(id);
    }
    Ok(())
}
fn invalid() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "VALIDATION_FAILED",
        "请检查来源、模型或声音设置",
        RequestId,
    )
}
fn missing() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "资源不存在", RequestId)
}
fn internal(_: sqlx::Error) -> ApiError {
    ApiError::internal(RequestId)
}
fn keyring_error() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "KEYRING_UNAVAILABLE",
        "密钥存储暂时不可用",
        RequestId,
    )
}
fn adapter(s: &TtsState, kind: ProviderKind) -> Result<Adapter, ApiError> {
    registry::adapter_with_enabled(kind, s.fake_enabled).ok_or_else(invalid)
}
pub(super) fn name(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}
pub(crate) fn condition(h: &HeaderMap, version: i64) -> Result<(), ApiError> {
    if !h.contains_key(header::IF_MATCH) {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
            "请先读取最新来源资料",
            RequestId,
        ));
    }
    let mut values = h.get_all(header::IF_MATCH).iter();
    if values.next().and_then(|v| v.to_str().ok()) != Some(format!("\"{version}\"").as_str())
        || values.next().is_some()
    {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "来源已更新，请刷新",
            RequestId,
        ));
    }
    Ok(())
}
pub(super) async fn provider(conn: &mut SqliteConnection, id: &str) -> Result<SqliteRow, ApiError> {
    sqlx::query("SELECT p.*,(SELECT count(*) FROM tts_models WHERE provider_id=p.id) AS model_count,(SELECT count(*) FROM tts_models WHERE provider_id=p.id AND present=1 AND CASE WHEN p.kind='factory' THEN p.enabled=1 AND clone_enabled=1 ELSE enabled=1 END) AS enabled_model_count,(SELECT count(*) FROM tts_presets WHERE provider_id=p.id AND enabled=1) AS enabled_preset_count FROM tts_providers p WHERE p.id=?").bind(id).fetch_optional(conn).await.map_err(internal)?.ok_or_else(missing)
}
pub(crate) fn provider_json(r: &SqliteRow) -> Value {
    json!({"id":r.get::<String,_>("id"),"kind":r.get::<String,_>("kind"),"kind_display_name":registry::info(serde_json::from_value(json!(r.get::<String,_>("kind"))).unwrap(),true).map(|a|a.display_name).unwrap_or("未知来源"),"label":r.get::<String,_>("label"),"base_url":r.get::<String,_>("base_url"),"has_secret":r.get::<Option<Vec<u8>>,_>("secret_envelope").is_some(),"settings":parse(r,"settings_json"),"max_concurrency":r.get::<i64,_>("max_concurrency"),"chunk_chars":r.get::<i64,_>("chunk_chars"),"request_timeout_s":r.get::<i64,_>("request_timeout_s"),"enabled":r.get::<bool,_>("enabled"),"health_status":r.get::<String,_>("health_status"),"health_message":r.get::<Option<String>,_>("health_message"),"health_checked_at_ms":r.get::<Option<i64>,_>("health_checked_at_ms"),"catalog_refreshed_at_ms":r.get::<Option<i64>,_>("catalog_refreshed_at_ms"),"catalog_error":r.get::<Option<String>,_>("catalog_error"),"model_count":r.get::<i64,_>("model_count"),"enabled_model_count":r.get::<i64,_>("enabled_model_count"),"enabled_preset_count":r.get::<i64,_>("enabled_preset_count"),"version":r.get::<i64,_>("version")})
}
fn parse(r: &SqliteRow, key: &str) -> Value {
    serde_json::from_str(r.get::<&str, _>(key)).expect("database JSON constraint")
}
fn supports_reference(kind: &str, key: &str) -> bool {
    if kind == "factory" {
        factory::provider::supported(key)
    } else {
        super::queue::cloning::supported(kind, key)
    }
}
fn model_json(r: &SqliteRow, kind: &str) -> Value {
    let mut caps = parse(r, "capabilities_json");
    let schema = if kind == "voicestudio" {
        let schema = adapters::voicestudio::options(r.get("model_key"));
        caps["languages"] = json!(adapters::voicestudio::languages(&schema));
        json!(schema)
    } else {
        parse(r, "option_schema_json")
    };
    let mut v = json!({"clone_enabled":r.get::<Option<bool>,_>("clone_enabled"),"clone_supported":supports_reference(kind,r.get("model_key")),"id":r.get::<String,_>("id"),"provider_id":r.get::<String,_>("provider_id"),"model_key":r.get::<String,_>("model_key"),"display_name":r.get::<String,_>("display_name"),"enabled":r.get::<bool,_>("enabled"),"present":r.get::<bool,_>("present"),"sort_order":r.get::<i64,_>("sort_order"),"default_voice_key":r.get::<Option<String>,_>("default_voice_key"),"capabilities":caps,"option_schema":schema,"default_options":parse(r,"default_options_json")});
    adapters::voicestudio::annotate(&mut v, kind, r.get("model_key"));
    v
}
fn response(status: StatusCode, v: Value) -> Response {
    (
        status,
        [(header::ETAG, format!("\"{}\"", v["version"]))],
        Json(v),
    )
        .into_response()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    kind: ProviderKind,
    label: String,
    #[serde(default, deserialize_with = "non_null")]
    base_url: Option<String>,
    secret: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    settings: Option<Value>,
    #[serde(default, deserialize_with = "non_null")]
    max_concurrency: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    chunk_chars: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    request_timeout_s: Option<u32>,
}
// RawValue preserves omitted vs null; other optional fields reject explicit null.
pub(super) fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
/// 区分 JSON 字段省略与显式 `null`。外层 `Option` 表示字段是否出现，内层表示其值。
/// `PUT /books/{id}/tts-defaults` 省略字段时保留原参考声音，显式传空则清除。
pub(crate) fn option_field<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default, deserialize_with = "non_null")]
    kind: Option<ProviderKind>,
    #[serde(default, deserialize_with = "non_null")]
    label: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    base_url: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    secret: Option<Box<serde_json::value::RawValue>>,
    #[serde(default, deserialize_with = "non_null")]
    settings: Option<Value>,
    #[serde(default, deserialize_with = "non_null")]
    max_concurrency: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    chunk_chars: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    request_timeout_s: Option<u32>,
    #[serde(default, deserialize_with = "non_null")]
    enabled: Option<bool>,
}
fn validate_provider(
    info: &KindInfo,
    label: &str,
    settings: &Value,
    concurrency: u32,
    chunk: u32,
    timeout: u32,
) -> Result<(), ApiError> {
    let valid_settings = if info.kind == ProviderKind::Factory {
        concurrency == 1 && schema::validate(&info.settings_schema, settings).is_ok()
    } else {
        registry::adapter_with_enabled(info.kind, true)
            .ok_or_else(invalid)?
            .validate_settings(settings)
            .is_ok()
    };
    if !name(label, 80)
        || !(1..=16).contains(&concurrency)
        || !(100..=info.max_chunk_chars).contains(&chunk)
        || !(10..=1800).contains(&timeout)
        || !valid_settings
    {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn encrypt_secret(s: &TtsState, id: &str, kind: &str, secret: &str) -> Result<Vec<u8>, ApiError> {
    if !name(secret, 4096) {
        return Err(invalid());
    }
    let ring = crate::crypto::MasterKeyRing::load(s.keyring.as_deref().ok_or_else(keyring_error)?)
        .map_err(|_| keyring_error())?;
    secrets::encrypt(
        &ring,
        uuid::Uuid::parse_str(id).map_err(|_| invalid())?,
        kind,
        secret,
    )
    .map_err(|_| keyring_error())
}
async fn kinds(State(s): State<TtsState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &headers, RequestId, false).await?;
    Ok(Json(json!(registry::kinds(s.fake_enabled))))
}
async fn list(State(s): State<TtsState>, h: HeaderMap) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let mut c = s.auth.pool.begin().await.map_err(internal)?;
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM tts_providers ORDER BY label,id")
        .fetch_all(&mut *c)
        .await
        .map_err(internal)?;
    let mut out = Vec::new();
    for id in ids {
        out.push(provider_json(&provider(&mut c, &id).await?));
    }
    Ok(Json(json!({"items":out})))
}
async fn detail(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let mut c = s.auth.pool.acquire().await.map_err(internal)?;
    Ok(response(
        StatusCode::OK,
        provider_json(&provider(&mut c, &id).await?),
    ))
}
async fn create(
    State(s): State<TtsState>,
    h: HeaderMap,
    StrictJson(mut input): StrictJson<Create>,
) -> Result<Response, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let info = registry::info(input.kind, s.fake_enabled).ok_or_else(invalid)?;
    if input.kind == ProviderKind::Factory
        && (input.chunk_chars.is_some()
            || input.request_timeout_s.is_some()
            || input.secret.is_none())
    {
        return Err(invalid());
    }
    let settings = input.settings.unwrap_or(json!({}));
    let concurrency = input
        .max_concurrency
        .unwrap_or(info.default_max_concurrency);
    let chunk = input.chunk_chars.unwrap_or(info.default_chunk_chars);
    let timeout = input.request_timeout_s.unwrap_or(info.default_timeout_s);
    validate_provider(info, &input.label, &settings, concurrency, chunk, timeout)?;
    let url = registry::base_url(
        input.kind,
        info.allow_http,
        input.base_url.as_deref().unwrap_or(info.default_base_url),
        &s.http_exceptions,
    )
    .map_err(|_| invalid())?;
    let id = uuid::Uuid::new_v4().to_string();
    let secret = input.secret.take().map(Zeroizing::new);
    let envelope = secret
        .as_deref()
        .map(|v| encrypt_secret(&s, &id, input.kind.key(), v))
        .transpose()?;
    let observation = probe(
        &s,
        ProbeConfig {
            version: 1,
            id: id.clone(),
            kind: input.kind,
            url: url.clone(),
            settings: settings.clone(),
            envelope: envelope.clone(),
            timeout: timeout as u64,
        },
        true,
    )
    .await?;
    let now = crate::auth::now_ms();
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,settings_json,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)").bind(&id).bind(input.kind.key()).bind(input.label.trim()).bind(url).bind(envelope).bind(settings.to_string()).bind(concurrency).bind(chunk).bind(timeout).bind(now).bind(now).execute(&mut *tx).await.map_err(internal)?;
    let client = observation.client.clone();
    apply_probe(&mut tx, &id, observation).await?;
    let value = provider_json(&provider(&mut tx, &id).await?);
    commit_provider(&s, tx, &id, 1, client).await?;
    Ok(response(StatusCode::CREATED, value))
}
struct ProbeConfig {
    version: i64,
    id: String,
    kind: ProviderKind,
    url: String,
    settings: Value,
    envelope: Option<Vec<u8>>,
    timeout: u64,
}
impl ProbeConfig {
    fn row(r: &SqliteRow) -> Result<Self, ApiError> {
        Ok(Self {
            version: r.get("version"),
            id: r.get("id"),
            kind: serde_json::from_value(json!(r.get::<String, _>("kind")))
                .map_err(|_| invalid())?,
            url: r.get("base_url"),
            settings: parse(r, "settings_json"),
            envelope: r.get("secret_envelope"),
            timeout: r.get::<i64, _>("request_timeout_s") as u64,
        })
    }
}
struct Observation {
    kind: ProviderKind,
    client: Option<(u64, reqwest::Client)>,
    status: &'static str,
    message: Option<String>,
    checked: i64,
    catalog: Option<Result<Catalog, String>>,
}
// No SQLite connection or transaction is held while adapters run.
async fn probe(s: &TtsState, config: ProbeConfig, refresh: bool) -> Result<Observation, ApiError> {
    let secret = if let Some(bytes) = config.envelope {
        let ring =
            crate::crypto::MasterKeyRing::load(s.keyring.as_deref().ok_or_else(keyring_error)?)
                .map_err(|_| keyring_error())?;
        Some(
            secrets::decrypt(
                &ring,
                uuid::Uuid::parse_str(&config.id).map_err(|_| invalid())?,
                config.kind.key(),
                &bytes,
            )
            .map_err(|_| keyring_error())?,
        )
    } else {
        None
    };
    if config.kind == ProviderKind::Factory {
        let client = factory::provider::client(
            &config.url,
            &s.http_exceptions,
            secret.as_deref().ok_or_else(invalid)?,
            &config.settings,
        )
        .await
        .map_err(|_| invalid())?;
        let (status, message) = match client.probe().await {
            Ok(()) => ("ok", "连接和鉴权正常，未检查模型安装情况"),
            Err(factory::Error::Http {
                status: 401 | 403, ..
            }) => ("auth_failed", "请检查来源密钥"),
            Err(factory::Error::Timeout | factory::Error::Transport) => ("offline", "无法连接来源"),
            Err(_) => ("error", "未收到预期的 Speech Factory 0.6 响应"),
        };
        return Ok(Observation {
            kind: config.kind,
            client: None,
            status,
            message: Some(message.into()),
            checked: crate::auth::now_ms(),
            catalog: refresh.then(|| Ok(factory::provider::catalog())),
        });
    }
    let a = adapter(s, config.kind)?;
    let url = Url::parse(&config.url).map_err(|_| invalid())?;
    let http = s.client(&config.id, config.version, config.timeout).await?;
    let ctx = ProviderCtx {
        base_url: &url,
        secret: secret.as_ref(),
        settings: &config.settings,
        http: &http,
    };
    let health = a.health(&ctx).await;
    let (status, message) = match &health {
        Ok(()) => ("ok", None),
        Err(e) => (e.health_status(), Some(e.safe_message())),
    };
    let catalog = if refresh {
        Some(match health {
            Ok(()) => a.discover(&ctx).await.map_err(|e| e.safe_message()),
            Err(_) if config.kind == ProviderKind::Minimax => {
                a.discover(&ctx).await.map_err(|e| e.safe_message())
            }
            Err(e) => Err(e.safe_message()),
        })
    } else {
        None
    };
    Ok(Observation {
        kind: config.kind,
        client: Some((config.timeout, http)),
        status,
        message,
        checked: crate::auth::now_ms(),
        catalog,
    })
}
async fn apply_probe(
    c: &mut SqliteConnection,
    id: &str,
    observation: Observation,
) -> Result<Option<catalog::RefreshResult>, ApiError> {
    sqlx::query("UPDATE tts_providers SET health_status=?,health_message=?,health_checked_at_ms=? WHERE id=?").bind(observation.status).bind(observation.message).bind(observation.checked).bind(id).execute(&mut *c).await.map_err(internal)?;
    match observation.catalog {
        Some(Ok(catalog)) => catalog::upsert(c, id, catalog)
            .await
            .map(Some)
            .map_err(internal),
        Some(Err(message)) => {
            sqlx::query("UPDATE tts_providers SET catalog_error=? WHERE id=?")
                .bind(message)
                .bind(id)
                .execute(c)
                .await
                .map_err(internal)?;
            Ok(None)
        }
        None => Ok(None),
    }
}
async fn current_probe(
    s: &TtsState,
    id: &str,
    refresh: bool,
) -> Result<(i64, Observation), ApiError> {
    let mut c = s.auth.pool.acquire().await.map_err(internal)?;
    let r = provider(&mut c, id).await?;
    let version = r.get("version");
    let config = ProbeConfig::row(&r)?;
    drop(c);
    Ok((version, probe(s, config, refresh).await?))
}
async fn unchanged(c: &mut SqliteConnection, id: &str, version: i64) -> Result<(), ApiError> {
    if provider(c, id).await?.get::<i64, _>("version") != version {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "来源已更新，请重试",
            RequestId,
        ));
    }
    Ok(())
}
async fn factory_idle(c: &mut SqliteConnection, id: &str) -> Result<(), ApiError> {
    let busy: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tts_factory_live WHERE provider_id=?1
        UNION ALL SELECT 1 FROM tts_factory_deletions WHERE provider_id=?1)",
    )
    .bind(id)
    .fetch_one(c)
    .await
    .map_err(internal)?;
    if busy {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "PROVIDER_IN_USE",
            "来源还有未完成或待清理的任务",
            RequestId,
        ));
    }
    Ok(())
}
async fn edit(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(mut input): StrictJson<Edit>,
) -> Result<Response, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let mut c = s.auth.pool.acquire().await.map_err(internal)?;
    let old = provider(&mut c, &id).await?;
    drop(c);
    condition(&h, old.get("version"))?;
    let kind: ProviderKind =
        serde_json::from_value(json!(old.get::<String, _>("kind"))).map_err(|_| invalid())?;
    if input.kind.is_some_and(|k| k != kind) {
        return Err(invalid());
    }
    let info = registry::info(kind, s.fake_enabled).ok_or_else(invalid)?;
    if kind == ProviderKind::Factory
        && (input.chunk_chars.is_some() || input.request_timeout_s.is_some())
    {
        return Err(invalid());
    }
    let label = input.label.unwrap_or_else(|| old.get("label"));
    let settings = input
        .settings
        .unwrap_or_else(|| parse(&old, "settings_json"));
    let concurrency = input
        .max_concurrency
        .unwrap_or(old.get::<i64, _>("max_concurrency") as u32);
    let chunk = input
        .chunk_chars
        .unwrap_or(old.get::<i64, _>("chunk_chars") as u32);
    let timeout = input
        .request_timeout_s
        .unwrap_or(old.get::<i64, _>("request_timeout_s") as u32);
    validate_provider(info, &label, &settings, concurrency, chunk, timeout)?;
    let old_url = old.get::<String, _>("base_url");
    let url = registry::base_url(
        kind,
        info.allow_http,
        input.base_url.as_deref().unwrap_or(&old_url),
        &s.http_exceptions,
    )
    .map_err(|_| invalid())?;
    let secret_changed = input.secret.is_some();
    let secret = if let Some(raw) = input.secret.take() {
        let value: Option<String> = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
        value
            .map(Zeroizing::new)
            .as_deref()
            .map(|v| encrypt_secret(&s, &id, kind.key(), v))
            .transpose()?
    } else {
        old.get("secret_envelope")
    };
    let target_changed = url != old_url
        || (kind == ProviderKind::Factory
            && (settings["use_custom_ca"] == true)
                != (parse(&old, "settings_json")["use_custom_ca"] == true));
    if kind == ProviderKind::Factory && (secret.is_none() || (target_changed && !secret_changed)) {
        return Err(invalid());
    }
    if kind == ProviderKind::Factory && target_changed {
        factory_idle(&mut *s.auth.pool.acquire().await.map_err(internal)?, &id).await?;
    }
    let observation = if secret_changed || target_changed {
        Some(
            probe(
                &s,
                ProbeConfig {
                    version: old.get::<i64, _>("version") + 1,
                    id: id.clone(),
                    kind,
                    url: url.clone(),
                    settings: settings.clone(),
                    envelope: secret.clone(),
                    timeout: timeout as u64,
                },
                true,
            )
            .await?,
        )
    } else {
        None
    };
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    condition(&h, provider(&mut tx, &id).await?.get("version"))?;
    if kind == ProviderKind::Factory {
        if target_changed {
            factory_idle(&mut tx, &id).await?;
        } else if secret_changed
            && input.enabled.unwrap_or(old.get("enabled"))
            && old.get::<bool, _>("enabled")
        {
            // A same-target credential rotation preserves the existing grant.
            // A changed CA file still fails the worker's fingerprint check.
            sqlx::query("UPDATE tts_factory_jobs SET provider_version=provider_version+1 WHERE provider_id=? AND provider_version=?
                AND job_id IN (SELECT job_id FROM tts_factory_live)")
                .bind(&id).bind(old.get::<i64,_>("version")).execute(&mut *tx).await.map_err(internal)?;
        }
    }
    sqlx::query("UPDATE tts_providers SET label=?,base_url=?,secret_envelope=?,settings_json=?,max_concurrency=?,chunk_chars=?,request_timeout_s=?,enabled=?,version=version+1,updated_at_ms=? WHERE id=?").bind(label.trim()).bind(&url).bind(secret).bind(settings.to_string()).bind(concurrency).bind(chunk).bind(timeout).bind(input.enabled.unwrap_or(old.get("enabled"))).bind(crate::auth::now_ms()).bind(&id).execute(&mut *tx).await.map_err(internal)?;
    let client = observation.as_ref().and_then(|o| o.client.clone());
    if let Some(observation) = observation {
        if apply_probe(&mut tx, &id, observation).await?.is_some() && kind != ProviderKind::Factory
        {
            let admin = crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
            super::demo::refresh(&mut tx, &admin.id, &id, s.files.as_deref()).await?;
        }
    }
    let value = provider_json(&provider(&mut tx, &id).await?);
    commit_provider(&s, tx, &id, old.get::<i64, _>("version") + 1, client).await?;
    Ok(response(StatusCode::OK, value))
}
async fn remove(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictQuery(impact): StrictQuery<super::presets::Delete>,
) -> Result<Response, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    condition(&h, provider(&mut tx, &id).await?.get("version"))?;
    factory_idle(&mut tx, &id).await?;
    // Hidden previews are disposable: the cascade revokes their leases and queues
    // their media for cleanup. Section jobs still require explicit queue control.
    let busy:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_jobs WHERE provider_id=? AND kind='section' AND status IN ('queued','running','retry_wait','paused'))").bind(&id).fetch_one(&mut *tx).await.map_err(internal)?;
    if busy {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "PROVIDER_IN_USE",
            "来源还有未完成的任务",
            RequestId,
        ));
    }
    let affected:Vec<String>=sqlx::query_scalar("SELECT d.book_id FROM book_tts_defaults d LEFT JOIN tts_presets t ON t.id=d.preset_id LEFT JOIN tts_models m ON m.id=d.model_id WHERE t.provider_id=? OR (d.preset_id IS NULL AND m.provider_id=?)").bind(&id).bind(&id).fetch_all(&mut *tx).await.map_err(internal)?;
    let count = affected.len() as i64;
    if (count > 0 && !impact.confirm) || (impact.confirm && impact.affected_books != Some(count)) {
        return Ok(Json(json!({"deleted":false,"affected_books":count})).into_response());
    }
    sqlx::query("DELETE FROM tts_providers WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM book_tts_defaults WHERE book_id IN (SELECT value FROM json_each(?))")
        .bind(serde_json::to_string(&affected).map_err(crate::library::internal)?)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    super::presets::repair_default(&mut tx).await?;
    commit_provider(&s, tx, &id, 0, None).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
async fn test(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let (version, observation) = current_probe(&s, &id, false).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    unchanged(&mut tx, &id, version).await?;
    let client = observation.client.clone();
    apply_probe(&mut tx, &id, observation).await?;
    let r = provider(&mut tx, &id).await?;
    let v = json!({"health_status":r.get::<String,_>("health_status"),"health_message":r.get::<Option<String>,_>("health_message")});
    commit_provider(&s, tx, &id, version, client).await?;
    Ok(Json(v))
}
async fn refresh(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let (version, observation) = current_probe(&s, &id, true).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let admin = crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    unchanged(&mut tx, &id, version).await?;
    let client = observation.client.clone();
    let kind = observation.kind;
    let result = apply_probe(&mut tx, &id, observation).await?;
    if result.is_some() && kind != ProviderKind::Factory {
        super::demo::refresh(&mut tx, &admin.id, &id, s.files.as_deref()).await?;
    }
    commit_provider(&s, tx, &id, version, client).await?;
    result.map(|r| Json(json!(r))).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "CATALOG_UNAVAILABLE",
            "目录刷新失败，请检查连接",
            RequestId,
        )
    })
}
async fn models(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let mut c = s.auth.pool.begin().await.map_err(internal)?;
    let provider = provider(&mut c, &id).await?;
    let rows = sqlx::query(
        "SELECT * FROM tts_models WHERE provider_id=? ORDER BY sort_order,display_name,id",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await
    .map_err(internal)?;
    let mut items = Vec::new();
    for row in rows {
        let mut v = model_json(&row, provider.get("kind"));
        v["model_demo"] = super::demo::default_demo(&mut c, &row, s.files.as_deref()).await?;
        items.push(v);
    }
    Ok(Json(json!({"items":items})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelEdit {
    #[serde(default, deserialize_with = "option_field")]
    clone_enabled: Option<Option<bool>>,
    #[serde(default, deserialize_with = "non_null")]
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "non_null")]
    display_name: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    sort_order: Option<i32>,
    #[serde(default, deserialize_with = "non_null")]
    default_options: Option<Value>,
    #[serde(default, deserialize_with = "non_null")]
    default_voice_key: Option<Value>,
}
async fn model_edit(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<ModelEdit>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let admin = crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    let r = sqlx::query("SELECT m.*,p.kind AS provider_kind FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id WHERE m.id=?")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    let factory = r.get::<&str, _>("provider_kind") == "factory";
    if factory
        && (!factory::provider::supported(r.get("model_key"))
            || input
                .default_voice_key
                .as_ref()
                .is_some_and(|v| !v.is_null()))
    {
        return Err(invalid());
    }
    if input.clone_enabled == Some(Some(true))
        && (!r.get::<bool, _>("present")
            || !supports_reference(r.get("provider_kind"), r.get("model_key")))
    {
        return Err(invalid());
    }
    if input.enabled == Some(true) && !r.get::<bool, _>("present") {
        return Err(invalid());
    }
    if input.display_name.as_ref().is_some_and(|v| !name(v, 200)) {
        return Err(invalid().with_field_errors(vec![schema::FieldError {
            key: "display_name".into(),
            message: "请填写不超过 200 个字符的显示名。",
        }]));
    }
    let display = input.display_name.unwrap_or_else(|| r.get("display_name"));
    let assign_voice = input.default_voice_key.is_some();
    let voice = match input.default_voice_key {
        None => r.get::<Option<String>, _>("default_voice_key"),
        Some(Value::Null) => None,
        Some(Value::String(v)) => Some(v),
        _ => return Err(invalid()),
    };
    if let Some(v) = voice.as_ref().filter(|_| assign_voice) {
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_voices WHERE provider_id=? AND (model_key='' OR model_key=?) AND voice_key=? AND present=1)").bind(r.get::<&str,_>("provider_id")).bind(r.get::<&str,_>("model_key")).bind(v).fetch_one(&mut *tx).await.map_err(internal)?;
        if !exists
            || !adapters::voicestudio::voice_allowed(r.get("provider_kind"), r.get("model_key"), v)
        {
            return Err(invalid());
        }
    }
    let options = if let Some(input) = input.default_options {
        let schema = schema::model(&r)?;
        Value::Object(schema::validate(&schema, &input).map_err(|mut errors| {
            for e in &mut errors {
                if !schema.fields.iter().any(|f| f.key == e.key) {
                    e.key = "default_options".into();
                }
            }
            schema::model_error(r.get("provider_kind"), errors)
        })?)
        .to_string()
    } else {
        r.get::<String, _>("default_options_json")
    };
    let row=sqlx::query("UPDATE tts_models SET clone_enabled=?,enabled=?,display_name=?,sort_order=?,default_voice_key=?,default_options_json=?,updated_at_ms=? WHERE id=? RETURNING *").bind(input.clone_enabled.unwrap_or(r.get("clone_enabled"))).bind(input.enabled.unwrap_or(r.get("enabled"))).bind(display.trim()).bind(input.sort_order.map(i64::from).unwrap_or(r.get("sort_order"))).bind(voice).bind(options).bind(crate::auth::now_ms()).bind(&id).fetch_one(&mut *tx).await.map_err(internal)?;
    if factory {
        sqlx::query("UPDATE tts_providers SET version=version+1,updated_at_ms=? WHERE id=?")
            .bind(crate::auth::now_ms())
            .bind(row.get::<&str, _>("provider_id"))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    } else if row.get::<bool, _>("enabled")
        && (!r.get::<bool, _>("enabled")
            || row.get::<Option<&str>, _>("default_voice_key")
                != r.get::<Option<&str>, _>("default_voice_key")
            || row.get::<&str, _>("default_options_json")
                != r.get::<&str, _>("default_options_json"))
    {
        super::demo::automatic(&mut tx, &admin.id, &id, s.files.as_deref()).await?;
    }
    let mut v = model_json(&row, r.get("provider_kind"));
    v["model_demo"] = super::demo::default_demo(&mut tx, &row, s.files.as_deref()).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
pub fn routes(auth: AuthState, files: Arc<crate::files::Files>) -> Router {
    let mut s = TtsState::new(auth);
    s.files = Some(files);
    routes_with(s)
}
pub fn routes_with(s: TtsState) -> Router {
    Router::new()
        .merge(super::presets::routes())
        .route("/api/v1/admin/tts/kinds", get(kinds))
        .route("/api/v1/admin/tts/providers", get(list).post(create))
        .route(
            "/api/v1/admin/tts/providers/{id}",
            get(detail).patch(edit).delete(remove),
        )
        .route("/api/v1/admin/tts/providers/{id}/test", post(test))
        .route("/api/v1/admin/tts/providers/{id}/refresh", post(refresh))
        .route("/api/v1/admin/tts/providers/{id}/models", get(models))
        .route("/api/v1/admin/tts/models/{id}", patch(model_edit))
        .route(
            "/api/v1/admin/tts/providers/{id}/voices",
            get(voices::list).post(voices::create),
        )
        .route("/api/v1/admin/tts/voices/{id}", delete(voices::remove))
        .route(
            "/api/v1/admin/tts/providers/{id}/voices/{voice_id}",
            patch(voices::edit_metadata),
        )
        .route(
            "/api/v1/admin/tts/models/{id}/voices",
            get(voices::preset_list),
        )
        .with_state(s)
}
