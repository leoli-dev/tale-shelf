//! 朗读服务连接及按用途授予的权限。
pub(in crate::tts) mod automatic;
mod chat;
pub(in crate::tts) mod detection;
mod hints;
pub(in crate::tts) mod listening;
mod phrasing;
mod profile;
#[cfg(test)]
pub(crate) mod tests;
pub(in crate::tts) mod workflow;

use crate::{
    admin::users::{require_admin, require_admin_in},
    http::{ApiError, RequestId, StrictJson},
    library::{self, fail, internal, invalid, missing, precondition, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Json, Response},
    routing::{get, post, put},
    Router,
};
pub(crate) use profile::rewrap;
pub(in crate::tts) use profile::Connection;
use profile::Edit;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;

pub(crate) fn routes(s: LibraryState) -> Router {
    Router::new()
        .route(
            "/api/v1/admin/speech-workflow",
            get(workflow::read).put(workflow::write),
        )
        .route(
            "/api/v1/admin/speech-workflow/test/{target}",
            post(detection::probe),
        )
        .route("/api/v1/speech-workflow", get(workflow::policy))
        .route("/api/v1/admin/reading-models", get(list).post(create))
        .route(
            "/api/v1/admin/reading-models/{id}",
            put(update).delete(remove),
        )
        .route("/api/v1/admin/reading-models/{id}/test", post(probe))
        .route("/api/v1/admin/reading-models/verify", post(verify))
        .route(
            "/api/v1/sections/{id}/reading-advice",
            get(policy).post(suggest),
        )
        .with_state(s)
}

async fn list(State(s): State<LibraryState>, h: HeaderMap) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let mut c = s.auth.pool.acquire().await.map_err(internal)?;
    Ok(Json(json!({"items":profile::list(&mut c).await?})))
}

