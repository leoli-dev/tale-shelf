use super::ordering::{self, Parent};
use super::*;
use crate::http::{StrictJson, StrictQuery as Query};
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post, put},
};
use serde_json::json;
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/chapters/{chapter_id}/sections", post(create))
        .route(
            "/api/v1/sections/{id}",
            get(detail).patch(edit).delete(remove),
        )
        .route("/api/v1/sections/{id}/text", get(text))
        .route("/api/v1/chapters/{chapter_id}/section-order", put(order))
        .route("/api/v1/sections/{id}/move", post(move_section))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    text: String,
    #[serde(default)]
    confirmed_factory_replacements: usize,
    #[serde(default, deserialize_with = "non_null")]
    position: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextQuery {
    revision_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    section_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    target_chapter_id: String,
    target_chapter_version: i64,
    #[serde(default, deserialize_with = "non_null")]
    position: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedParent {
    expected_chapter_id: Option<String>,
}
impl ExpectedParent {
    fn check(&self, headers: &HeaderMap, current: &str, version: i64) -> Result<()> {
        let expected = self.expected_chapter_id.as_deref().ok_or_else(|| {
            fail(
                StatusCode::PRECONDITION_REQUIRED,
                "PRECONDITION_REQUIRED",
                "请提供预期所在章",
            )
        })?;
        let expected = uuid::Uuid::parse_str(expected).map_err(|_| {
            fail(
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY",
                "预期所在章标识格式无效",
            )
        })?;
        precondition(headers, version)?;
        if expected.to_string() != current {
            return Err(fail(
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
                "节已移动，请刷新后重试",
            ));
        }
        Ok(())
    }
}
async fn create(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(chapter): Path<String>,
    request: axum::extract::Request,
) -> Result<Response> {
    use axum::extract::FromRequest;
    if headers
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| s.starts_with("multipart/form-data"))
    {
        return crate::import::txt::create(state, headers, chapter, request).await;
    }
    let StrictJson(input) = StrictJson::<Create>::from_request(request, &state).await?;
    create_transaction(state, headers, chapter, input).await
}

async fn create_transaction(
    state: LibraryState,
    headers: HeaderMap,
    chapter: String,
    input: Create,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let c = access::chapter_for_owner(&mut tx, &user, &chapter).await?;
    precondition(&headers, c.get("version"))?;
    let (text, replacements) = super::import::prepare_text(&input.text)?;
    if input.confirmed_factory_replacements != replacements {
        return Err(super::import::confirmation_required());
    }
    let (id, v) = super::import::section(
        &mut tx,
        &user,
        &chapter,
        super::import::Section {
            title: &input.title,
            text: &text,
            position: input.position,
            source: None,
        },
    )
    .await?;
    let value = views::section(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::CREATED, value, v))
}
async fn detail(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    detail_transaction(state, headers, id).await
}

async fn detail_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let value = views::section(&mut tx, &user, &id).await?;
    let v = value["version"].as_i64().unwrap();
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn text(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<TextQuery>,
) -> Result<Response> {
    text_transaction(state, headers, id, query).await
}

async fn text_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    query: TextQuery,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let s = access::section_for_owner(&mut tx, &user, &id).await?;
    let rev = query
        .revision_id
        .as_deref()
        .unwrap_or_else(|| s.get("current_revision_id"));
    let r = access::revision_for_section(&mut tx, &id, rev).await?;
    let value = json!({"revision_id":r.get::<String,_>("id"),"number":r.get::<i64,_>("number"),"char_count":r.get::<i64,_>("char_count"),"text":r.get::<String,_>("text")});
    tx.commit().await.map_err(internal)?;
    Ok(Json(value).into_response())
}
async fn edit(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<chapters::Rename>,
) -> Result<Response> {
    edit_transaction(state, headers, id, input).await
}

