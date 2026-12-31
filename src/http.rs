//! 共用的 HTTP 请求边界。写入处理函数须在业务操作前另行完成身份认证和 CSRF 令牌校验。
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, FromRequest, Request},
    http::{header, HeaderMap, HeaderValue, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::de::DeserializeOwned;

pub use crate::error::ApiError;
const JSON_BODY_LIMIT: usize = 64 * 1024;
/// 为明确启用重放的接口保存结果。调用方应在同一个 `IMMEDIATE` 事务内完成业务变更和本次写入。
pub(crate) async fn replay(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user: &str,
    key: &str,
    body: &[u8],
    id: RequestId,
) -> Result<Option<(u16, String)>, ApiError> {
    use sha2::{Digest, Sha256};
    use sqlx::Row;
    if !(8..=128).contains(&key.len()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_KEY",
            "请求标识无效",
            id,
        ));
    }
    let digest = format!("{:x}", Sha256::digest(body));
    let row=sqlx::query("SELECT request_sha256,response_status,response_body FROM idempotency_keys WHERE user_id=? AND key=?").bind(user).bind(key).fetch_optional(&mut **tx).await.map_err(|_|ApiError::internal(id))?;
    match row {
        None => Ok(None),
        Some(row) => {
            if row.get::<String, _>("request_sha256") != digest {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "IDEMPOTENCY_KEY_REUSED",
                    "请为不同的请求使用新的标识",
                    id,
                ));
            }
            let status = row.get::<i64, _>("response_status");
            if status <= 0 {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "BATCH_ADMISSION_IN_PROGRESS",
                    "这本书已有批量任务正在加入队列，请稍候完成后再试。",
                    id,
                ));
            }
            Ok(Some((status as u16, row.get("response_body"))))
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct RequestId;
impl RequestId {
    fn new() -> Self {
        Self
    }
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self
    }
}

async fn api_headers(mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path != "/api" && !path.starts_with("/api/") {
        return next.run(request).await;
    }
    // Always generate the ID server-side rather than trusting a caller-provided value.
    let id = RequestId::new();
    request.extensions_mut().insert(id);
    let mut response = next.run(request).await;
    if (response.status().is_client_error() || response.status().is_server_error())
        && response.headers().get(header::CONTENT_TYPE)
            != Some(&HeaderValue::from_static("application/json"))
    {
        let status = response.status();
        let (code, title) = match status {
            StatusCode::NOT_FOUND => ("NOT_FOUND", "资源不存在"),
            StatusCode::METHOD_NOT_ALLOWED => ("METHOD_NOT_ALLOWED", "不支持此请求方法"),
            _ => ("INTERNAL_ERROR", "请求无法处理"),
        };
        let allow = response.headers().get(header::ALLOW).cloned();
        response = ApiError::new(status, code, title, id).into_response();
        if let Some(value) = allow {
            response.headers_mut().insert(header::ALLOW, value);
        }
    }
    response
        .headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("private, no-store"));
    response
}

pub fn router() -> Router {
    router_with(Router::new())
}

/// 在应用共用中间件前，于此处组合新增的 API 路由。
pub fn router_with(routes: Router) -> Router {
    build_router(routes, None)
}

pub fn authenticated_router(state: crate::auth::AuthState) -> Router {
    build_router(crate::auth::routes(state.clone()), Some(state))
}

pub fn library_router(
    state: crate::auth::AuthState,
    files: std::sync::Arc<crate::files::Files>,
) -> Router {
    build_router(
        crate::auth::routes(state.clone())
            .merge(crate::stt::routes(state.clone()))
            .merge(crate::tts::reading_ai::routes(
                crate::library::LibraryState {
                    auth: state.clone(),
                    files: files.clone(),
                },
            ))
            .merge(crate::backup::routes().with_state(state.clone()))
            .merge(crate::audio::routes(crate::library::LibraryState {
                auth: state.clone(),
                files: files.clone(),
            }))
            .merge(crate::tts::queue::routes(crate::library::LibraryState {
                auth: state.clone(),
                files: files.clone(),
            }))
            .merge(crate::tts::routes::routes(state.clone(), files.clone()))
            .merge(crate::tts::demo::routes(crate::library::LibraryState {
                auth: state.clone(),
                files: files.clone(),
            }))
            .merge(crate::reading::routes(crate::library::LibraryState {
                auth: state.clone(),
                files: files.clone(),
            }))
            .merge(crate::library::routes(state.clone(), files.clone()))
            .merge(crate::reference_voices::routes(
                crate::library::LibraryState {
                    auth: state.clone(),
                    files: files.clone(),
                },
            ))
            .merge(crate::import::routes(crate::library::LibraryState {
                auth: state.clone(),
                files,
            })),
        Some(state),
    )
}

