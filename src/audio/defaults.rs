use crate::{
    http::StrictJson,
    library::{begin, internal, missing, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::get,
    Json, Router,
};

use serde_json::{json, Value};
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new().route("/api/v1/books/{id}/tts-defaults", get(read).put(write))
}
async fn book(
    c: &mut sqlx::SqliteConnection,
    u: &str,
    id: &str,
) -> Result<(), crate::error::ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM books WHERE id=? AND owner_id=? AND trashed_at_ms IS NULL)",
    )
    .bind(id)
    .bind(u)
    .fetch_one(c)
    .await
    .map_err(internal)?;
    if exists {
        Ok(())
    } else {
        Err(missing())
    }
}
async fn read(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, crate::error::ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    book(&mut tx, &u, &id).await?;
    Ok(Json(default_value(&mut tx, &id, &u).await?))
}
async fn default_value(
    c: &mut sqlx::SqliteConnection,
    id: &str,
    owner: &str,
) -> Result<Value, crate::error::ApiError> {
    let row = sqlx::query("SELECT d.preset_id,d.reference_voice_id,d.model_id AS stored_model,CASE WHEN t.id IS NULL THEN d.model_id ELSE m.id END AS model_id,CASE WHEN t.id IS NULL THEN d.voice_key ELSE t.voice_key END AS voice_key,CASE WHEN t.id IS NULL THEN d.options_json ELSE t.options_json END AS options_json FROM book_tts_defaults d LEFT JOIN tts_presets t ON t.id=d.preset_id LEFT JOIN tts_models m ON m.provider_id=t.provider_id AND m.model_key=t.model_key WHERE d.book_id=?")
        .bind(id)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?;
    Ok(match row {
        None => {
            let fallback = crate::tts::presets::effective_default(c).await?;
            match fallback {
                None => Value::Null,
                Some(r) => {
                    json!({"is_explicit":false,"preset_id":null,"reference_voice_id":null,"effective_preset_id":r.get::<&str,_>("id"),"model_id":r.get::<&str,_>("model_id"),"voice_key":r.get::<&str,_>("voice_key"),"options":serde_json::from_str::<Value>(r.get("options_json")).map_err(internal)?})
                }
            }
        }
        Some(r) => {
            if let Some(rv) = r.get::<Option<&str>, _>("reference_voice_id") {
                let model = r.get::<Option<&str>, _>("stored_model");
                let row = sqlx::query(
                    "SELECT name,version FROM reference_voices WHERE id=? AND owner_id=?",
                )
                .bind(rv)
                .bind(owner)
                .fetch_one(&mut *c)
                .await
                .map_err(internal)?;
                let mut result = json!({"is_explicit":true,"preset_id":null,"effective_preset_id":null,"model_id":model,"voice_key":null,"options":{},"reference_voice_id":rv,"reference_voice_name":row.get::<&str,_>("name"),"reference_version":row.get::<i64,_>("version")});
                if let Some(model) = model {
                    let selection = async {
                        let (m, options) = crate::tts::queue::cloning::resolve(c, model).await?;
                        crate::tts::queue::require_reference_for_provider(
                            c,
                            owner,
                            m.get("provider_id"),
                            m.get("model_key"),
                            rv,
                        )
                        .await?;
                        Ok::<_, crate::error::ApiError>((m, options))
                    }
                    .await;
                    match selection {
                        Ok((m, options)) => {
                            result["clone_model"] =
                                crate::tts::queue::cloning::view(c, owner, &m).await?;
                            result["options"] = serde_json::from_str(&options).map_err(internal)?;
                        }
                        Err(e) if e.status().is_server_error() => return Err(e),
                        Err(_) => {}
                    }
                }
                return Ok(result);
            }
            let preset = r.get::<Option<String>, _>("preset_id");
            let details = if let Some(p) = &preset {
                crate::tts::presets::owned_default(c, p, id).await?
            } else {
                Value::Null
            };
            json!({"is_explicit":true,"preset_id":preset,"reference_voice_id":r.get::<Option<String>,_>("reference_voice_id"),"effective_preset_id":if details.is_null(){None}else{preset.clone()},"preset":details,"model_id":r.get::<Option<String>,_>("model_id"),"voice_key":r.get::<Option<String>,_>("voice_key"),"options":serde_json::from_str::<Value>(r.get("options_json")).map_err(internal)?})
        }
    })
}
async fn write(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(raw): StrictJson<crate::tts::queue::SelectionInput>,
) -> Result<Json<Value>, crate::error::ApiError> {
    use crate::tts::queue;
    let (mut tx, u) = begin(&s, &h, true).await?;
    book(&mut tx, &u, &id).await?;
    let omitted = raw.reference_voice_id.is_none();
    let mut input = queue::Generate::try_from(raw).map_err(|_| crate::library::invalid())?;
    input.expected_version = queue::selection_version(&h, input.preset_id.is_some())?;
    // Only old mixed defaults preserve an omitted reference. New personal
    // defaults have no preset and switching to a preset clears the reference.
    if omitted {
        input.reference_voice_id=sqlx::query_scalar("SELECT reference_voice_id FROM book_tts_defaults WHERE book_id=? AND preset_id IS NOT NULL").bind(&id).fetch_optional(&mut *tx).await.map_err(internal)?.flatten();
    }
    let reference = &input.reference_voice_id;
    if let Some(rv) = reference {
        crate::reference_voices::require_reference(&mut tx, &u, rv).await?;
    }
    let (m, voice, options, _) = input.resolve(&mut tx, Some(&id)).await?;
    if let Some(rv) = reference {
        queue::require_reference_for_provider(
            &mut tx,
            &u,
            m.get("provider_id"),
            m.get("model_key"),
            rv,
        )
        .await?;
        input.check_reference_version(&mut tx, &u).await?;
    }
    let preset = &input.preset_id;
    sqlx::query("INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,reference_voice_id,updated_at_ms) VALUES(?,?,?,?,?,?,?) ON CONFLICT(book_id) DO UPDATE SET preset_id=excluded.preset_id,model_id=excluded.model_id,voice_key=excluded.voice_key,options_json=excluded.options_json,reference_voice_id=excluded.reference_voice_id,updated_at_ms=excluded.updated_at_ms").bind(&id).bind(preset).bind(m.get::<&str,_>("id")).bind(&voice).bind(&options).bind(reference).bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    let response = default_value(&mut tx, &id, &u).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(response))
}
