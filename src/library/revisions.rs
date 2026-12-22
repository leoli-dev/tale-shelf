use super::*;
use crate::http::StrictJson;
use crate::http::StrictQuery as Query;
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Row;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/sections/{id}/revisions", get(list).post(edit))
        .route(
            "/api/v1/sections/{id}/revisions/{revision_id}/restore",
            post(restore),
        )
}
pub(crate) fn normalize(text: &str) -> Result<String> {
    let text = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if text.chars().count() > 500000 {
        return Err(fail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "SECTION_TOO_LARGE",
            "每节正文不能超过五十万字",
        ));
    }
    Ok(text)
}
#[test]
fn normalized_revision_boundary() {
    assert!(normalize(&"汉".repeat(500_000)).is_ok());
    assert!(normalize(&"汉".repeat(500_001)).is_err());
}

pub(super) struct NewRevision<'a> {
    pub id: &'a str,
    pub section: &'a str,
    pub number: i64,
    pub text: &'a str,
    pub origin: &'a str,
    pub restored: Option<&'a str>,
    pub user: &'a str,
}
pub(super) async fn insert(tx: &mut Tx<'_>, r: NewRevision<'_>) -> Result<()> {
    sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,restored_from_revision_id,created_by,created_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?)").bind(r.id).bind(r.section).bind(r.number).bind(r.text).bind(r.text.chars().count() as i64).bind(format!("{:x}",Sha256::digest(r.text.as_bytes()))).bind(r.origin).bind(r.restored).bind(r.user).bind(auth::now_ms()).execute(&mut **tx).await.map_err(internal)?;
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    base_revision_id: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    base_revision_id: String,
}
async fn edit(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<Edit>,
) -> Result<Response> {
    change(
        state,
        headers,
        id,
        input.base_revision_id,
        Some(input.text),
        None,
    )
    .await
}
async fn restore(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path((id, revision)): Path<(String, String)>,
    StrictJson(input): StrictJson<Restore>,
) -> Result<Response> {
    change(
        state,
        headers,
        id,
        input.base_revision_id,
        None,
        Some(revision),
    )
    .await
}
async fn change(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    base: String,
    text: Option<String>,
    restored: Option<String>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let s = access::section_for_owner(&mut tx, &user, &id).await?;
    let old = if let Some(ref r) = restored {
        Some(access::revision_for_section(&mut tx, &id, r).await?)
    } else {
        None
    };
    let current: String = s.get("current_revision_id");
    if current != base {
        return Err(fail(
            StatusCode::CONFLICT,
            "REVISION_CONFLICT",
            "正文已更新，请刷新后重试",
        )
        .with_current_revision(current));
    }
    let r = access::revision_for_section(&mut tx, &id, &current).await?;
    let text = if let Some(old) = old {
        old.get::<String, _>("text")
    } else {
        normalize(text.as_deref().unwrap())?
    };
    if restored.is_none() && text == r.get::<String, _>("text") {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "NO_CHANGE",
            "正文没有变化",
        ));
    }
    let rev = uuid::Uuid::new_v4().to_string();
    insert(
        &mut tx,
        NewRevision {
            id: &rev,
            section: &id,
            number: r.get::<i64, _>("number") + 1,
            text: &text,
            origin: if restored.is_some() {
                "restore"
            } else {
                "edit"
            },
            restored: restored.as_deref(),
            user: &user,
        },
    )
    .await?;
    sqlx::query("UPDATE sections SET current_revision_id=?,version=version+1,updated_at_ms=max(updated_at_ms+1,?) WHERE id=?").bind(rev).bind(auth::now_ms()).bind(&id).execute(&mut *tx).await.map_err(internal)?;
    let value = views::section(&mut tx, &user, &id).await?;
    let v = s.get::<i64, _>("version") + 1;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::CREATED, value, v))
}
async fn list(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(page): Query<Page>,
) -> Result<Response> {
    list_transaction(state, headers, id, page).await
}

async fn list_transaction(
    state: LibraryState,
    headers: HeaderMap,
    id: String,
    page: Page,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let s = access::section_for_owner(&mut tx, &user, &id).await?;
    let limit = page.limit()?;
    let scope = format!("{user}:revisions:{id}");
    let after = page.decode(&scope)?.map(|v| v.0).unwrap_or(i64::MAX);
    let rows=sqlx::query("SELECT r.id,r.number,r.char_count,r.origin,r.source_name,r.source_encoding,r.created_at_ms,old.number AS restored_from_number FROM section_revisions r LEFT JOIN section_revisions old ON old.id=r.restored_from_revision_id AND old.section_id=r.section_id WHERE r.section_id=? AND r.number<? ORDER BY r.number DESC LIMIT ?").bind(&id).bind(after).bind(limit+1).fetch_all(&mut *tx).await.map_err(internal)?;
    let next = if rows.len() > limit as usize {
        let r = &rows[limit as usize - 1];
        Some(cursor(&scope, r.get("number"), r.get("id")))
    } else {
        None
    };
    let items:Vec<_>=rows.iter().take(limit as usize).map(|r|json!({"id":r.get::<String,_>("id"),"number":r.get::<i64,_>("number"),"char_count":r.get::<i64,_>("char_count"),"origin":r.get::<String,_>("origin"),"source_name":r.get::<Option<String>,_>("source_name"),"source_encoding":r.get::<Option<String>,_>("source_encoding"),"restored_from_number":r.get::<Option<i64>,_>("restored_from_number"),"created_at_ms":r.get::<i64,_>("created_at_ms"),"is_current":r.get::<String,_>("id")==s.get::<String,_>("current_revision_id")})).collect();
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"items":items,"next_cursor":next})).into_response())
}
