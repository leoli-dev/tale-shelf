//! 会话与认证。令牌随机生成，仅保存 SHA-256 摘要。按会话派生 CSRF 令牌，
//! 使多个标签页可获得同一个值，服务端无需保存明文。
use crate::http::{ApiError, OriginPolicy, RequestId, StrictJson};
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    extract::{Extension, FromRequestParts, Query, Request, State},
    http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

const COOKIE: &str = "__Host-taleshelf";
const ANON_COOKIE: &str = "__Host-taleshelf-anon";
const ANON_MS: i64 = 15 * 60 * 1000;
const SESSION_MS: i64 = 12 * 60 * 60 * 1000;
const REMEMBER_MS: i64 = 30 * 24 * 60 * 60 * 1000;
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_millis() as i64
}
fn random_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
fn hash(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}
fn csrf(token: &str) -> String {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(token.as_bytes()).expect("HMAC accepts any key size");
    mac.update(b"taleshelf csrf v1");
    URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}
fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let mut found = None;
    for header in headers.get_all(header::COOKIE) {
        let header = header.to_str().ok()?;
        for pair in header.split(';') {
            let Some((key, value)) = pair.trim().split_once('=') else {
                continue;
            };
            if key == name {
                if found.is_some()
                    || value.len() != 43
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return None;
                }
                found = Some(value.to_owned());
            }
        }
    }
    found
}
fn cookie_header(name: &str, token: &str, max_age: i64) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{name}={token}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={max_age}"
    ))
    .expect("encoded cookie")
}
fn error(id: RequestId, status: StatusCode, code: &'static str, title: &'static str) -> ApiError {
    ApiError::new(status, code, title, id)
}
fn unauthorized(id: RequestId) -> ApiError {
    error(id, StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "请登录")
}
fn csrf_error(id: RequestId) -> ApiError {
    error(id, StatusCode::FORBIDDEN, "CSRF_INVALID", "请求验证失败")
}

#[derive(Clone)]
pub struct AuthState {
    pub(crate) pool: SqlitePool,
    pub(crate) origin: OriginPolicy,
    passwords: Arc<Semaphore>,
    attempts: Arc<Mutex<(Instant, u32)>>,
    dummy_hash: Arc<String>,
}
impl AuthState {
    pub fn new(pool: SqlitePool, origin: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let salt = SaltString::generate(&mut OsRng);
        let dummy_hash = Argon2::default()
            .hash_password(b"taleshelf dummy password", &salt)
            .map_err(|_| "cannot initialize password verifier")?
            .to_string();
        Ok(Self {
            pool,
            origin: OriginPolicy::new(origin)?,
            passwords: Arc::new(Semaphore::new(2)),
            attempts: Arc::new(Mutex::new((Instant::now(), 0))),
            dummy_hash: Arc::new(dummy_hash),
        })
    }
    fn allow_login(&self) -> bool {
        let mut window = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        if window.0.elapsed() >= Duration::from_secs(60) {
            *window = (Instant::now(), 0);
        }
        if window.1 >= 20 {
            return false;
        }
        window.1 += 1;
        true
    }
    pub(crate) async fn hash_temporary_password(
        &self,
        password: String,
        id: RequestId,
    ) -> Result<String, ApiError> {
        if !self.allow_login() {
            return Err(error(
                id,
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "请稍后重试",
            ));
        }
        let permit = self.passwords.clone().try_acquire_owned().map_err(|_| {
            error(
                id,
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "请稍后重试",
            )
        })?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let salt = SaltString::generate(&mut OsRng);
            Argon2::default()
                .hash_password(password.as_bytes(), &salt)
                .map(|hash| hash.to_string())
                .map_err(|_| ())
        })
        .await
        .map_err(|_| ApiError::internal(id))?
        .map_err(|_| ApiError::internal(id))
    }
}
#[derive(Clone, Serialize)]
pub(crate) struct User {
    pub(crate) id: String,
    username: String,
    display_name: String,
    pub(crate) role: String,
    active: bool,
    pub(crate) must_change_password: bool,
    created_at: String,
    updated_at: String,
    pub(crate) version: i64,
}
impl User {
    pub(crate) fn from_row(
        row: &sqlx::sqlite::SqliteRow,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let version: i64 = row.try_get("version")?;
        if !(1..=9_007_199_254_740_991_i64).contains(&version) {
            return Err("invalid user version".into());
        }
        Ok(Self {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            role: row.try_get("role")?,
            active: row.try_get("active")?,
            must_change_password: row.try_get("must_change_password")?,
            created_at: timestamp(row.try_get("created_at_ms")?),
            updated_at: timestamp(row.try_get("updated_at_ms")?),
            version,
        })
    }
}
#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) token: String,
    pub(crate) user: Option<User>,
    expires_at_ms: i64,
    csrf_hash: Vec<u8>,
}
#[derive(Serialize)]
struct SessionView {
    user: Option<User>,
    csrf_token: String,
    expires_at: String,
}
impl Session {
    fn view(&self) -> Result<SessionView, std::convert::Infallible> {
        Ok(SessionView {
            user: self.user.clone(),
            csrf_token: csrf(&self.token),
            expires_at: timestamp(self.expires_at_ms),
        })
    }
}
pub(crate) async fn lookup(
    state: &AuthState,
    headers: &HeaderMap,
) -> Result<Option<Session>, sqlx::Error> {
    lookup_cookie(state, headers, COOKIE).await
}

