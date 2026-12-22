//! 所有资源查询均通过所属书籍并按要求的可见范围执行。
use super::*;
use sqlx::{sqlite::SqliteRow, Row};
pub(super) async fn book_for_owner(
    tx: &mut Tx<'_>,
    user: &str,
    id: &str,
    trash: bool,
) -> Result<SqliteRow> {
    sqlx::query("SELECT * FROM books WHERE id=? AND owner_id=? AND (trashed_at_ms IS NOT NULL)=?")
        .bind(id)
        .bind(user)
        .bind(trash)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
pub(super) async fn chapter_for_owner(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<SqliteRow> {
    let row = sqlx::query("SELECT * FROM chapters WHERE id=?")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    book_for_owner(tx, user, row.get("book_id"), false).await?;
    Ok(row)
}
pub(super) async fn book_with_retained_cover(
    tx: &mut Tx<'_>,
    user: &str,
    id: &str,
) -> Result<SqliteRow> {
    // Covers are retained in trash; only this read ignores the active/trash split.
    sqlx::query("SELECT id,cover_path,cover_updated_at_ms FROM books WHERE id=? AND owner_id=?")
        .bind(id)
        .bind(user)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
pub(super) async fn revision_metadata(
    tx: &mut Tx<'_>,
    section: &str,
    id: &str,
) -> Result<SqliteRow> {
    sqlx::query("SELECT id,number,char_count,origin,created_at_ms FROM section_revisions WHERE id=? AND section_id=?").bind(id).bind(section).fetch_optional(&mut **tx).await.map_err(internal)?.ok_or_else(missing)
}
pub(super) async fn section_for_owner(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<SqliteRow> {
    let row = sqlx::query("SELECT * FROM sections WHERE id=?")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    chapter_for_owner(tx, user, row.get("chapter_id")).await?;
    Ok(row)
}
pub(super) async fn revision_for_section(
    tx: &mut Tx<'_>,
    section: &str,
    id: &str,
) -> Result<SqliteRow> {
    sqlx::query("SELECT * FROM section_revisions WHERE id=? AND section_id=?")
        .bind(id)
        .bind(section)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
