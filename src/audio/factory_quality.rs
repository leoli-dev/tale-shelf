//! 仅向所属用户提供已发布的语音工厂报告。元数据和警告只返回限定范围的字段，
//! 原始时间轴和质检文档可分别加载。
use crate::{
    http::StrictQuery,
    library::{begin, internal, invalid, missing, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::Response,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/audio/{id}/quality", get(metadata))
        .route("/api/v1/audio/{id}/quality/warnings", get(warnings))
        .route("/api/v1/audio/{id}/reports/{part}", get(report))
}

fn units(value: &mut Value) {
    value["offset_unit"] = json!("unicode_codepoint");
    value["utf16_unit"] = json!("utf16_code_unit");
    value["time_unit"] = json!("millisecond");
}

async fn report_row(
    c: &mut sqlx::SqliteConnection,
    user: &str,
    id: &str,
) -> Result<sqlx::sqlite::SqliteRow, crate::error::ApiError> {
    super::renditions::owned(c, user, id).await?;
    sqlx::query(
        "SELECT revision_id,verdict,summary_json,warnings_json,warning_count,duration_ms,samples
         FROM tts_factory_reports WHERE rendition_id=?",
    )
    .bind(id)
    .fetch_optional(c)
    .await
    .map_err(internal)?
    .ok_or_else(missing)
}

async fn metadata(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, crate::error::ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let row = report_row(&mut tx, &user, &id).await?;
    let summary: Value = serde_json::from_str(row.get("summary_json")).map_err(internal)?;
    let mut value = json!({
        "rendition_id": id,
        "revision_id": row.get::<String, _>("revision_id"),
        "verdict": row.get::<String, _>("verdict"),
        "summary": summary,
        "warning_count": row.get::<i64, _>("warning_count"),
        "duration_ms": row.get::<i64, _>("duration_ms"),
        "samples": row.get::<i64, _>("samples"),
        "report_parts": ["timeline", "quality"],
    });
    units(&mut value);
    Ok(Json(value))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WarningQuery {
    after: Option<i64>,
    limit: Option<i64>,
}

async fn warnings(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictQuery(query): StrictQuery<WarningQuery>,
) -> Result<Json<Value>, crate::error::ApiError> {
    let limit = query.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) || query.after.is_some_and(|after| after < 0) {
        return Err(invalid());
    }
    let after = query.after.unwrap_or(-1);
    let (mut tx, user) = begin(&s, &h, false).await?;
    let row = report_row(&mut tx, &user, &id).await?;
    let rows = sqlx::query(
        "SELECT je.key AS ordinal, je.value AS item
         FROM tts_factory_reports r, json_each(r.warnings_json) je
         WHERE r.rendition_id=? AND je.key>? ORDER BY je.key LIMIT ?",
    )
    .bind(&id)
    .bind(after)
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let more = rows.len() > limit as usize;
    let mut items = Vec::new();
    for row in rows.iter().take(limit as usize) {
        let item: Value = serde_json::from_str(row.get("item")).map_err(internal)?;
        items.push(item);
    }
    let next_after = if more {
        items.last().and_then(|item| item["ordinal"].as_i64())
    } else {
        None
    };
    let mut value = json!({
        "rendition_id": id,
        "revision_id": row.get::<String, _>("revision_id"),
        "items": items,
        "total": row.get::<i64, _>("warning_count"),
        "next_after": next_after,
    });
    units(&mut value);
    Ok(Json(value))
}

async fn report(
    State(s): State<LibraryState>,
    Path((id, part)): Path<(String, String)>,
    h: HeaderMap,
) -> Result<Response, crate::error::ApiError> {
    let column = match part.as_str() {
        "timeline" => "timeline_json",
        "quality" => "quality_json",
        _ => return Err(missing()),
    };
    let (mut tx, user) = begin(&s, &h, false).await?;
    super::renditions::owned(&mut tx, &user, &id).await?;
    let raw: Option<String> = sqlx::query_scalar(&format!(
        "SELECT {column} FROM tts_factory_reports WHERE rendition_id=?"
    ))
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let raw = raw.ok_or_else(missing)?;
    tx.commit().await.map_err(internal)?;
    let mut response = Response::new(axum::body::Body::from(raw));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
    Ok(response)
}
