pub(crate) mod access;
mod books;
mod chapters;
pub mod cover_decoder;
pub mod cover_image;
mod covers;
pub(crate) mod import;
mod ordering;
mod revisions;
mod sections;
mod trash;
pub(crate) mod views;

use crate::{auth, error::ApiError, files::Files, http::RequestId};
use axum::{
    extract::DefaultBodyLimit,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, Transaction};
use std::sync::Arc;
pub(super) type Tx<'a> = Transaction<'a, Sqlite>;
pub(super) type Result<T> = std::result::Result<T, ApiError>;
#[derive(Clone)]
pub(crate) struct LibraryState {
    pub auth: auth::AuthState,
    pub files: Arc<Files>,
}
pub(crate) fn routes(auth: auth::AuthState, files: Arc<Files>) -> Router {
    Router::new()
        .merge(books::routes())
        .merge(crate::admin::resources::routes())
        .merge(chapters::routes())
        .merge(sections::routes())
        .merge(revisions::routes())
        .merge(trash::routes())
        .merge(covers::routes())
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024))
        .with_state(LibraryState { auth, files })
}
pub(crate) fn fail(status: StatusCode, code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(status, code, message, RequestId)
}
pub(crate) fn internal(_: impl std::fmt::Debug) -> ApiError {
    ApiError::internal(RequestId)
}
pub(crate) fn missing() -> ApiError {
    fail(StatusCode::NOT_FOUND, "NOT_FOUND", "资源不存在")
}
pub(crate) fn invalid() -> ApiError {
    fail(
        StatusCode::UNPROCESSABLE_ENTITY,
        "VALIDATION_FAILED",
        "请求数据无效",
    )
}
pub(crate) fn title(value: &str) -> Result<()> {
    if value.trim().is_empty() || value.chars().count() > 200 || value.contains('\0') {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn non_null<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}
pub(crate) fn precondition(headers: &HeaderMap, version: i64) -> Result<()> {
    let mut values = headers.get_all("if-match").iter();
    let Some(value) = values.next() else {
        return Err(fail(
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
            "请提供当前版本",
        ));
    };
    if values.next().is_some() || value.as_bytes() != format!("\"{version}\"").as_bytes() {
        return Err(fail(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "内容已更新，请刷新后重试",
        ));
    }
    Ok(())
}
pub(crate) fn response(status: StatusCode, value: impl Serialize, version: i64) -> Response {
    (status, [("etag", format!("\"{version}\""))], Json(value)).into_response()
}
pub(super) fn empty(version: Option<i64>) -> Response {
    let mut r = StatusCode::NO_CONTENT.into_response();
    if let Some(v) = version {
        r.headers_mut()
            .insert("etag", format!("\"{v}\"").parse().unwrap());
    }
    r
}
pub(crate) async fn begin(
    state: &LibraryState,
    headers: &HeaderMap,
    write: bool,
) -> Result<(Tx<'static>, String)> {
    begin_checked(state, headers, write, write).await
}
// POST previews need mutation authentication without reserving the writer.
pub(crate) async fn begin_preview(
    state: &LibraryState,
    headers: &HeaderMap,
) -> Result<(Tx<'static>, String)> {
    begin_checked(state, headers, false, true).await
}
pub(crate) async fn begin_checked(
    state: &LibraryState,
    headers: &HeaderMap,
    write: bool,
    csrf: bool,
) -> Result<(Tx<'static>, String)> {
    let mut tx = if write {
        state.auth.pool.begin_with("BEGIN IMMEDIATE").await
    } else {
        state.auth.pool.begin().await
    }
    .map_err(internal)?;
    if csrf {
        state.auth.origin.check(headers, RequestId)?;
    }
    let session = auth::lookup_in(&mut tx, headers)
        .await
        .map_err(internal)?
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "请登录"))?;
    if csrf {
        auth::check_csrf(&session, headers, RequestId)?;
    }
    let user = session
        .user
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "请登录"))?;
    if user.must_change_password {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "PASSWORD_CHANGE_REQUIRED",
            "请先修改密码",
        ));
    }
    Ok((tx, user.id))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}
impl Page {
    pub fn limit(&self) -> Result<i64> {
        let n = self.limit.unwrap_or(30);
        if !(1..=100).contains(&n) {
            return Err(invalid());
        }
        Ok(n)
    }
    pub fn decode(&self, scope: &str) -> Result<Option<(i64, String)>> {
        use base64::Engine;
        let Some(c) = self.cursor.as_ref().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(c)
            .map_err(|_| invalid())?;
        let (s, n, id): (String, i64, String) =
            serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if s != scope || n < 0 || uuid::Uuid::parse_str(&id).is_err() {
            return Err(invalid());
        }
        Ok(Some((n, id)))
    }
}
pub(super) fn cursor(scope: &str, n: i64, id: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&(scope, n, id)).unwrap())
}
