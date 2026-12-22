use super::ordering::{self, Parent};
use super::*;
use crate::http::StrictJson;
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{patch, post, put},
};
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/books/{book_id}/chapters", post(create))
        .route("/api/v1/chapters/{id}", patch(edit).delete(remove))
        .route("/api/v1/books/{book_id}/chapter-order", put(order))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    #[serde(default, deserialize_with = "non_null")]
    position: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rename {
    pub title: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    chapter_ids: Vec<String>,
}
async fn create(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(book): Path<String>,
    StrictJson(input): StrictJson<Create>,
) -> Result<Response> {
    create_transaction(state, headers, book, input).await
}

async fn create_transaction(
    state: LibraryState,
    headers: HeaderMap,
    book: String,
    input: Create,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &book, false).await?;
    precondition(&headers, b.get("version"))?;
    let mut ids = ordering::ids(&mut tx, Parent::Book(&book)).await?;
    let id = super::import::chapter(&mut tx, &book, &input.title).await?;
    ordering::insert(&mut ids, id.clone(), input.position)?;
    ordering::reposition(&mut tx, Parent::Book(&book), &ids).await?;
    let v = ordering::bump(&mut tx, Parent::Book(&book)).await?;
    let value = views::book(&mut tx, &user, &book).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::CREATED, value, v))
}
async fn edit(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<Rename>,
) -> Result<Response> {
    edit_transaction(state, headers, id, input).await
}

async fn edit_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    input: Rename,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let c = access::chapter_for_owner(&mut tx, &user, &id).await?;
    precondition(&headers, c.get("version"))?;
    title(&input.title)?;
    sqlx::query("UPDATE chapters SET title=? WHERE id=?")
        .bind(input.title)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = ordering::bump(&mut tx, Parent::Chapter(&id)).await?;
    let value = views::book(&mut tx, &user, c.get("book_id")).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn order(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(book): Path<String>,
    StrictJson(input): StrictJson<Order>,
) -> Result<Response> {
    order_transaction(state, headers, book, input).await
}

async fn order_transaction(
    state: LibraryState,
    headers: HeaderMap,
    book: String,
    input: Order,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &book, false).await?;
    precondition(&headers, b.get("version"))?;
    let ids = ordering::ids(&mut tx, Parent::Book(&book)).await?;
    ordering::permutation(&ids, &input.chapter_ids)?;
    ordering::reposition(&mut tx, Parent::Book(&book), &input.chapter_ids).await?;
    let v = ordering::bump(&mut tx, Parent::Book(&book)).await?;
    let value = views::book(&mut tx, &user, &book).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn remove(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    remove_transaction(state, headers, id).await
}

async fn remove_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let c = access::chapter_for_owner(&mut tx, &user, &id).await?;
    let book: String = c.get("book_id");
    let b = access::book_for_owner(&mut tx, &user, &book, false).await?;
    precondition(&headers, b.get("version"))?;
    sqlx::query("DELETE FROM chapters WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let ids = ordering::ids(&mut tx, Parent::Book(&book)).await?;
    ordering::reposition(&mut tx, Parent::Book(&book), &ids).await?;
    let v = ordering::bump(&mut tx, Parent::Book(&book)).await?;
    tx.commit().await.map_err(internal)?;
    Ok(empty(Some(v)))
}
