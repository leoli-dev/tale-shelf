use crate::{
    http::{StrictJson, StrictQuery},
    library::{begin, internal, invalid, missing, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
type Result<T> = std::result::Result<T, crate::error::ApiError>;

pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/playback/progress", get(read).put(write))
        .route("/api/v1/books/{id}/listening", get(listening))
        .route("/api/v1/playback/recent", get(recent))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Progress {
    rendition_id: String,
    position_ms: i64,
    duration_ms: i64,
    completed: bool,
    client_ts_ms: i64,
}
async fn write(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(p): StrictJson<Progress>,
) -> Result<StatusCode> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    let r = super::renditions::owned(&mut tx, &u, &p.rendition_id).await?;
    if p.position_ms < 0
        || p.duration_ms <= 0
        || p.duration_ms > 9_007_199_254_740_991
        || p.position_ms > p.duration_ms
        || p.client_ts_ms < 0
        || p.client_ts_ms > 9_007_199_254_740_991
    {
        return Err(invalid());
    }
    let now = crate::auth::now_ms();
    sqlx::query("INSERT INTO playback_progress(user_id,rendition_id,position_ms,duration_ms,completed,client_ts_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?) ON CONFLICT(user_id,rendition_id) DO UPDATE SET position_ms=excluded.position_ms,duration_ms=excluded.duration_ms,completed=excluded.completed,client_ts_ms=excluded.client_ts_ms,updated_at_ms=excluded.updated_at_ms WHERE excluded.client_ts_ms>playback_progress.client_ts_ms")
        .bind(&u).bind(&p.rendition_id).bind(p.position_ms).bind(p.duration_ms).bind(p.completed).bind(p.client_ts_ms).bind(now).execute(&mut *tx).await.map_err(internal)?;
    // Compare independently at book scope: a newer update of another rendition
    // must not be displaced by a late update of this rendition.
    sqlx::query("INSERT INTO listening_state(user_id,book_id,section_id,rendition_id,position_ms,client_ts_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?) ON CONFLICT(user_id,book_id) DO UPDATE SET section_id=excluded.section_id,rendition_id=excluded.rendition_id,position_ms=excluded.position_ms,client_ts_ms=excluded.client_ts_ms,updated_at_ms=excluded.updated_at_ms WHERE excluded.client_ts_ms>listening_state.client_ts_ms")
        .bind(&u).bind(r.get::<&str,_>("book_id")).bind(r.get::<&str,_>("section_id")).bind(&p.rendition_id).bind(p.position_ms).bind(p.client_ts_ms).bind(now).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ids {
    rendition_ids: String,
}
async fn read(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictQuery(q): StrictQuery<Ids>,
) -> Result<Json<Value>> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let ids: Vec<_> = q.rendition_ids.split(',').collect();
    if ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| uuid::Uuid::parse_str(id).is_err())
    {
        return Err(invalid());
    }
    let mut items = Vec::new();
    for id in ids {
        super::renditions::owned(&mut tx, &u, id).await?;
        if let Some(r) =
            sqlx::query("SELECT * FROM playback_progress WHERE user_id=? AND rendition_id=?")
                .bind(&u)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?
        {
            items.push(json!({"rendition_id":id,"position_ms":r.get::<i64,_>("position_ms"),"duration_ms":r.get::<i64,_>("duration_ms"),"completed":r.get::<bool,_>("completed"),"client_ts_ms":r.get::<i64,_>("client_ts_ms")}));
        }
    }
    Ok(Json(json!({"items":items})))
}
const SELECT:&str="SELECT l.*,a.reference_voice_id,a.reference_voice_name,a.voice_display_name,b.title book_title,b.cover_path,c.id chapter_id,s.title section_title FROM listening_state l JOIN audio_renditions a ON a.id=l.rendition_id AND a.section_id=l.section_id AND a.book_id=l.book_id JOIN books b ON b.id=l.book_id JOIN sections s ON s.id=l.section_id JOIN chapters c ON c.id=s.chapter_id WHERE l.user_id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL";
fn view(r: &sqlx::sqlite::SqliteRow) -> Value {
    json!({"voice_display_name":crate::tts::queue::views::voice_label(r),"section_id":r.get::<&str,_>("section_id"),"rendition_id":r.get::<&str,_>("rendition_id"),"position_ms":r.get::<i64,_>("position_ms"),"client_ts_ms":r.get::<i64,_>("client_ts_ms")})
}
async fn listening(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let r = sqlx::query(&format!("{SELECT} AND l.book_id=?"))
        .bind(&u)
        .bind(&u)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok(Json(view(&r)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recent {
    limit: Option<i64>,
}
async fn recent(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictQuery(q): StrictQuery<Recent>,
) -> Result<Json<Value>> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let n = q.limit.unwrap_or(5);
    if !(1..=100).contains(&n) {
        return Err(invalid());
    }
    let rows = sqlx::query(&format!(
        "{SELECT} ORDER BY l.client_ts_ms DESC,l.book_id LIMIT ?"
    ))
    .bind(&u)
    .bind(&u)
    .bind(n)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let items: Vec<_> = rows
        .iter()
        .map(|r| {
            let mut v = view(r);
            for k in ["book_id", "book_title", "chapter_id", "section_title"] {
                v[k] = json!(r.get::<&str, _>(k));
            }
            v["cover_url"] = if r.get::<Option<&str>, _>("cover_path").is_some() {
                json!(format!(
                    "/api/v1/books/{}/cover",
                    r.get::<&str, _>("book_id")
                ))
            } else {
                Value::Null
            };
            v
        })
        .collect();
    Ok(Json(json!({"items":items,"next_cursor":null})))
}
