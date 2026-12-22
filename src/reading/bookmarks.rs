use super::*;
use axum::routing::{get, patch};
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/bookmarks", get(list).post(create))
        .route("/api/v1/bookmarks/{id}", patch(update).delete(delete))
}
const SELECT:&str="SELECT m.*,b.title book_title,c.id chapter_id,c.title chapter_title,s.title section_title,r.number revision_number,(s.current_revision_id=m.revision_id) is_current_revision FROM bookmarks m JOIN sections s ON s.id=m.section_id JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id AND b.id=m.book_id JOIN section_revisions r ON r.id=m.revision_id AND r.section_id=s.id WHERE m.user_id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL";
fn view(r: &sqlx::sqlite::SqliteRow) -> Value {
    let mut v = json!({});
    for k in [
        "id",
        "book_id",
        "book_title",
        "chapter_id",
        "chapter_title",
        "section_id",
        "section_title",
        "revision_id",
        "excerpt",
        "note",
    ] {
        v[k] = json!(r.get::<String, _>(k));
    }
    for k in ["revision_number", "char_offset", "created_at_ms"] {
        v[k] = json!(r.get::<i64, _>(k));
    }
    v["is_current_revision"] = json!(r.get::<bool, _>("is_current_revision"));
    v
}
async fn one(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<Value> {
    let r = sqlx::query(&format!("{SELECT} AND m.id=?"))
        .bind(user)
        .bind(user)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    Ok(view(&r))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    section_id: String,
    revision_id: String,
    char_offset: i64,
    #[serde(default)]
    note: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    note: String,
}
fn note(v: &str) -> Result<()> {
    if v.chars().count() > 500 || v.contains('\0') {
        Err(invalid())
    } else {
        Ok(())
    }
}
async fn create(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(b): StrictJson<Create>,
) -> Result<Response> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    note(&b.note)?;
    let r = anchor(&mut tx, &user, &b.section_id, &b.revision_id, b.char_offset).await?;
    let excerpt: String = r
        .get::<String, _>("text")
        .chars()
        .skip(b.char_offset as usize)
        .take(60)
        .collect();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO bookmarks(id,user_id,book_id,section_id,revision_id,char_offset,excerpt,note,created_at_ms) VALUES(?,?,?,?,?,?,?,?,?)").bind(&id).bind(&user).bind(r.get::<String,_>("book_id")).bind(b.section_id).bind(b.revision_id).bind(b.char_offset).bind(excerpt).bind(b.note).bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    let value = one(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}
async fn list(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictQuery(q): StrictQuery<BookmarkList>,
) -> Result<Json<Value>> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let n = limit(q.limit)?;
    if let Some(b) = &q.book_id {
        owned_book(&mut tx, &user, b).await?;
    }
    if let Some(section) = &q.section_id {
        let exists = sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM sections s JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL AND (? IS NULL OR b.id=?))")
            .bind(section).bind(&user).bind(&q.book_id).bind(&q.book_id).fetch_one(&mut *tx).await.map_err(internal)?;
        if !exists {
            return Err(missing());
        }
    }
    let position = match q.order.as_deref() {
        None => false,
        Some("position") => true,
        _ => return Err(invalid()),
    };
    let scope = serde_json::to_string(&(&user, &q.book_id, &q.section_id, "bookmarks:position"))
        .map_err(internal)?;
    let mut before = i64::MAX;
    let mut before_id = String::new();
    if position {
        let page = crate::library::Page {
            cursor: q.cursor.clone(),
            limit: q.limit,
        };
        (before, before_id) = page.decode(&scope)?.unwrap_or((-1, String::new()));
    } else if let Some(cursor) = q.cursor {
        let (t, id) = cursor.split_once(':').ok_or_else(invalid)?;
        before = t.parse().map_err(|_| invalid())?;
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(invalid());
        }
        before_id = id.into();
    }
    let boundary = if position {
        "(m.char_offset>? OR (m.char_offset=? AND m.id>?)) ORDER BY m.char_offset ASC,m.id ASC"
    } else {
        "(m.created_at_ms<? OR (m.created_at_ms=? AND m.id<?)) ORDER BY m.created_at_ms DESC,m.id DESC"
    };
    let rows=sqlx::query(&format!("{SELECT} AND (? IS NULL OR m.book_id=?) AND (? IS NULL OR m.section_id=?) AND {boundary} LIMIT ?")).bind(&user).bind(&user).bind(&q.book_id).bind(&q.book_id).bind(&q.section_id).bind(&q.section_id).bind(before).bind(before).bind(before_id).bind(n+1).fetch_all(&mut *tx).await.map_err(internal)?;
    let items: Vec<_> = rows.iter().take(n as usize).map(view).collect();
    let cursor = if rows.len() > n as usize {
        items.last().map(|v| {
            if position {
                crate::library::cursor(
                    &scope,
                    v["char_offset"].as_i64().unwrap(),
                    v["id"].as_str().unwrap(),
                )
            } else {
                format!("{}:{}", v["created_at_ms"], v["id"].as_str().unwrap())
            }
        })
    } else {
        None
    };
    Ok(Json(json!({"items":items,"next_cursor":cursor})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BookmarkList {
    book_id: Option<String>,
    section_id: Option<String>,
    order: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}
async fn update(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(b): StrictJson<Note>,
) -> Result<Json<Value>> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    one(&mut tx, &user, &id).await?;
    note(&b.note)?;
    sqlx::query("UPDATE bookmarks SET note=? WHERE id=? AND user_id=?")
        .bind(b.note)
        .bind(&id)
        .bind(&user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = one(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
async fn delete(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<StatusCode> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    one(&mut tx, &user, &id).await?;
    sqlx::query("DELETE FROM bookmarks WHERE id=? AND user_id=?")
        .bind(id)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
