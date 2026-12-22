use super::*;
use crate::http::{StrictMultipart, StrictQuery as Query};
use axum::{
    extract::{Multipart, Path, State},
    http::{header, HeaderMap},
    routing::get,
};
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new().route(
        "/api/v1/books/{id}/cover",
        get(serve).put(upload).delete(remove),
    )
}
fn multipart_error(error: axum::extract::multipart::MultipartError) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        fail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "COVER_TOO_LARGE",
            "封面不能超过十 MiB",
        )
    } else {
        fail(
            StatusCode::BAD_REQUEST,
            "INVALID_MULTIPART",
            "封面上传格式无效",
        )
    }
}
async fn upload(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    StrictMultipart(multipart): StrictMultipart,
) -> Result<Response> {
    upload_transaction(state, headers, id, multipart).await
}

async fn upload_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    mut multipart: Multipart,
) -> Result<Response> {
    // Check visibility/precondition before decoding, then recheck in the writer transaction.
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &id, false).await?;
    precondition(&headers, b.get("version"))?;
    tx.commit().await.map_err(internal)?;
    let mut bytes = None;
    while let Some(field) = multipart.next_field().await.map_err(multipart_error)? {
        if field.name() != Some("image") || bytes.is_some() {
            return Err(invalid());
        }
        if !matches!(
            field.content_type(),
            Some("image/jpeg" | "image/png" | "image/webp")
        ) {
            return Err(invalid());
        }
        let mut data = Vec::new();
        let mut field = field;
        while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
            if data.len() + chunk.len() > cover_image::MAX_UPLOAD_BYTES {
                return Err(fail(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "COVER_TOO_LARGE",
                    "封面不能超过十 MiB",
                ));
            }
            data.extend_from_slice(&chunk);
        }
        bytes = Some(data);
    }
    let image = cover_decoder::transform(&bytes.ok_or_else(invalid)?)
        .await
        .map_err(|e| match e {
            cover_image::Error::Unavailable => fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "COVER_UNAVAILABLE",
                "封面处理暂不可用",
            ),
            _ => invalid(),
        })?;
    // Commit a deletion reservation before creating any file. A crash or rollback
    // leaves it for the worker. The writer lock below prevents concurrent unlink
    // until the new book binding and reservation removal commit together.
    let path = format!("covers/{}.webp", uuid::Uuid::new_v4());
    let queued: i64 = sqlx::query_scalar(
        "INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(?,?) RETURNING id",
    )
    .bind(&path)
    .bind(auth::now_ms())
    .fetch_one(&state.auth.pool)
    .await
    .map_err(internal)?;
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &id, false).await?;
    precondition(&headers, b.get("version"))?;
    let reserved: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM file_deletions WHERE id=? AND rel_path=?)")
            .bind(queued)
            .bind(&path)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !reserved {
        return Err(fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "COVER_UNAVAILABLE",
            "请重试封面上传",
        ));
    }
    state
        .files
        .write_atomic(&path, &image.display.webp)
        .map_err(internal)?;
    let time = auth::now_ms().max(b.get::<Option<i64>, _>("cover_updated_at_ms").unwrap_or(0) + 1);
    sqlx::query("UPDATE books SET cover_path=?,cover_updated_at_ms=? WHERE id=?")
        .bind(&path)
        .bind(time)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = ordering::bump(&mut tx, ordering::Parent::Book(&id)).await?;
    let value = views::book(&mut tx, &user, &id).await?;
    sqlx::query("DELETE FROM file_deletions WHERE id=? AND rel_path=?")
        .bind(queued)
        .bind(&path)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn remove(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    remove_transaction(state, headers, id).await
}

async fn remove_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &id, false).await?;
    precondition(&headers, b.get("version"))?;
    sqlx::query("UPDATE books SET cover_path=NULL,cover_updated_at_ms=NULL WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = ordering::bump(&mut tx, ordering::Parent::Book(&id)).await?;
    let value = views::book(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    v: Option<i64>,
}
async fn serve(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Version>,
) -> Result<Response> {
    serve_transaction(state, headers, id, query).await
}

async fn serve_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    query: Version,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let b = access::book_with_retained_cover(&mut tx, &user, &id).await?;
    let path = b
        .get::<Option<String>, _>("cover_path")
        .ok_or_else(missing)?;
    let version = b.get::<i64, _>("cover_updated_at_ms");
    if query.v.is_some_and(|v| v != version) {
        return Err(missing());
    }
    let bytes = tokio::fs::read(state.files.resolve(&path).map_err(internal)?)
        .await
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                missing()
            } else {
                eprintln!(
                    "cover read failed: kind={:?}, os_error={:?}",
                    error.kind(),
                    error.raw_os_error()
                );
                internal(error)
            }
        })?;
    tx.commit().await.map_err(internal)?;
    let cache = if query.v.is_some() {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-store"
    };
    Ok((
        [
            (header::CONTENT_TYPE, "image/webp"),
            (header::CACHE_CONTROL, cache),
        ],
        bytes,
    )
        .into_response())
}
