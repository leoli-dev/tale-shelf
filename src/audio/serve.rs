use crate::{
    http::ApiError,
    library::{begin, internal, missing, LibraryState},
};
use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use sqlx::Row;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    let value = value.strip_prefix("bytes=")?;
    let (start, end) = value.split_once('-')?;
    let decimal = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if size == 0 {
        return None;
    }
    if start.is_empty() {
        if !decimal(end) {
            return None;
        }
        let count = end.parse::<u64>().ok()?;
        if count == 0 {
            return None;
        }
        Some((size.saturating_sub(count), size - 1))
    } else {
        if !decimal(start) || (!end.is_empty() && !decimal(end)) {
            return None;
        }
        let start = start.parse::<u64>().ok()?;
        let end = if end.is_empty() {
            size - 1
        } else {
            end.parse::<u64>().ok()?.min(size - 1)
        };
        (start < size && start <= end).then_some((start, end))
    }
}
pub(super) async fn file(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    method: Method,
) -> Result<Response, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let a = super::renditions::owned(&mut tx, &u, &id).await?;
    // Authenticate against the owning record before opening private media.
    // A concurrent unlink before open is an ordinary missing-file response.
    let file = tokio::fs::File::open(s.files.resolve(a.get("file_path")).map_err(internal)?)
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing()
            } else {
                internal(e)
            }
        })?;
    tx.commit().await.map_err(internal)?;
    let stored_id: &str = a.get("id");
    opened(file, stored_id, h, method).await
}

pub(crate) async fn opened(
    file: tokio::fs::File,
    stored_id: &str,
    h: HeaderMap,
    method: Method,
) -> Result<Response, ApiError> {
    opened_as(
        file,
        stored_id,
        h,
        method,
        "audio/mpeg",
        "private, max-age=31536000, immutable",
    )
    .await
}
/// 个人参考声音预览沿用所有者鉴权和范围请求规则，以 WAV 返回，禁止缓存。
pub(crate) async fn opened_wav(
    file: tokio::fs::File,
    stored_id: &str,
    h: HeaderMap,
    method: Method,
) -> Result<Response, ApiError> {
    opened_as(file, stored_id, h, method, "audio/wav", "private, no-store").await
}
pub(crate) async fn opened_as(
    mut file: tokio::fs::File,
    stored_id: &str,
    h: HeaderMap,
    method: Method,
    content_type: &'static str,
    cache_control: &'static str,
) -> Result<Response, ApiError> {
    let size = file.metadata().await.map_err(internal)?.len();
    uuid::Uuid::parse_str(stored_id).map_err(internal)?;
    let etag = HeaderValue::from_str(&format!("\"{stored_id}\"")).map_err(internal)?;
    if not_modified(&h, etag.as_bytes()) {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        representation_headers(&mut response, &etag, content_type, cache_control);
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, size.into());
        return Ok(response);
    }
    if method == Method::HEAD {
        let mut response = Response::new(Body::empty());
        representation_headers(&mut response, &etag, content_type, cache_control);
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, size.into());
        return Ok(response);
    }
    let mut values = h.get_all(header::RANGE).iter();
    let first = values.next();
    let mut validators = h.get_all(header::IF_RANGE).iter();
    let validator = validators.next();
    // Only one matching strong rendition ETag permits a range. Invalid, weak,
    // date, combined or multiple validators fall back to the full representation.
    let requested = first.is_some()
        && (validator.is_none()
            || (validators.next().is_none()
                && validator
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.trim().as_bytes() == etag.as_bytes())));
    let (start, end) = if requested {
        let parsed = if values.next().is_some() {
            None
        } else {
            first
                .and_then(|v| v.to_str().ok())
                .and_then(|v| range(v, size))
        };
        let Some(r) = parsed else {
            let mut response = (
                StatusCode::RANGE_NOT_SATISFIABLE,
                Json(json!({"error":{"code":"INVALID_RANGE","message":"请求的音频范围无效"}})),
            )
                .into_response();
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                format!("bytes */{size}").parse().unwrap(),
            );
            response
                .headers_mut()
                .insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
            response
                .headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Cookie"));
            return Ok(response);
        };
        r
    } else {
        (0, size.saturating_sub(1))
    };
    let count = if size == 0 { 0 } else { end - start + 1 };
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(internal)?;
    let stream = tokio_util::io::ReaderStream::new(file.take(count));
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = if requested {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    representation_headers(&mut response, &etag, content_type, cache_control);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_LENGTH, count.into());
    if requested {
        headers.insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{size}").parse().unwrap(),
        );
    }
    Ok(response)
}

fn representation_headers(
    response: &mut Response,
    etag: &HeaderValue,
    content_type: &'static str,
    cache_control: &'static str,
) {
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    h.insert(header::ETAG, etag.clone());
}

// If-None-Match uses weak comparison for GET/HEAD. Parse the list rather than
// splitting opaque tags at commas; malformed validators are ignored.
fn not_modified(headers: &HeaderMap, etag: &[u8]) -> bool {
    let Some(values) = headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .map(|h| h.to_str().ok())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let combined = values.join(",");
    let value = combined.trim();
    if value == "*" {
        return true;
    }
    let mut rest = value.as_bytes();
    let mut matched = false;
    loop {
        while rest
            .first()
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b','))
        {
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return matched;
        }
        if rest.starts_with(b"W/") {
            rest = &rest[2..];
        }
        if rest.first() != Some(&b'"') {
            return false;
        }
        let Some(end) = rest[1..].iter().position(|b| *b == b'"').map(|n| n + 1) else {
            return false;
        };
        if !rest[1..end]
            .iter()
            .all(|b| *b == 0x21 || (0x23..=0x7e).contains(b) || *b >= 0x80)
        {
            return false;
        }
        matched |= &rest[..=end] == etag;
        rest = &rest[end + 1..];
        while rest.first().is_some_and(|b| matches!(b, b' ' | b'\t')) {
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return matched;
        }
        if rest.first() != Some(&b',') {
            return false;
        }
    }
}
