use super::*;
use axum::routing::get;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route(
            "/api/v1/books/{book_id}/reading-progress",
            get(read).put(write),
        )
        .route("/api/v1/reading-progress/recent", get(recent))
        .route("/api/v1/me/resume", get(resume))
        .route("/api/v1/books/{book_id}/resume", get(book_resume))
}
async fn resume(State(s): State<LibraryState>, h: HeaderMap) -> Result<Response> {
    resolve_resume(s, h, None).await
}
async fn book_resume(
    State(s): State<LibraryState>,
    Path(book): Path<String>,
    h: HeaderMap,
) -> Result<Response> {
    resolve_resume(s, h, Some(book)).await
}
async fn resolve_resume(s: LibraryState, h: HeaderMap, book: Option<String>) -> Result<Response> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    if let Some(id) = &book {
        owned_book(&mut tx, &user, id).await?;
    }
    let row = sqlx::query("SELECT x.*,b.id id,b.title book_title,b.cover_path,b.cover_updated_at_ms,c.id chapter_id,c.title chapter_title,s.title section_title FROM (SELECT 'read' kind,p.book_id,p.section_id,p.updated_at_ms,p.revision_id,p.char_offset,r.char_count section_chars,NULL rendition_id,NULL position_ms,NULL duration_ms,NULL reference_voice_id,NULL reference_voice_name,NULL voice_display_name FROM reading_progress p JOIN section_revisions r ON r.id=p.revision_id WHERE p.user_id=? UNION ALL SELECT 'listen',l.book_id,l.section_id,l.updated_at_ms,NULL,NULL,NULL,l.rendition_id,l.position_ms,a.duration_ms,a.reference_voice_id,a.reference_voice_name,a.voice_display_name FROM listening_state l JOIN audio_renditions a ON a.id=l.rendition_id AND a.section_id=l.section_id AND a.book_id=l.book_id WHERE l.user_id=?) x JOIN books b ON b.id=x.book_id JOIN sections s ON s.id=x.section_id JOIN chapters c ON c.id=s.chapter_id AND c.book_id=b.id WHERE b.owner_id=? AND b.trashed_at_ms IS NULL AND (? IS NULL OR b.id=?) ORDER BY x.updated_at_ms DESC,x.kind ASC,x.book_id DESC LIMIT 1")
        .bind(&user).bind(&user).bind(&user).bind(&book).bind(&book).fetch_optional(&mut *tx).await.map_err(internal)?;
    let Some(r) = row else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let mut value = json!({"cover_url":crate::library::views::cover_url(&r),"updated_at_ms":r.get::<i64,_>("updated_at_ms"),"read":null,"listen":null});
    for key in [
        "kind",
        "book_id",
        "book_title",
        "chapter_id",
        "chapter_title",
        "section_id",
        "section_title",
    ] {
        value[key] = json!(r.get::<String, _>(key));
    }
    if r.get::<String, _>("kind") == "read" {
        value["read"] = json!({"revision_id":r.get::<String,_>("revision_id"),"char_offset":r.get::<i64,_>("char_offset"),"section_chars":r.get::<i64,_>("section_chars")});
    } else {
        value["listen"] = json!({"voice_display_name":crate::tts::queue::views::voice_label(&r),"rendition_id":r.get::<String,_>("rendition_id"),"position_ms":r.get::<i64,_>("position_ms"),"duration_ms":r.get::<i64,_>("duration_ms")});
    }
    Ok(Json(value).into_response())
}
const SELECT:&str="SELECT p.*,b.title book_title,c.id chapter_id,c.title chapter_title,s.title section_title,r.number revision_number,(s.current_revision_id=p.revision_id) is_current_revision FROM reading_progress p JOIN books b ON b.id=p.book_id JOIN sections s ON s.id=p.section_id JOIN chapters c ON c.id=s.chapter_id JOIN section_revisions r ON r.id=p.revision_id WHERE p.user_id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL";
fn view(r: &sqlx::sqlite::SqliteRow) -> Value {
    let mut v = json!({});
    for k in [
        "book_id",
        "book_title",
        "chapter_id",
        "chapter_title",
        "section_id",
        "section_title",
        "revision_id",
    ] {
        v[k] = json!(r.get::<String, _>(k));
    }
    for k in [
        "revision_number",
        "char_offset",
        "client_ts_ms",
        "updated_at_ms",
    ] {
        v[k] = json!(r.get::<i64, _>(k));
    }
    v["is_current_revision"] = json!(r.get::<bool, _>("is_current_revision"));
    v
}
async fn one(tx: &mut Tx<'_>, user: &str, book: &str) -> Result<Value> {
    let r = sqlx::query(&format!("{SELECT} AND p.book_id=?"))
        .bind(user)
        .bind(user)
        .bind(book)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok(view(&r))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    section_id: String,
    revision_id: String,
    char_offset: i64,
    client_ts_ms: i64,
}
async fn read(
    State(s): State<LibraryState>,
    Path(book): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    owned_book(&mut tx, &user, &book).await?;
    Ok(Json(one(&mut tx, &user, &book).await?))
}
async fn write(
    State(s): State<LibraryState>,
    Path(book): Path<String>,
    h: HeaderMap,
    StrictJson(b): StrictJson<Position>,
) -> Result<Json<Value>> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    owned_book(&mut tx, &user, &book).await?;
    let r = anchor(&mut tx, &user, &b.section_id, &b.revision_id, b.char_offset).await?;
    if r.get::<String, _>("book_id") != book {
        return Err(missing());
    }
    if b.client_ts_ms < 0 {
        return Err(invalid());
    }
    sqlx::query("INSERT INTO reading_progress(user_id,book_id,section_id,revision_id,char_offset,client_ts_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?) ON CONFLICT(user_id,book_id) DO UPDATE SET section_id=excluded.section_id,revision_id=excluded.revision_id,char_offset=excluded.char_offset,client_ts_ms=excluded.client_ts_ms,updated_at_ms=excluded.updated_at_ms WHERE excluded.client_ts_ms>reading_progress.client_ts_ms").bind(&user).bind(&book).bind(b.section_id).bind(b.revision_id).bind(b.char_offset).bind(b.client_ts_ms).bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    let v = one(&mut tx, &user, &book).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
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
    let (mut tx, user) = begin(&s, &h, false).await?;
    let n = limit(q.limit.or(Some(5)))?;
    let rows = sqlx::query(&format!(
        "{SELECT} ORDER BY p.updated_at_ms DESC,p.book_id LIMIT ?"
    ))
    .bind(&user)
    .bind(&user)
    .bind(n)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    Ok(Json(
        json!({"items":rows.iter().map(view).collect::<Vec<_>>(),"next_cursor":null}),
    ))
}