async fn create(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Edit>,
) -> Result<Response, ApiError> {
    save(s, h, None, Some(input)).await
}
async fn update(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Edit>,
) -> Result<Response, ApiError> {
    save(s, h, Some(id), Some(input)).await
}
async fn remove(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Response, ApiError> {
    save(s, h, Some(id), None).await
}
async fn save(
    s: LibraryState,
    h: HeaderMap,
    id: Option<String>,
    input: Option<Edit>,
) -> Result<Response, ApiError> {
    use axum::response::IntoResponse;
    require_admin(&s.auth, &h, RequestId, true).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    require_admin_in(&mut tx, &h, RequestId, true).await?;
    let old = if let Some(id) = &id {
        let c = Connection::load(&mut tx, id).await?;
        precondition(&h, c.view.version)?;
        Some(c)
    } else {
        None
    };
    let response = if let Some(edit) = input {
        let profile = edit.save(&mut tx, old).await?;
        let status = if id.is_some() {
            StatusCode::OK
        } else {
            StatusCode::CREATED
        };
        library::response(status, &profile, profile.version)
    } else {
        sqlx::query("DELETE FROM reading_models WHERE id=?")
            .bind(id.ok_or_else(invalid)?)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        StatusCode::NO_CONTENT.into_response()
    };
    tx.commit().await.map_err(internal)?;
    Ok(response)
}

// A double click (including from a second tab) must not create a parallel
// billable call. Dropping the request, including on cancel, releases its slot.
static ACTIVE: Mutex<Vec<String>> = Mutex::new(Vec::new());
struct Slot(String);
impl Slot {
    fn take(user: String) -> Result<Self, ApiError> {
        let mut active = ACTIVE.lock().map_err(internal)?;
        if active.len() >= 4 || active.contains(&user) {
            return Err(fail(
                StatusCode::TOO_MANY_REQUESTS,
                "READING_AI_BUSY",
                "已有注音请求正在处理，请稍后再试",
            ));
        }
        active.push(user.clone());
        Ok(Self(user))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            active.retain(|s| *s != self.0);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verify {
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    service: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    base_url: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    api_key: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    profile_id: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    profile_version: Option<i64>,
}
impl Drop for Verify {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.api_key.zeroize();
    }
}
async fn verify(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(mut input): StrictJson<Verify>,
) -> Result<Json<chat::Catalog>, ApiError> {
    let user = require_admin(&s.auth, &h, RequestId, true).await?;
    let _slot = Slot::take(user.id)?;
    let saved = match (&input.profile_id, input.profile_version, &input.api_key) {
        (Some(id), Some(version), None) if input.base_url.is_none() && input.service.is_none() => {
            Some((id, version))
        }
        (None, None, Some(key)) if profile::valid_key(key) => None,
        _ => return Err(invalid()),
    };
    let result = if let Some((id, v)) = saved {
        let mut c = s.auth.pool.acquire().await.map_err(internal)?;
        let profile = Connection::load(&mut c, id).await?;
        if profile.view.version != v {
            return Err(stale());
        }
        drop(c);
        chat::connected_catalog(&profile).await?
    } else {
        let key = zeroize::Zeroizing::new(input.api_key.take().ok_or_else(invalid)?);
        chat::service_catalog(
            input.service.as_deref().unwrap_or("openai"),
            input.base_url.as_deref(),
            &key,
        )
        .await?
    };
    let mut c = s.auth.pool.acquire().await.map_err(internal)?;
    require_admin_in(&mut c, &h, RequestId, true).await?;
    if let Some((id, v)) = saved {
        if Connection::load(&mut c, id).await?.view.version != v {
            return Err(stale());
        }
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Probe {
    consent: bool,
}

async fn probe(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Probe>,
) -> Result<Json<chat::Report>, ApiError> {
    let user = require_admin(&s.auth, &h, RequestId, true).await?;
    if !input.consent {
        return Err(invalid());
    }
    let _slot = Slot::take(user.id)?;
    let config = {
        let mut c = s.auth.pool.acquire().await.map_err(internal)?;
        Connection::load(&mut c, &id).await?
    };
    precondition(&h, config.view.version)?;
    let report = chat::call(&config, hints::PROBE, "", None).await?;
    let mut c = s.auth.pool.acquire().await.map_err(internal)?;
    require_admin_in(&mut c, &h, RequestId, true).await?;
    precondition(&h, Connection::load(&mut c, &id).await?.view.version)?;
    Ok(Json(report))
}

#[derive(sqlx::FromRow)]
struct Source {
    revision_id: String,
    text: String,
    is_admin: bool,
}
async fn source(c: &mut sqlx::SqliteConnection, user: &str, id: &str) -> Result<Source, ApiError> {
    sqlx::query_as(
        "SELECT r.id AS revision_id, r.text, u.role='admin' AS is_admin
        FROM sections s JOIN chapters ch ON ch.id=s.chapter_id JOIN books b ON b.id=ch.book_id
        JOIN users u ON u.id=b.owner_id AND u.active
        JOIN section_revisions r ON r.id=s.current_revision_id AND r.section_id=s.id
        WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(c)
    .await
    .map_err(internal)?
    .ok_or_else(missing)
}

async fn policy(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = library::begin(&s, &h, false).await?;
    let src = source(&mut tx, &user, &id).await?;
    let items: Vec<_> = profile::list(&mut tx)
        .await?
        .into_iter()
        .filter(|p| p.enabled && p.service != "hanziflow" && (src.is_admin || p.shared))
        .map(profile::Profile::choice)
        .collect();
    Ok(Json(
        json!({"revision_id":src.revision_id,"characters":src.text.chars().count(),"max_characters":super::planner::READING_WINDOW,"items":items}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    profile_id: String,
    profile_version: i64,
    revision_id: String,
    consent: bool,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    cosy_readings: Option<String>,
}

async fn snapshot(
    s: &LibraryState,
    h: &HeaderMap,
    id: &str,
    input: &Selection,
) -> Result<(String, Source, Connection), ApiError> {
    let (mut tx, user) = library::begin_preview(s, h).await?;
    let src = source(&mut tx, &user, id).await?;
    let conn = Connection::load(&mut tx, &input.profile_id).await?;
    if conn.view.service == "hanziflow"
        || !conn.view.enabled
        || (!src.is_admin && !conn.view.shared)
    {
        return Err(missing());
    }
    if src.revision_id != input.revision_id || conn.view.version != input.profile_version {
        return Err(stale());
    }
    tx.commit().await.map_err(internal)?;
    Ok((user, src, conn))
}
pub(super) fn stale() -> ApiError {
    fail(
        StatusCode::PRECONDITION_FAILED,
        "VERSION_MISMATCH",
        "正文或注音服务已变化，请重新读取",
    )
}

async fn suggest(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Selection>,
) -> Result<Json<chat::Report>, ApiError> {
    let (user, src, conn) = snapshot(&s, &h, &id, &input).await?;
    if !input.consent
        || src.text.trim().is_empty()
        || src.text.chars().count() > super::planner::READING_WINDOW
        || input.cosy_readings.as_ref().is_some_and(|r| {
            !super::planner::script::valid(r)
                || r.lines().filter(|x| !x.trim().is_empty()).count() >= 32
        })
    {
        return Err(invalid());
    }
    let _slot = Slot::take(user.clone())?;
    let manual = input.cosy_readings.as_deref().unwrap_or_default();
    let report = chat::call(&conn, &src.text, manual, Some(&src.revision_id)).await?;
    if snapshot(&s, &h, &id, &input).await?.0 != user {
        return Err(missing());
    }
    Ok(Json(report))
}
