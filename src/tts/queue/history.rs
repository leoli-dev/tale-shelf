use super::*;
use axum::extract::Query;
use serde::Serialize;
pub(super) fn invalid_query() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_QUERY",
        "筛选条件格式不正确。",
        RequestId,
    )
}
const RETENTION: i64 = 30 * 86_400_000;
#[derive(Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    pub book_id: Option<String>,
    pub chapter_id: Option<String>,
}
impl Scope {
    fn matches(&self, j: &Value) -> bool {
        self.book_id.as_ref().is_none_or(|id| j["book_id"] == *id)
            && self
                .chapter_id
                .as_ref()
                .is_none_or(|id| j["chapter_id"] == *id)
    }
}
pub(super) fn filter_queue(view: &mut Value, scope: &Scope) {
    if scope.book_id.is_none() && scope.chapter_id.is_none() {
        return;
    }
    // A visible batch remains atomic: include all members when any active
    // member matches. Controls and counts continue to describe the whole batch.
    let batches: Vec<Value> = view["active"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|j| scope.matches(j))
        .filter_map(|j| j.get("batch_id").filter(|id| !id.is_null()).cloned())
        .collect();
    view["active"]
        .as_array_mut()
        .unwrap()
        .retain(|j| scope.matches(j) || batches.contains(&j["batch_id"]));
    view["batches"]
        .as_array_mut()
        .unwrap()
        .retain(|b| batches.contains(&b["id"]));
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoryQuery {
    status: String,
    book_id: Option<String>,
    chapter_id: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    owner: String,
    status: String,
    scope: Scope,
    at: i64,
    id: String,
    snapshot: i64,
}
pub(super) async fn history(
    State(s): State<LibraryState>,
    h: HeaderMap,
    query: Result<Query<HistoryQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, owner) = begin(&s, &h, false).await?;
    let Query(q) = query.map_err(|_| invalid_query())?;
    if !matches!(q.status.as_str(), "completed" | "failed") {
        return Err(invalid());
    }
    let limit = q.limit.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(invalid());
    }
    let scope = Scope {
        book_id: q.book_id,
        chapter_id: q.chapter_id,
    };
    let now = crate::auth::now_ms();
    let cursor: Option<Cursor> = q
        .cursor
        .map(|raw| serde_json::from_str(&raw).map_err(|_| invalid()))
        .transpose()?;
    if cursor.as_ref().is_some_and(|c| {
        c.owner != owner
            || c.status != q.status
            || c.scope != scope
            || c.snapshot > now
            || c.snapshot < now - RETENTION
    }) {
        return Err(invalid());
    }
    let snapshot = cursor.as_ref().map_or(now, |c| c.snapshot);
    let at = cursor.as_ref().map(|c| c.at);
    let id = cursor.as_ref().map(|c| c.id.as_str());
    let rows = sqlx::query(&format!("{} WHERE j.owner_id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL AND j.kind='section' AND j.status=? AND (j.finished_at_ms>=? OR EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=j.id AND a.current=1 AND a.phase='ready' AND a.failure_code IS NOT NULL)) AND j.finished_at_ms<=? AND (? IS NULL OR b.id=?) AND (? IS NULL OR c.id=?) AND (? IS NULL OR j.finished_at_ms<? OR (j.finished_at_ms=? AND j.id<?)) ORDER BY j.finished_at_ms DESC,j.id DESC LIMIT ?", views::PROJECTION))
        .bind(&owner).bind(&owner).bind(&q.status).bind(now-RETENTION).bind(snapshot)
        .bind(&scope.book_id).bind(&scope.book_id).bind(&scope.chapter_id).bind(&scope.chapter_id)
        .bind(at).bind(at).bind(at).bind(id).bind(limit+1).fetch_all(&mut *tx).await.map_err(internal)?;
    let more = rows.len() > limit as usize;
    let mut items = Vec::new();
    // Finished jobs have no queue position, so do not schedule provider work per row.
    let empty = std::collections::HashMap::new();
    for row in rows.iter().take(limit as usize) {
        items.push(views::project(&mut tx, row, Some(&empty)).await?);
    }
    let next = if more {
        let last = items.last().unwrap();
        Some(
            serde_json::to_string(&Cursor {
                owner: owner.clone(),
                status: q.status,
                scope,
                at: last["finished_at_ms"].as_i64().unwrap(),
                id: last["id"].as_str().unwrap().into(),
                snapshot,
            })
            .map_err(internal)?,
        )
    } else {
        None
    };
    Ok(Json(
        json!({"items": items, "next_cursor": next,"history_version":metadata_version(&mut tx,&owner,now).await?,"server_now_ms":now}),
    ))
}
async fn metadata_version(
    c: &mut SqliteConnection,
    owner: &str,
    now: i64,
) -> Result<String, ApiError> {
    let version: i64 = sqlx::query_scalar(
        "SELECT coalesce((SELECT version FROM queue_history_versions WHERE owner_id=?),0)",
    )
    .bind(owner)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    let mut expired = 0;
    for status in ["completed", "failed"] {
        let at:Option<i64>=sqlx::query_scalar("SELECT max(j.finished_at_ms) FROM tts_jobs j INDEXED BY tts_jobs_owner_history WHERE j.owner_id=? AND j.kind='section' AND j.status=? AND j.finished_at_ms<? AND NOT (j.status='failed' AND EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=j.id AND a.current=1 AND a.phase='ready' AND a.failure_code IS NOT NULL))").bind(owner).bind(status).bind(now-RETENTION).fetch_one(&mut *c).await.map_err(internal)?;
        expired = expired.max(at.unwrap_or(0));
    }
    Ok(format!("{version}:{expired}"))
}
pub(super) async fn filters(
    State(s): State<LibraryState>,
    h: HeaderMap,
    query: Result<Query<Scope>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, owner) = begin(&s, &h, false).await?;
    let Query(scope) = query.map_err(|_| invalid_query())?;
    let now = crate::auth::now_ms();
    let rows = sqlx::query("SELECT b.id AS book_id,b.title AS book_title,c.id AS chapter_id,c.title AS chapter_title,c.position AS chapter_position,j.status,count(*) AS n FROM tts_jobs j JOIN sections s ON s.id=j.section_id JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id WHERE j.owner_id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL AND j.kind='section' AND (j.status IN ('running','queued','paused','retry_wait') OR (j.status IN ('completed','failed') AND j.finished_at_ms>=? AND j.finished_at_ms<=?) OR (j.status='failed' AND EXISTS(SELECT 1 FROM tts_factory_attempts a WHERE a.job_id=j.id AND a.current=1 AND a.phase='ready' AND a.failure_code IS NOT NULL))) GROUP BY b.id,c.id,j.status ORDER BY b.title,b.id,c.position,c.id")
        .bind(&owner).bind(&owner).bind(now-RETENTION).bind(now).fetch_all(&mut *tx).await.map_err(internal)?;
    let mut books = Vec::<Value>::new();
    let mut counts = json!({"active":0,"completed":0,"failed":0});
    for row in rows {
        let bid: String = row.get("book_id");
        let cid: String = row.get("chapter_id");
        if !books.iter().any(|b| b["id"] == bid) {
            books.push(json!({"id":bid,"title":row.get::<String,_>("book_title"),"chapters":[]}));
        }
        let book = books.iter_mut().find(|b| b["id"] == bid).unwrap();
        if !book["chapters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == cid)
        {
            book["chapters"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":cid,"title":row.get::<String,_>("chapter_title")}));
        }
        if scope.book_id.as_ref().is_none_or(|id| *id == bid)
            && scope.chapter_id.as_ref().is_none_or(|id| *id == cid)
        {
            let status: &str = row.get("status");
            let key = if matches!(status, "completed" | "failed") {
                status
            } else {
                "active"
            };
            counts[key] = json!(counts[key].as_i64().unwrap() + row.get::<i64, _>("n"));
        }
    }
    Ok(Json(
        json!({"books":books,"counts":counts,"history_version":metadata_version(&mut tx,&owner,now).await?}),
    ))
}
