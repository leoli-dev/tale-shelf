use super::*;
use crate::{
    auth::AuthState,
    http::{ApiError, RequestId, StrictJson},
    library::{internal, missing},
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch},
    Json, Router,
};
use serde_json::json;
async fn begin(
    s: &AuthState,
    h: &HeaderMap,
    write: bool,
) -> std::result::Result<sqlx::Transaction<'static, sqlx::Sqlite>, ApiError> {
    if write {
        s.origin.check(h, RequestId)?;
    }
    let mut tx = if write {
        s.pool.begin_with("BEGIN IMMEDIATE").await
    } else {
        s.pool.begin().await
    }
    .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, h, RequestId, write).await?;
    Ok(tx)
}
fn view(row: sqlx::sqlite::SqliteRow) -> serde_json::Value {
    json!({"id":row.get::<String,_>("id"),"status":row.get::<String,_>("status"),"file_name":row.get::<Option<String>,_>("file_name"),"byte_size":row.get::<Option<i64>,_>("byte_size"),"sha256":row.get::<Option<String>,_>("sha256"),"error_message":row.get::<Option<String>,_>("error_message"),"created_at_ms":row.get::<i64,_>("created_at_ms"),"finished_at_ms":row.get::<Option<i64>,_>("finished_at_ms")})
}
async fn list(
    State(s): State<AuthState>,
    h: HeaderMap,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    let mut tx = begin(&s, &h, false).await?;
    let rows = sqlx::query("SELECT * FROM backups ORDER BY created_at_ms DESC,id DESC LIMIT 100")
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
    let keep: i64 = sqlx::query_scalar(
        "SELECT CAST(value_json AS INTEGER) FROM system_settings WHERE key='backup_keep_count'",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        json!({"items":rows.into_iter().map(view).collect::<Vec<_>>(),"keep_count":keep}),
    ))
}
async fn create(
    State(s): State<AuthState>,
    h: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let mut tx = begin(&s, &h, true).await?;
    let user = crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM backups WHERE status IN ('queued','running'))",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if active {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BACKUP_ACTIVE",
            "已有备份在进行，请稍候",
            RequestId,
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let row=sqlx::query("INSERT INTO backups(id,status,requested_by,created_at_ms) VALUES(?,'queued',?,?) RETURNING *").bind(id).bind(user.id).bind(crate::auth::now_ms()).fetch_one(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::ACCEPTED, Json(view(row))).into_response())
}
async fn download(
    State(s): State<AuthState>,
    Path(id): Path<String>,
    h: HeaderMap,
    method: Method,
) -> std::result::Result<Response, ApiError> {
    let mut tx = begin(&s, &h, false).await?;
    let name: Option<String> =
        sqlx::query_scalar("SELECT file_name FROM backups WHERE id=? AND status='ready'")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
    let name = name.ok_or_else(missing)?;
    let file = regular(&archive_path(&root(), &name).map_err(internal)?).map_err(|_| missing())?;
    tx.commit().await.map_err(internal)?;
    let mut response =
        crate::audio::serve::opened(tokio::fs::File::from_std(file), &id, h, method).await?;
    if response.status().is_client_error() || response.status().is_server_error() {
        return Ok(response);
    }
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, "application/x-tar".parse().unwrap());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{name}\"")
            .parse()
            .map_err(internal)?,
    );
    Ok(response)
}
async fn delete(
    State(s): State<AuthState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<StatusCode, ApiError> {
    let mut tx = begin(&s, &h, true).await?;
    let row = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    if matches!(row.get::<&str, _>("status"), "queued" | "running") {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BACKUP_ACTIVE",
            "备份完成后才能删除",
            RequestId,
        ));
    }
    let name = row.get::<Option<String>, _>("file_name");
    if let Some(name) = &name {
        archive_path(&root(), name).map_err(internal)?;
        enqueue_delete(&mut tx, name).await.map_err(internal)?;
    }
    // Includes old ready rows deleted before the worker's one-time backfill.
    enqueue_scratch_delete(&mut tx, &id)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM backups WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if let Some(name) = name {
        if let Err(e) = remove_files(&root(), &name) {
            crate::worker_ops::log_error("backup_archive_cleanup", Some(&id), e.as_ref());
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn checksum(
    State(s): State<AuthState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let mut tx = begin(&s, &h, false).await?;
    let row = sqlx::query("SELECT file_name,sha256 FROM backups WHERE id=? AND status='ready'")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    let name: &str = row.get("file_name");
    archive_path(&root(), name).map_err(internal)?;
    let response = (
        [
            (header::CACHE_CONTROL, "private, no-store".to_string()),
            (header::VARY, "Cookie".to_string()),
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}.sha256\""),
            ),
        ],
        format!("{}  {name}\n", row.get::<&str, _>("sha256")),
    )
        .into_response();
    tx.commit().await.map_err(internal)?;
    Ok(response)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    keep_count: i64,
}
async fn setting(
    State(s): State<AuthState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Setting>,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    let mut tx = begin(&s, &h, true).await?;
    if !(1..=30).contains(&input.keep_count) {
        return Err(crate::library::invalid());
    }
    sqlx::query("UPDATE system_settings SET value_json=? WHERE key='backup_keep_count'")
        .bind(input.keep_count.to_string())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"keep_count":input.keep_count})))
}
pub(crate) fn routes() -> Router<AuthState> {
    Router::new()
        .route("/api/v1/admin/backups", get(list).post(create))
        .route("/api/v1/admin/backups/{id}/download", get(download))
        .route("/api/v1/admin/backups/{id}/checksum", get(checksum))
        .route("/api/v1/admin/backups/{id}", axum::routing::delete(delete))
        .route("/api/v1/admin/settings/backup", patch(setting))
}