fn build_router(routes: Router, auth: Option<crate::auth::AuthState>) -> Router {
    let router = Router::new()
        .route(
            "/api/v1/health/live",
            get(|| async { StatusCode::NO_CONTENT }),
        )
        .merge(routes)
        .fallback(crate::static_web::fallback)
        .layer(DefaultBodyLimit::max(JSON_BODY_LIMIT));
    let router = if let Some(state) = auth {
        router.layer(middleware::from_fn_with_state(
            state,
            crate::auth::force_change_gate,
        ))
    } else {
        router
    };
    router.layer(middleware::from_fn(api_headers))
}

/// 请求类型必须声明 `#[serde(deny_unknown_fields)]`，
/// 各类型自行处理接口约定的空值和字段省略语义。
pub struct StrictJson<T>(pub T);
/// 查询参数反序列化失败时也使用统一的客户端错误格式。
pub struct StrictQuery<T>(pub T);
impl<S, T> axum::extract::FromRequestParts<S> for StrictQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Query(v)| Self(v))
            .map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_QUERY",
                    "查询参数格式无效",
                    RequestId,
                )
            })
    }
}
/// 在取得数据流之前，外层多部分表单解析器就可能失败。
pub struct StrictMultipart(pub axum::extract::Multipart);
impl<S: Send + Sync> FromRequest<S> for StrictMultipart {
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Multipart::from_request(req, state)
            .await
            .map(Self)
            .map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_MULTIPART",
                    "上传格式无效",
                    RequestId,
                )
            })
    }
}
impl<S, T> FromRequest<S> for StrictJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let id = req
            .extensions()
            .get::<RequestId>()
            .copied()
            .expect("API middleware must wrap handlers");
        Json::<T>::from_request(req, state)
            .await
            .map(|Json(value)| Self(value))
            .map_err(|error| {
                let (status, code, title) = match error {
                    JsonRejection::MissingJsonContentType(_) => (
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "UNSUPPORTED_MEDIA_TYPE",
                        "需要 JSON 内容",
                    ),
                    JsonRejection::JsonDataError(_) => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "VALIDATION_FAILED",
                        "请求数据无效",
                    ),
                    JsonRejection::BytesRejection(ref e)
                        if e.status() == StatusCode::PAYLOAD_TOO_LARGE =>
                    {
                        (
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "PAYLOAD_TOO_LARGE",
                            "请求内容过大",
                        )
                    }
                    _ => (StatusCode::BAD_REQUEST, "INVALID_JSON", "JSON 格式无效"),
                };
                ApiError::new(status, code, title, id)
            })
    }
}

/// 只信任配置中的单个 HTTPS 来源，不根据 Host 或转发请求头推导可信来源。
#[derive(Clone)]
pub struct OriginPolicy(String);
impl OriginPolicy {
    pub fn new(origin: &str) -> Result<Self, &'static str> {
        let uri: Uri = origin.parse().map_err(|_| "invalid configured origin")?;
        let authority = uri.authority().ok_or("origin needs authority")?;
        if uri.scheme_str() != Some("https")
            || authority.as_str().contains('@')
            || origin != format!("https://{authority}")
        {
            return Err("expected an HTTPS origin without path or credentials");
        }
        Ok(Self(origin.to_owned()))
    }
    pub fn check(&self, headers: &HeaderMap, id: RequestId) -> Result<(), ApiError> {
        let mut values = headers.get_all(header::ORIGIN).iter();
        let first = values.next().ok_or_else(|| ApiError::invalid_origin(id))?;
        if values.next().is_some() || first.as_bytes() != self.0.as_bytes() {
            return Err(ApiError::invalid_origin(id));
        }
        Ok(())
    }
}