async fn login_context(
    state: &AuthState,
    headers: &HeaderMap,
) -> Result<Option<Session>, sqlx::Error> {
    // The primary slot still accepts previously issued sessions, including legacy anonymous ones.
    if let Some(session) = lookup(state, headers).await? {
        return Ok(Some(session));
    }
    Ok(lookup_cookie(state, headers, ANON_COOKIE)
        .await?
        .filter(|session| session.user.is_none()))
}

async fn lookup_cookie(
    state: &AuthState,
    headers: &HeaderMap,
    name: &str,
) -> Result<Option<Session>, sqlx::Error> {
    lookup_cookie_on(&state.pool, headers, name).await
}
pub(crate) async fn lookup_in(
    connection: &mut sqlx::SqliteConnection,
    headers: &HeaderMap,
) -> Result<Option<Session>, sqlx::Error> {
    lookup_cookie_on(connection, headers, COOKIE).await
}
async fn lookup_cookie_on<'e, E>(
    executor: E,
    headers: &HeaderMap,
    name: &str,
) -> Result<Option<Session>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let Some(token) = cookie(headers, name) else {
        return Ok(None);
    };
    let row = sqlx::query("SELECT s.id AS session_id,s.expires_at_ms,s.csrf_hash,s.user_id,u.id,u.username,u.display_name,u.role,u.active,u.must_change_password,u.created_at_ms,u.updated_at_ms,u.version FROM auth_sessions s LEFT JOIN users u ON u.id=s.user_id WHERE s.token_hash=? AND s.revoked_at_ms IS NULL AND s.expires_at_ms>? AND (s.user_id IS NULL OR (u.active=1 AND u.auth_version=s.auth_version))")
        .bind(hash(&token)).bind(now_ms()).fetch_optional(executor).await?;
    let Some(row) = row else { return Ok(None) };
    let user_id: Option<String> = row.try_get("user_id")?;
    let user = if user_id.is_some() {
        Some(User::from_row(&row).map_err(|e| sqlx::Error::Protocol(e.to_string()))?)
    } else {
        None
    };
    Ok(Some(Session {
        id: row.try_get("session_id")?,
        token,
        user,
        expires_at_ms: row.try_get("expires_at_ms")?,
        csrf_hash: row.try_get("csrf_hash")?,
    }))
}
async fn create_anonymous(state: &AuthState) -> Result<Session, sqlx::Error> {
    let token = random_token();
    let csrf_hash = hash(&csrf(&token));
    let now = now_ms();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO auth_sessions(id,token_hash,csrf_hash,created_at_ms,expires_at_ms) VALUES(?,?,?,?,?)").bind(&id).bind(hash(&token)).bind(&csrf_hash).bind(now).bind(now + ANON_MS).execute(&state.pool).await?;
    Ok(Session {
        id,
        token,
        user: None,
        expires_at_ms: now + ANON_MS,
        csrf_hash,
    })
}
pub(crate) fn check_csrf(
    session: &Session,
    headers: &HeaderMap,
    id: RequestId,
) -> Result<(), ApiError> {
    let mut values = headers.get_all("x-csrf-token").iter();
    let token = values
        .next()
        .ok_or_else(|| csrf_error(id))?
        .to_str()
        .map_err(|_| csrf_error(id))?;
    if values.next().is_some()
        || token.len() != 43
        || !bool::from(hash(token).as_slice().ct_eq(&session.csrf_hash))
    {
        return Err(csrf_error(id));
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    username: String,
    password: String,
    #[serde(default)]
    remember: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChange {
    current_password: String,
    new_password: String,
}
fn normalize_username(username: &str) -> String {
    username.to_lowercase()
}
#[derive(Deserialize)]
struct SessionQuery {
    initialize: Option<bool>,
}

async fn session(
    Query(query): Query<SessionQuery>,
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (session, fresh) = match login_context(&state, &headers)
        .await
        .map_err(|_| ApiError::internal(id))?
    {
        Some(s) => (s, false),
        None if query.initialize == Some(false) => {
            return Ok(StatusCode::NO_CONTENT.into_response())
        }
        None => (
            create_anonymous(&state)
                .await
                .map_err(|_| ApiError::internal(id))?,
            true,
        ),
    };
    let mut response = Json(session.view().map_err(|_| ApiError::internal(id))?).into_response();
    if fresh {
        response.headers_mut().insert(
            header::SET_COOKIE,
            cookie_header(ANON_COOKIE, &session.token, ANON_MS / 1000),
        );
    }
    Ok(response)
}
async fn login(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    headers: HeaderMap,
    StrictJson(input): StrictJson<Login>,
) -> Result<Response, ApiError> {
    state.origin.check(&headers, id)?;
    let session = login_context(&state, &headers)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| csrf_error(id))?;
    if session.user.is_some() {
        return Err(error(
            id,
            StatusCode::CONFLICT,
            "SESSION_CONFLICT",
            "请先退出登录",
        ));
    }
    check_csrf(&session, &headers, id)?;
    if input.username.chars().count() > 64
        || input.password.is_empty()
        || input.password.chars().count() > 256
    {
        return Err(error(
            id,
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "请求数据无效",
        ));
    }
    if !state.allow_login() {
        return Err(error(
            id,
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "请稍后重试",
        ));
    }
    let permit = state.passwords.clone().try_acquire_owned().map_err(|_| {
        error(
            id,
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "请稍后重试",
        )
    })?;
    let row = sqlx::query(
        "SELECT id,password_hash,auth_version FROM users WHERE username_normalized=? AND active=1",
    )
    .bind(normalize_username(&input.username))
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ApiError::internal(id))?;
    let password_hash: String = row
        .as_ref()
        .map(|r| r.try_get("password_hash"))
        .transpose()
        .map_err(|_| ApiError::internal(id))?
        .unwrap_or_else(|| (*state.dummy_hash).clone());
    let remember = input.remember;
    let ok = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        PasswordHash::new(&password_hash)
            .ok()
            .is_some_and(|parsed| {
                Argon2::default()
                    .verify_password(input.password.as_bytes(), &parsed)
                    .is_ok()
            })
    })
    .await
    .map_err(|_| ApiError::internal(id))?;
    let Some(row) = row.filter(|_| ok) else {
        return Err(error(
            id,
            StatusCode::UNAUTHORIZED,
            "INVALID_CREDENTIALS",
            "用户名或密码错误",
        ));
    };
    let user_id: String = row.try_get("id").map_err(|_| ApiError::internal(id))?;
    let auth_version: i64 = row
        .try_get("auth_version")
        .map_err(|_| ApiError::internal(id))?;
    let token = random_token();
    let now = now_ms();
    let lifetime = if remember { REMEMBER_MS } else { SESSION_MS };
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| ApiError::internal(id))?;
    let revoked = sqlx::query("UPDATE auth_sessions SET revoked_at_ms=? WHERE id=? AND user_id IS NULL AND revoked_at_ms IS NULL AND expires_at_ms>?").bind(now).bind(&session.id).bind(now).execute(&mut *tx).await.map_err(|_| ApiError::internal(id))?.rows_affected();
    if revoked != 1 {
        return Err(csrf_error(id));
    }
    let new_id = uuid::Uuid::new_v4().to_string();
    let inserted = sqlx::query("INSERT INTO auth_sessions(id,user_id,token_hash,csrf_hash,auth_version,created_at_ms,expires_at_ms) SELECT ?,id,?,?,auth_version,?,? FROM users WHERE id=? AND active=1 AND auth_version=?")
        .bind(&new_id).bind(hash(&token)).bind(hash(&csrf(&token))).bind(now).bind(now+lifetime).bind(&user_id).bind(auth_version).execute(&mut *tx).await.map_err(|_| ApiError::internal(id))?.rows_affected();
    if inserted != 1 {
        return Err(unauthorized(id));
    }
    tx.commit().await.map_err(|_| ApiError::internal(id))?;
    let mut new_headers = HeaderMap::new();
    new_headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{COOKIE}={token}")).expect("cookie"),
    );
    let current = lookup(&state, &new_headers)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| unauthorized(id))?;
    let mut response = Json(current.view().map_err(|_| ApiError::internal(id))?).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        cookie_header(COOKIE, &token, lifetime / 1000),
    );
    if cookie(&headers, ANON_COOKIE).is_some() {
        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie_header(ANON_COOKIE, "", 0));
    }
    Ok(response)
}
async fn logout(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    state.origin.check(&headers, id)?;
    let session = lookup(&state, &headers)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| unauthorized(id))?;
    if session.user.is_none() {
        return Err(unauthorized(id));
    }
    check_csrf(&session, &headers, id)?;
    let revoked = sqlx::query(
        "UPDATE auth_sessions SET revoked_at_ms=? WHERE id=? AND revoked_at_ms IS NULL",
    )
    .bind(now_ms())
    .bind(&session.id)
    .execute(&state.pool)
    .await
    .map_err(|_| ApiError::internal(id))?;
    if revoked.rows_affected() != 1 {
        return Err(unauthorized(id));
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie_header(COOKIE, "", 0));
    Ok(response)
}

