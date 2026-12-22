use crate::{
    auth::{self, AuthState, User},
    http::{ApiError, RequestId, StrictJson},
};
use axum::{
    extract::{Extension, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::Row;
fn invalid(id: RequestId, code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, message, id)
}
pub(crate) async fn require_admin(
    state: &AuthState,
    headers: &HeaderMap,
    id: RequestId,
    write: bool,
) -> Result<User, ApiError> {
    if write {
        state.origin.check(headers, id)?;
    }
    let session = auth::lookup(state, headers)
        .await
        .map_err(|_| ApiError::internal(id))?;
    validate_admin(session, headers, id, write)
}
pub(crate) async fn require_admin_in(
    connection: &mut sqlx::SqliteConnection,
    headers: &HeaderMap,
    id: RequestId,
    write: bool,
) -> Result<User, ApiError> {
    let session = auth::lookup_in(connection, headers)
        .await
        .map_err(|_| ApiError::internal(id))?;
    validate_admin(session, headers, id, write)
}
fn validate_admin(
    session: Option<auth::Session>,
    headers: &HeaderMap,
    id: RequestId,
    write: bool,
) -> Result<User, ApiError> {
    let session = session
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "请登录", id))?;
    if write {
        auth::check_csrf(&session, headers, id)?;
    }
    let user = session
        .user
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "请登录", id))?;
    if user.role != "admin" || user.must_change_password {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "没有权限",
            id,
        ));
    }
    Ok(user)
}
#[derive(Serialize)]
pub(crate) struct AdminUser {
    id: String,
    username: String,
    display_name: String,
    role: String,
    active: bool,
    must_change_password: bool,
    created_at_ms: i64,
    version: i64,
}
impl AdminUser {
    fn row(row: sqlx::sqlite::SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            role: row.try_get("role")?,
            active: row.try_get("active")?,
            must_change_password: row.try_get("must_change_password")?,
            created_at_ms: row.try_get("created_at_ms")?,
            version: row.try_get("version")?,
        })
    }
    fn response(self, status: StatusCode) -> Response {
        let etag = format!("\"{}\"", self.version);
        (status, [(header::ETAG, etag)], Json(self)).into_response()
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    username: String,
    display_name: String,
    role: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default, deserialize_with = "non_null")]
    display_name: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    role: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    active: Option<bool>,
}
fn non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reset {
    password: String,
}
fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control)
}
fn valid_role(s: &str) -> bool {
    matches!(s, "admin" | "user")
}
async fn list(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut tx = state
        .pool
        .begin()
        .await
        .map_err(|_| ApiError::internal(id))?;
    require_admin_in(&mut tx, &headers, id, false).await?;
    let rows = sqlx::query("SELECT * FROM users ORDER BY created_at_ms,id")
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| ApiError::internal(id))?;
    let items = rows
        .into_iter()
        .map(AdminUser::row)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ApiError::internal(id))?;
    tx.commit().await.map_err(|_| ApiError::internal(id))?;
    Ok(Json(serde_json::json!({"items":items})))
}
async fn create(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    headers: HeaderMap,
    StrictJson(input): StrictJson<Create>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers, id, true).await?;
    if !valid_name(&input.username)
        || !valid_name(&input.display_name)
        || !valid_role(&input.role)
        || !(12..=256).contains(&input.password.chars().count())
    {
        return Err(invalid(id, "VALIDATION_FAILED", "请检查账号、姓名和密码"));
    }
    let hash = state.hash_temporary_password(input.password, id).await?;
    let mut tx = state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| ApiError::internal(id))?;
    require_admin_in(&mut tx, &headers, id, true).await?;
    let normalized = input.username.trim().to_lowercase();
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE username_normalized=?)")
            .bind(&normalized)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| ApiError::internal(id))?;
    if exists {
        return Err(invalid(id, "USERNAME_EXISTS", "用户名已存在"));
    }
    let row=sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,must_change_password,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,1,?,?) RETURNING *").bind(uuid::Uuid::new_v4().to_string()).bind(input.username.trim()).bind(normalized).bind(input.display_name.trim()).bind(hash).bind(input.role).bind(auth::now_ms()).bind(auth::now_ms()).fetch_one(&mut *tx).await.map_err(|_|ApiError::internal(id))?;
    tx.commit().await.map_err(|_| ApiError::internal(id))?;
    Ok(AdminUser::row(row)
        .map_err(|_| ApiError::internal(id))?
        .response(StatusCode::CREATED))
}
async fn edit(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    Path(target): Path<String>,
    headers: HeaderMap,
    StrictJson(input): StrictJson<Edit>,
) -> Result<Response, ApiError> {
    let actor = require_admin(&state, &headers, id, true).await?;
    if input.display_name.as_ref().is_some_and(|s| !valid_name(s))
        || input.role.as_ref().is_some_and(|s| !valid_role(s))
    {
        return Err(invalid(id, "VALIDATION_FAILED", "请检查姓名和角色"));
    }
    let mut tx = state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| ApiError::internal(id))?;
    require_admin_in(&mut tx, &headers, id, true).await?;
    let row = sqlx::query("SELECT * FROM users WHERE id=?")
        .bind(&target)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ApiError::internal(id))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "用户不存在", id))?;
    let old = AdminUser::row(row).map_err(|_| ApiError::internal(id))?;
    if headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok())
        != Some(format!("\"{}\"", old.version).as_str())
    {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "用户资料已更新，请刷新",
            id,
        ));
    }
    let role = input.role.unwrap_or(old.role.clone());
    let active = input.active.unwrap_or(old.active);
    if !active && actor.id == target {
        return Err(invalid(id, "LAST_ADMIN", "不能停用自己的账号"));
    }
    if old.role == "admin" && old.active && (!active || role != "admin") {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM users WHERE role='admin' AND active=1")
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| ApiError::internal(id))?;
        if count <= 1 {
            return Err(invalid(id, "LAST_ADMIN", "必须保留一个启用的管理员"));
        }
    }
    let revoke = active != old.active || role != old.role;
    let row=sqlx::query("UPDATE users SET display_name=?,role=?,active=?,version=version+1,auth_version=auth_version+?,updated_at_ms=? WHERE id=? RETURNING *").bind(input.display_name.unwrap_or(old.display_name)).bind(role).bind(active).bind(i64::from(revoke)).bind(auth::now_ms()).bind(&target).fetch_one(&mut *tx).await.map_err(|_|ApiError::internal(id))?;
    if revoke {
        sqlx::query(
            "UPDATE auth_sessions SET revoked_at_ms=? WHERE user_id=? AND revoked_at_ms IS NULL",
        )
        .bind(auth::now_ms())
        .bind(target)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::internal(id))?;
    }
    tx.commit().await.map_err(|_| ApiError::internal(id))?;
    Ok(AdminUser::row(row)
        .map_err(|_| ApiError::internal(id))?
        .response(StatusCode::OK))
}
async fn reset(
    State(state): State<AuthState>,
    Extension(id): Extension<RequestId>,
    Path(target): Path<String>,
    headers: HeaderMap,
    StrictJson(input): StrictJson<Reset>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, &headers, id, true).await?;
    if !(12..=256).contains(&input.password.chars().count()) {
        return Err(invalid(id, "VALIDATION_FAILED", "密码须为 12–256 个字符"));
    }
    let hash = state.hash_temporary_password(input.password, id).await?;
    let mut tx = state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| ApiError::internal(id))?;
    require_admin_in(&mut tx, &headers, id, true).await?;
    let count=sqlx::query("UPDATE users SET password_hash=?,must_change_password=1,version=version+1,auth_version=auth_version+1,updated_at_ms=? WHERE id=?").bind(hash).bind(auth::now_ms()).bind(&target).execute(&mut *tx).await.map_err(|_|ApiError::internal(id))?.rows_affected();
    if count == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "用户不存在",
            id,
        ));
    }
    sqlx::query(
        "UPDATE auth_sessions SET revoked_at_ms=? WHERE user_id=? AND revoked_at_ms IS NULL",
    )
    .bind(auth::now_ms())
    .bind(target)
    .execute(&mut *tx)
    .await
    .map_err(|_| ApiError::internal(id))?;
    tx.commit().await.map_err(|_| ApiError::internal(id))?;
    Ok(StatusCode::NO_CONTENT)
}
pub fn routes() -> Router<AuthState> {
    Router::new()
        .route("/api/v1/admin/users", get(list).post(create))
        .route("/api/v1/admin/users/{id}", patch(edit))
        .route("/api/v1/admin/users/{id}/reset-password", post(reset))
}
