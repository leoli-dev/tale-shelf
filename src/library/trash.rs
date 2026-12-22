use super::*;
use crate::http::StrictQuery as Query;
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{delete, get, post},
};
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/trash/books", get(list).delete(clear))
        .route("/api/v1/trash/books/{id}", delete(purge))
        .route("/api/v1/trash/books/{id}/restore", post(restore))
}
async fn list(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Response> {
    books::list_books(state, headers, page, true, None).await
}
async fn restore(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    restore_transaction(state, headers, id).await
}

async fn restore_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &id, true).await?;
    precondition(&headers, b.get("version"))?;
    sqlx::query("UPDATE books SET trashed_at_ms=NULL WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = ordering::bump(&mut tx, ordering::Parent::Book(&id)).await?;
    tx.commit().await.map_err(internal)?;
    Ok(empty(Some(v)))
}
async fn purge(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    purge_transaction(state, headers, id).await
}

async fn purge_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &id, true).await?;
    precondition(&headers, b.get("version"))?;
    sqlx::query("DELETE FROM books WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(empty(None))
}
async fn clear(State(state): State<LibraryState>, headers: HeaderMap) -> Result<Response> {
    clear_transaction(state, headers).await
}

async fn clear_transaction(state: LibraryState, headers: HeaderMap) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    sqlx::query("DELETE FROM books WHERE owner_id=? AND trashed_at_ms IS NOT NULL")
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(empty(None))
}
