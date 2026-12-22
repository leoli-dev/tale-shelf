pub mod decode;
mod folder;
mod replay;
pub(crate) mod txt;
use crate::library::{import::*, LibraryState};
use axum::{extract::DefaultBodyLimit, Router};
type Result<T> = std::result::Result<T, crate::error::ApiError>;
pub(crate) fn routes(state: LibraryState) -> Router {
    Router::new()
        .merge(folder::routes())
        .merge(txt::routes())
        .layer(DefaultBodyLimit::max(5 * 1024 * 1024 + 64 * 1024))
        .with_state(state)
}
/// SQLite 级联操作将清单里的每个原始文件路径加入队列，包括上传中断的文件。
pub(crate) async fn expire(
    pool: &sqlx::SqlitePool,
    now: i64,
) -> std::result::Result<u64, sqlx::Error> {
    Ok(sqlx::query("DELETE FROM imports WHERE updated_at_ms<?")
        .bind(now - 7 * 86_400_000)
        .execute(pool)
        .await?
        .rows_affected())
}
