use super::*;
use crate::http::StrictQuery as Query;
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::get,
};
use serde_json::{json, Value};
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/books", get(list).post(create))
        .route(
            "/api/v1/books/{id}",
            get(get_book).patch(edit).delete(remove),
        )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    #[serde(default)]
    author: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BookQuery {
    cursor: Option<String>,
    limit: Option<i64>,
    q: Option<String>,
    sort: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default, deserialize_with = "non_null")]
    title: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    author: Option<String>,
}
fn author(a: &str) -> Result<()> {
    if a.chars().count() > 200 || a.contains('\0') {
        return Err(invalid());
    }
    Ok(())
}
async fn create(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    crate::http::StrictJson(input): crate::http::StrictJson<Create>,
) -> Result<Response> {
    create_transaction(state, headers, input).await
}

async fn create_transaction(
    state: LibraryState,
    headers: HeaderMap,
    input: Create,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let id = super::import::book(&mut tx, &user, &input.title, &input.author).await?;
    let value = views::book(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::CREATED, value, 1))
}
async fn get_book(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    get_book_transaction(state, headers, id).await
}

async fn get_book_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let value = views::book(&mut tx, &user, &id).await?;
    let version = value["version"].as_i64().unwrap();
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::OK, value, version))
}
async fn edit(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    crate::http::StrictJson(input): crate::http::StrictJson<Edit>,
) -> Result<Response> {
    edit_transaction(state, headers, id, input).await
}