async fn edit_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    input: chapters::Rename,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let s = access::section_for_owner(&mut tx, &user, &id).await?;
    precondition(&headers, s.get("version"))?;
    title(&input.title)?;
    sqlx::query("UPDATE sections SET title=?,version=version+1,updated_at_ms=max(updated_at_ms+1,?) WHERE id=?").bind(input.title).bind(auth::now_ms()).bind(&id).execute(&mut *tx).await.map_err(internal)?;
    let v = s.get::<i64, _>("version") + 1;
    let value = views::section(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn order(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(chapter): Path<String>,
    StrictJson(input): StrictJson<Order>,
) -> Result<Response> {
    order_transaction(state, headers, chapter, input).await
}

async fn order_transaction(
    state: LibraryState,
    headers: HeaderMap,
    chapter: String,
    input: Order,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let c = access::chapter_for_owner(&mut tx, &user, &chapter).await?;
    precondition(&headers, c.get("version"))?;
    let ids = ordering::ids(&mut tx, Parent::Chapter(&chapter)).await?;
    ordering::permutation(&ids, &input.section_ids)?;
    ordering::reposition(&mut tx, Parent::Chapter(&chapter), &input.section_ids).await?;
    let v = ordering::bump(&mut tx, Parent::Chapter(&chapter)).await?;
    let value = views::book(&mut tx, &user, c.get("book_id")).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn move_section(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(expected): Query<ExpectedParent>,
    StrictJson(input): StrictJson<Move>,
) -> Result<Response> {
    move_section_transaction(state, headers, id, expected, input).await
}

async fn move_section_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    expected: ExpectedParent,
    input: Move,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let s = access::section_for_owner(&mut tx, &user, &id).await?;
    let source: String = s.get("chapter_id");
    let from = access::chapter_for_owner(&mut tx, &user, &source).await?;
    let to = access::chapter_for_owner(&mut tx, &user, &input.target_chapter_id).await?;
    let book: String = from.get("book_id");
    if to.get::<String, _>("book_id") != book {
        return Err(missing());
    }
    expected.check(&headers, &source, from.get("version"))?;
    if input.target_chapter_version != to.get::<i64, _>("version") {
        return Err(fail(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "目标章已更新，请刷新后重试",
        ));
    }
    let mut from_ids = ordering::ids(&mut tx, Parent::Chapter(&source)).await?;
    from_ids.retain(|i| i != &id);
    let v = if source == input.target_chapter_id {
        ordering::insert(&mut from_ids, id.clone(), input.position)?;
        ordering::reposition(&mut tx, Parent::Chapter(&source), &from_ids).await?;
        ordering::bump(&mut tx, Parent::Chapter(&source)).await?
    } else {
        let mut to_ids = ordering::ids(&mut tx, Parent::Chapter(&input.target_chapter_id)).await?;
        let end = to_ids.len() as i64;
        ordering::insert(&mut to_ids, id.clone(), input.position)?;
        sqlx::query("UPDATE sections SET chapter_id=?,position=? WHERE id=?")
            .bind(&input.target_chapter_id)
            .bind(end)
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        ordering::reposition(&mut tx, Parent::Chapter(&source), &from_ids).await?;
        ordering::reposition(&mut tx, Parent::Chapter(&input.target_chapter_id), &to_ids).await?;
        ordering::bump(&mut tx, Parent::Chapter(&input.target_chapter_id)).await?;
        ordering::bump(&mut tx, Parent::Chapter(&source)).await?
    };
    let value = views::book(&mut tx, &user, &book).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, v))
}
async fn remove(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(expected): Query<ExpectedParent>,
) -> Result<Response> {
    remove_transaction(state, headers, id, expected).await
}

async fn remove_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    expected: ExpectedParent,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let s = access::section_for_owner(&mut tx, &user, &id).await?;
    let chapter: String = s.get("chapter_id");
    let c = access::chapter_for_owner(&mut tx, &user, &chapter).await?;
    expected.check(&headers, &chapter, c.get("version"))?;
    sqlx::query("DELETE FROM sections WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let ids = ordering::ids(&mut tx, Parent::Chapter(&chapter)).await?;
    ordering::reposition(&mut tx, Parent::Chapter(&chapter), &ids).await?;
    let v = ordering::bump(&mut tx, Parent::Chapter(&chapter)).await?;
    tx.commit().await.map_err(internal)?;
    Ok(empty(Some(v)))
}