struct PasswordSnapshot {
    user_id: String,
    session_id: String,
    auth_version: i64,
    password_hash: String,
    expires_at_ms: i64,
}

async fn commit_password_change(
    pool: &SqlitePool,
    snapshot: &PasswordSnapshot,
    new_hash: &str,
    token: &str,
    now: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // The compare-and-swap also rechecks the exact current session and expiry.
    // A concurrent reset, logout, disable or change invalidates this update.
    let changed = sqlx::query("UPDATE users SET password_hash=?,must_change_password=0,version=version+1,auth_version=auth_version+1,updated_at_ms=? WHERE id=? AND active=1 AND auth_version=? AND password_hash=? AND version < ? AND auth_version < 9223372036854775807 AND EXISTS (SELECT 1 FROM auth_sessions s WHERE s.id=? AND s.user_id=users.id AND s.auth_version=users.auth_version AND s.revoked_at_ms IS NULL AND s.expires_at_ms=? AND s.expires_at_ms>?)")
        .bind(new_hash).bind(now).bind(&snapshot.user_id).bind(snapshot.auth_version).bind(&snapshot.password_hash).bind(9_007_199_254_740_991_i64).bind(&snapshot.session_id).bind(snapshot.expires_at_ms).bind(now).execute(&mut *tx).await?.rows_affected();
    if changed != 1 {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE auth_sessions SET revoked_at_ms=? WHERE user_id=? AND revoked_at_ms IS NULL",
    )
    .bind(now)
    .bind(&snapshot.user_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,token_hash,csrf_hash,auth_version,created_at_ms,expires_at_ms) VALUES(?,?,?,?,?,?,?)")
        .bind(uuid::Uuid::new_v4().to_string()).bind(&snapshot.user_id).bind(hash(token)).bind(hash(&csrf(token))).bind(snapshot.auth_version + 1).bind(now).bind(snapshot.expires_at_ms).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}

