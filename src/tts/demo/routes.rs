use super::*;
use crate::{
    http::{RequestId, StrictJson},
    library::{begin, missing, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
pub(crate) fn routes(s: LibraryState) -> Router {
    Router::new()
        .route("/api/v1/tts/demos", post(create))
        .route("/api/v1/tts/demos/{id}", get(read))
        .route("/api/v1/tts/demos/{id}/file", get(file))
        .route(
            "/api/v1/admin/tts/models/{id}/demo/regenerate",
            post(regenerate),
        )
        .with_state(s)
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    preset_id: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    model_id: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    voice_key: Option<String>,
    #[serde(default, deserialize_with = "crate::tts::routes::non_null")]
    options: Option<Value>,
}
async fn create(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Input>,
) -> Result<Response, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    let (v, new) = if let Some(id) = &input.preset_id {
        if input.model_id.is_some() || input.voice_key.is_some() || input.options.is_some() {
            return Err(invalid());
        }
        let (m, voice, options, _) = crate::tts::presets::resolve(&mut tx, id, None).await?;
        enqueue_present(
            &mut tx,
            &u,
            m.get("id"),
            &voice,
            &serde_json::from_str(&options).map_err(internal)?,
            Some(&s.files),
            false,
        )
        .await?
    } else {
        crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
        enqueue(
            &mut tx,
            &u,
            input.model_id.as_deref().ok_or_else(invalid)?,
            input.voice_key.as_deref().ok_or_else(invalid)?,
            &input.options.unwrap_or_else(|| json!({})),
            Some(&s.files),
            false,
        )
        .await?
    };
    tx.commit().await.map_err(internal)?;
    Ok((
        if new {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(v),
    )
        .into_response())
}
pub(crate) async fn accessible(
    c: &mut SqliteConnection,
    id: &str,
    user: &str,
) -> Result<SqliteRow, ApiError> {
    let r=sqlx::query("SELECT d.*,m.id AS model_id,m.enabled AS model_enabled,p.kind AS provider_kind FROM tts_demo_clips d JOIN tts_models m ON m.provider_id=d.provider_id AND m.model_key=d.model_key JOIN tts_providers p ON p.id=d.provider_id WHERE d.id=? AND p.enabled=1 AND m.present=1 AND EXISTS(SELECT 1 FROM tts_voices v WHERE v.provider_id=d.provider_id AND v.voice_key=d.voice_key AND v.present=1 AND (v.model_key='' OR v.model_key=d.model_key))")
        .bind(id).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(missing)?;
    let admin: bool = sqlx::query_scalar("SELECT role='admin' FROM users WHERE id=?")
        .bind(user)
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
    if !admin {
        let candidates:Vec<String>=sqlx::query_scalar("SELECT options_json FROM tts_presets WHERE provider_id=? AND model_key=? AND voice_key=? AND enabled=1 AND migration_book_id IS NULL")
            .bind(r.get::<&str,_>("provider_id")).bind(r.get::<&str,_>("model_key")).bind(r.get::<&str,_>("voice_key")).fetch_all(&mut *c).await.map_err(internal)?;
        let options: Value = serde_json::from_str(r.get("options_json")).map_err(internal)?;
        let mut public = false;
        for candidate in candidates {
            let raw = crate::tts::adapters::voicestudio::stored(
                r.get("provider_kind"),
                r.get("model_key"),
                serde_json::from_str(&candidate).map_err(internal)?,
            );
            let normalized = match crate::tts::queue::resolve_present(
                c,
                r.get("model_id"),
                r.get("voice_key"),
                &raw,
            )
            .await
            {
                Ok((_, normalized)) => {
                    serde_json::from_str::<Value>(&normalized).map_err(internal)?
                }
                Err(error) if error.code() == "VALIDATION_FAILED" => continue,
                Err(error) => return Err(error),
            };
            if crate::tts::queue::identity::same_options(&normalized, &options) {
                public = true;
                break;
            }
        }
        if !public {
            return Err(missing());
        }
    }
    Ok(r)
}
async fn read(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let r = accessible(&mut tx, &id, &user).await?;
    Ok(Json(view(&r, r.get("model_id"))))
}
async fn file(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    method: Method,
) -> Result<Response, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let r = accessible(&mut tx, &id, &user).await?;
    if r.get::<&str, _>("status") != "ready" {
        return Err(missing());
    }
    let path = r.get::<Option<&str>, _>("file_path").ok_or_else(missing)?;
    let file = tokio::fs::File::open(s.files.resolve(path).map_err(internal)?)
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing()
            } else {
                internal(e)
            }
        })?;
    tx.commit().await.map_err(internal)?;
    crate::audio::serve::opened(file, &id, h, method).await
}
async fn regenerate(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Response, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    let voice: Option<String> =
        sqlx::query_scalar("SELECT default_voice_key FROM tts_models WHERE id=?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
    let (v, _) = enqueue(
        &mut tx,
        &u,
        &id,
        &voice.ok_or_else(invalid)?,
        &json!({}),
        Some(&s.files),
        true,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::ACCEPTED, Json(v)).into_response())
}
