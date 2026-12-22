use super::*;
use crate::library::{cursor, invalid, Page};
use axum::extract::{rejection::QueryRejection, Query};

pub(super) async fn list(
    State(s): State<LibraryState>,
    h: HeaderMap,
    query: std::result::Result<Query<Page>, QueryRejection>,
) -> std::result::Result<Json<Value>, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let Query(page) = query.map_err(|_| invalid())?;
    let limit = page.limit()?;
    let scope = format!("notifications:{user}");
    let (at, id) = page.decode(&scope)?.unwrap_or((i64::MAX, String::new()));
    let unread: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE owner_id=? AND read_at_ms IS NULL",
    )
    .bind(&user)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let mut rows=sqlx::query("SELECT n.*,r.reason,EXISTS(
 SELECT 1 FROM books b JOIN chapters ch ON ch.book_id=b.id JOIN sections s ON s.chapter_id=ch.id
 JOIN section_revisions t ON t.id=s.current_revision_id AND t.section_id=s.id
 WHERE b.owner_id=n.owner_id AND b.trashed_at_ms IS NULL AND b.id=n.book_id AND ch.id=n.chapter_id AND s.id=n.section_id
 ) AS available FROM notifications n JOIN alignment_removals r ON r.id=n.id AND r.owner_id=n.owner_id
 WHERE n.owner_id=? AND (n.created_at_ms,n.id)<(?,?) ORDER BY n.created_at_ms DESC,n.id DESC LIMIT ?")
 .bind(&user).bind(at).bind(id).bind(limit+1).fetch_all(&mut *tx).await.map_err(internal)?;
    let next = if rows.len() > limit as usize {
        rows.pop();
        let row = rows.last().unwrap();
        Some(cursor(&scope, row.get("created_at_ms"), row.get("id")))
    } else {
        None
    };
    let items:Vec<_>=rows.iter().map(|r|{
 let mut item=json!({"created_at_ms":r.get::<i64,_>("created_at_ms"),"generated_at_ms":r.get::<i64,_>("generated_at_ms"),"read":r.get::<Option<i64>,_>("read_at_ms").is_some()});
 for k in ["id","reason","book_title","chapter_title","section_title"]{item[k]=json!(r.get::<&str,_>(k));}
 item["voice_display_name"]=json!(failures::voice_label(r.get("voice_display_name"),None,false));
 for k in ["book_id","chapter_id","section_id"]{item[k]=json!(r.get::<bool,_>("available").then(||r.get::<&str,_>(k)));}
 item
 }).collect();
    Ok(Json(
        json!({"items":items,"next_cursor":next,"unread_count":unread}),
    ))
}

pub(super) async fn read(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<StatusCode, ApiError> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    if sqlx::query(
        "UPDATE notifications SET read_at_ms=coalesce(read_at_ms,?) WHERE id=? AND owner_id=?",
    )
    .bind(crate::auth::now_ms())
    .bind(id)
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected()
        != 1
    {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