async fn change_password(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    headers: HeaderMap,
    StrictJson(input): StrictJson<PasswordChange>,
) -> Result<Response, ApiError> {
    state.origin.check(&headers, id)?;
    let session = lookup(&state, &headers)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| unauthorized(id))?;
    let user = session.user.as_ref().ok_or_else(|| unauthorized(id))?;
    check_csrf(&session, &headers, id)?;
    if input.current_password.chars().count() > 256
        || !(12..=256).contains(&input.new_password.chars().count())
    {
        return Err(error(
            id,
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "请求数据无效",
        ));
    }
    if !state.allow_login() {
        return Err(error(
            id,
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "请稍后重试",
        ));
    }
    let permit = state.passwords.clone().try_acquire_owned().map_err(|_| {
        error(
            id,
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "请稍后重试",
        )
    })?;
    let user_id: String = user.id.clone();
    let row = sqlx::query("SELECT password_hash,auth_version FROM users WHERE id=? AND active=1")
        .bind(&user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| unauthorized(id))?;
    let snapshot = PasswordSnapshot {
        user_id,
        session_id: session.id,
        auth_version: row
            .try_get("auth_version")
            .map_err(|_| ApiError::internal(id))?,
        password_hash: row
            .try_get("password_hash")
            .map_err(|_| ApiError::internal(id))?,
        expires_at_ms: session.expires_at_ms,
    };
    let old_hash = snapshot.password_hash.clone();
    let verified_hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let parsed = PasswordHash::new(&old_hash).map_err(|_| ())?;
        if Argon2::default()
            .verify_password(input.current_password.as_bytes(), &parsed)
            .is_err()
        {
            return Ok(None);
        }
        let salt = SaltString::generate(&mut OsRng);
        let hash = Argon2::default()
            .hash_password(input.new_password.as_bytes(), &salt)
            .map_err(|_| ())?
            .to_string();
        Ok::<_, ()>(Some(hash))
    })
    .await
    .map_err(|_| ApiError::internal(id))?
    .map_err(|_| ApiError::internal(id))?;
    let Some(new_hash) = verified_hash else {
        return Err(error(
            id,
            StatusCode::UNAUTHORIZED,
            "INVALID_CREDENTIALS",
            "当前密码错误",
        ));
    };
    let token = random_token();
    let now = now_ms();
    if !commit_password_change(&state.pool, &snapshot, &new_hash, &token, now)
        .await
        .map_err(|_| ApiError::internal(id))?
    {
        return Err(error(
            id,
            StatusCode::CONFLICT,
            "SESSION_CONFLICT",
            "会话已更改，请重新登录",
        ));
    }
    let mut new_headers = HeaderMap::new();
    new_headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{COOKIE}={token}")).expect("cookie"),
    );
    let current = lookup(&state, &new_headers)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| unauthorized(id))?;
    let mut response = Json(current.view().map_err(|_| ApiError::internal(id))?).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        cookie_header(COOKIE, &token, (snapshot.expires_at_ms - now) / 1000),
    );
    Ok(response)
}
/// 根据会话确认资源归属，阻止尚未完成强制改密的账号访问。
#[derive(Clone)]
pub struct Authenticated {
    user: User,
}
impl<S> FromRequestParts<S> for Authenticated
where
    AuthState: axum::extract::FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        use axum::extract::FromRef;
        let id = *parts.extensions.get::<RequestId>().expect("API middleware");
        let auth = AuthState::from_ref(state);
        let session = lookup(&auth, &parts.headers)
            .await
            .map_err(|_| ApiError::internal(id))?
            .ok_or_else(|| unauthorized(id))?;
        let user = session.user.ok_or_else(|| unauthorized(id))?;
        if user.must_change_password {
            return Err(error(
                id,
                StatusCode::FORBIDDEN,
                "PASSWORD_CHANGE_REQUIRED",
                "请先修改密码",
            ));
        }
        Ok(Self { user })
    }
}
async fn me(auth: Authenticated) -> Response {
    let mut response = Json(&auth.user).into_response();
    response.headers_mut().insert(
        header::ETAG,
        HeaderValue::from_str(&format!("\"{}\"", auth.user.version)).expect("numeric ETag"),
    );
    response
}
pub fn routes(state: AuthState) -> Router {
    Router::new()
        .route("/api/v1/auth/session", get(session))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/password", post(change_password))
        .route("/api/v1/me", get(me))
        .merge(crate::admin::users::routes())
        .merge(crate::admin::appearance::routes())
        .with_state(state)
}