async fn edit_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    input: Edit,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let b = access::book_for_owner(&mut tx, &user, &id, false).await?;
    precondition(&headers, b.get("version"))?;
    if input.title.is_none() && input.author.is_none() {
        return Err(invalid());
    }
    if let Some(ref t) = input.title {
        title(t)?;
    }
    if let Some(ref a) = input.author {
        author(a)?;
    }
    sqlx::query("UPDATE books SET title=coalesce(?,title),author=coalesce(?,author) WHERE id=?")
        .bind(input.title)
        .bind(input.author)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = ordering::bump(&mut tx, ordering::Parent::Book(&id)).await?;
    let value = views::book(&mut tx, &user, &id).await?;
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
    let b = access::book_for_owner(&mut tx, &user, &id, false).await?;
    precondition(&headers, b.get("version"))?;
    sqlx::query("UPDATE books SET trashed_at_ms=? WHERE id=?")
        .bind(auth::now_ms())
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = ordering::bump(&mut tx, ordering::Parent::Book(&id)).await?;
    tx.commit().await.map_err(internal)?;
    Ok(empty(Some(v)))
}
pub(super) async fn list_books(
    state: LibraryState,
    headers: HeaderMap,
    page: Page,
    trash: bool,
    q: Option<String>,
) -> Result<Response> {
    sorted_books(state, headers, page, trash, q, None).await
}
async fn sorted_books(
    state: LibraryState,
    headers: HeaderMap,
    page: Page,
    trash: bool,
    q: Option<String>,
    sort: Option<String>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let limit = page.limit()?;
    let q = q.as_deref().unwrap_or("");
    use base64::Engine;
    let mode = sort.as_deref().unwrap_or("updated");
    if sort.is_some() && !["activity", "title"].contains(&mode) {
        return Err(invalid());
    }
    let scope = if mode == "updated" {
        format!("{user}:{}:{q}", if trash { "trash" } else { "books" })
    } else {
        serde_json::to_string(&(&user, trash, q, mode)).map_err(internal)?
    };
    let (key, id) = if mode == "title" {
        match page.cursor.as_ref().filter(|c| !c.is_empty()) {
            None => (None, String::new()),
            Some(c) => {
                let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(c)
                    .map_err(|_| invalid())?;
                let (s, k, id): (String, String, String) =
                    serde_json::from_slice(&bytes).map_err(|_| invalid())?;
                if s != scope || uuid::Uuid::parse_str(&id).is_err() {
                    return Err(invalid());
                }
                (Some(k), id)
            }
        }
    } else {
        let (time, id) = page.decode(&scope)?.unwrap_or((i64::MAX, String::new()));
        (Some(time.to_string()), id)
    };
    let sort_key = match mode {
        "activity" => "activity_ms",
        "title" => "title",
        _ => "updated_at_ms",
    };
    let predicate = if mode == "title" {
        "(? IS NULL OR title>? OR (title=? AND id>?))"
    } else {
        "(CAST(? AS INTEGER)>SORT OR (SORT=CAST(? AS INTEGER) AND id<?))"
    };
    let predicate = predicate.replace("SORT", sort_key);
    // Bound the page before touching chapter/section/revision projections. Listening is
    // joined once on its owner/book primary key and reused for activity and the badge.
    let direction = if mode == "title" { "ASC" } else { "DESC" };
    let query = format!(
        r#"
        WITH candidates AS MATERIALIZED (
            SELECT b.*, p.section_id AS read_section_id,
                   (l.book_id IS NOT NULL) AS has_listening,
                   max(b.updated_at_ms, coalesce(p.updated_at_ms,0),
                       coalesce(l.updated_at_ms,0)) AS activity_ms
            FROM books b
            LEFT JOIN reading_progress p ON p.book_id=b.id AND p.user_id=b.owner_id
            LEFT JOIN listening_state l ON l.book_id=b.id AND l.user_id=b.owner_id
            WHERE b.owner_id=? AND (b.trashed_at_ms IS NOT NULL)=?
              AND (instr(lower(b.title),lower(?))>0 OR instr(lower(b.author),lower(?))>0)
        ), page AS MATERIALIZED (
            SELECT * FROM candidates WHERE {predicate}
            ORDER BY {sort_key} {direction}, id {direction} LIMIT ?
        )
        SELECT page.*,
          (SELECT count(*) FROM chapters ch WHERE ch.book_id=page.id) AS chapter_count,
          (SELECT count(*) FROM sections sec JOIN chapters ch ON ch.id=sec.chapter_id
           WHERE ch.book_id=page.id) AS section_count,
          (SELECT coalesce(sum(rev.char_count),0) FROM sections sec
           JOIN chapters ch ON ch.id=sec.chapter_id
           JOIN section_revisions rev ON rev.id=sec.current_revision_id
           WHERE ch.book_id=page.id) AS char_count,
          (SELECT 1.0+count(*) FROM sections prior
           JOIN chapters pc ON pc.id=prior.chapter_id
           WHERE pc.book_id=page.id AND
             (pc.position<c.position OR (pc.position=c.position AND prior.position<s.position))
          ) AS read_ordinal,
          (s.id IS NOT NULL AND c.id IS NOT NULL) AS has_reading
        FROM page
        LEFT JOIN sections s ON s.id=page.read_section_id
        LEFT JOIN chapters c ON c.id=s.chapter_id AND c.book_id=page.id
        ORDER BY page.{sort_key} {direction}, page.id {direction}
    "#
    );
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM books WHERE owner_id=? AND (trashed_at_ms IS NOT NULL)=? AND (instr(lower(title),lower(?))>0 OR instr(lower(author),lower(?))>0)"
    ).bind(&user).bind(trash).bind(q).bind(q).fetch_one(&mut *tx).await.map_err(internal)?;
    let rows = sqlx::query(&query)
        .bind(&user)
        .bind(trash)
        .bind(q)
        .bind(q)
        .bind(&key)
        .bind(&key)
        .bind(if mode == "title" {
            key.as_deref().unwrap_or("")
        } else {
            &id
        });
    let rows = if mode == "title" {
        rows.bind(&id)
    } else {
        rows
    };
    let rows = rows
        .bind(limit + 1)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
    let next = if rows.len() > limit as usize {
        let last = &rows[limit as usize - 1];
        Some(if mode == "title" {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&(
                    &scope,
                    last.get::<String, _>("title"),
                    last.get::<String, _>("id"),
                ))
                .map_err(internal)?,
            )
        } else {
            cursor(&scope, last.get(sort_key), last.get("id"))
        })
    } else {
        None
    };
    let items:Vec<Value>=rows.iter().take(limit as usize).map(|b| {
        let mut item=json!({"id":b.get::<String,_>("id"),"title":b.get::<String,_>("title"),"author":b.get::<String,_>("author"),"cover_url":views::cover_url(b),"chapter_count":b.get::<i64,_>("chapter_count"),"section_count":b.get::<i64,_>("section_count")});
        if trash {item["version"]=json!(b.get::<i64,_>("version"));item["trashed_at_ms"]=json!(b.get::<i64,_>("trashed_at_ms"));}else{item["has_listening"]=json!(b.get::<bool,_>("has_listening"));item["read_ratio"]=json!(b.get::<Option<f64>,_>("read_ordinal").filter(|_|b.get::<bool,_>("has_reading") && b.get::<i64,_>("section_count")>0).map(|n|n/b.get::<i64,_>("section_count") as f64));item["char_count"]=json!(b.get::<i64,_>("char_count"));item["updated_at_ms"]=json!(b.get::<i64,_>("updated_at_ms"));}item
    }).collect();
    tx.commit().await.map_err(internal)?;
    let mut response = json!({"items":items,"next_cursor":next});
    if !trash {
        response["total"] = json!(total);
    }
    Ok(Json(response).into_response())
}
async fn list(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Query(query): Query<BookQuery>,
) -> Result<Response> {
    sorted_books(
        state,
        headers,
        Page {
            cursor: query.cursor,
            limit: query.limit,
        },
        false,
        query.q,
        query.sort,
    )
    .await
}
