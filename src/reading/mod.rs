mod bookmarks;
mod preferences;
mod progress;

use crate::http::{StrictJson, StrictQuery};
use crate::library::{begin, internal, invalid, missing, LibraryState};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, Sqlite, Transaction};
type Tx<'a> = Transaction<'a, Sqlite>;
type Result<T> = std::result::Result<T, crate::error::ApiError>;

pub(crate) fn routes(state: LibraryState) -> Router {
    Router::new()
        .merge(bookmarks::routes())
        .merge(preferences::routes())
        .merge(progress::routes())
        .with_state(state)
}

// Read ownership, hierarchy and the immutable revision in the same transaction.
async fn anchor(
    tx: &mut Tx<'_>,
    user: &str,
    section: &str,
    revision: &str,
    offset: i64,
) -> Result<sqlx::sqlite::SqliteRow> {
    let row=sqlx::query("SELECT b.id book_id,b.title book_title,c.id chapter_id,c.title chapter_title,s.id section_id,s.title section_title,s.current_revision_id,r.id revision_id,r.number revision_number,r.text,r.char_count FROM section_revisions r JOIN sections s ON s.id=r.section_id JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id WHERE s.id=? AND r.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL").bind(section).bind(revision).bind(user).fetch_optional(&mut **tx).await.map_err(internal)?.ok_or_else(missing)?;
    if offset < 0 || offset > row.get::<i64, _>("char_count") {
        return Err(invalid());
    }
    Ok(row)
}
async fn owned_book(tx: &mut Tx<'_>, user: &str, book: &str) -> Result<()> {
    if !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM books WHERE id=? AND owner_id=? AND trashed_at_ms IS NULL)",
    )
    .bind(book)
    .bind(user)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?
    {
        return Err(missing());
    }
    Ok(())
}
fn limit(value: Option<i64>) -> Result<i64> {
    let n = value.unwrap_or(50);
    if !(1..=100).contains(&n) {
        Err(invalid())
    } else {
        Ok(n)
    }
}