pub async fn force_change_gate(
    State(state): State<AuthState>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if (path == "/api" || path.starts_with("/api/"))
        && !matches!(
            path,
            "/api/v1/health/live"
                | "/api/v1/auth/session"
                | "/api/v1/auth/logout"
                | "/api/v1/auth/password"
        )
    {
        let id = *request
            .extensions()
            .get::<RequestId>()
            .expect("API middleware");
        let bound_read = matches!(
            *request.method(),
            axum::http::Method::GET | axum::http::Method::HEAD
        ) && request.headers().contains_key("x-csrf-token");
        match lookup(&state, request.headers()).await {
            Ok(None) if bound_read => return unauthorized(id).into_response(),
            Ok(Some(session)) => {
                if bound_read {
                    if session.user.is_none() {
                        return unauthorized(id).into_response();
                    }
                    if let Err(error) = check_csrf(&session, request.headers(), id) {
                        return error.into_response();
                    }
                }
                if session
                    .user
                    .as_ref()
                    .is_some_and(|user| user.must_change_password)
                {
                    return error(
                        id,
                        StatusCode::FORBIDDEN,
                        "PASSWORD_CHANGE_REQUIRED",
                        "请先修改密码",
                    )
                    .into_response();
                }
            }
            Err(_) => return ApiError::internal(id).into_response(),
            _ => {}
        }
    }
    next.run(request).await
}

fn timestamp(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .expect("valid timestamp")
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

mod cli;
pub use cli::{bootstrap, bootstrap_from_config, reset_local_admin_password, stdin_password};
