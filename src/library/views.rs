use super::*;
use crate::audio::renditions::{self, JobDetails};
use serde_json::{json, Value};
use sqlx::{sqlite::SqliteRow, Row};
pub(crate) fn cover_url(row: &SqliteRow) -> Value {
    if row.get::<Option<String>, _>("cover_path").is_some() {
        json!(format!(
            "/api/v1/books/{}/cover?v={}",
            row.get::<String, _>("id"),
            row.get::<i64, _>("cover_updated_at_ms")
        ))
    } else {
        Value::Null
    }
}
pub(crate) async fn book(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<Value> {
    let b = access::book_for_owner(tx, user, id, false).await?;
    let chapters = sqlx::query("SELECT * FROM chapters WHERE book_id=? ORDER BY position")
        .bind(id)
        .fetch_all(&mut **tx)
        .await
        .map_err(internal)?;
    // Project the whole book at once. Import commit builds this view while
    // holding the writer, so avoid round trips for each chapter and section.
    let sections = sqlx::query(
        "SELECT s.id,s.chapter_id,s.title,s.position,s.version,s.current_revision_id,
                r.char_count,r.number,
                (SELECT count(*) FROM audio_renditions a WHERE a.section_id=s.id) AS rendition_count,
                EXISTS(SELECT 1 FROM eligible_recordings a
                       WHERE a.section_id=s.id AND a.section_revision_id=s.current_revision_id) AS has_current,
                EXISTS(SELECT 1 FROM tts_jobs j WHERE j.section_id=s.id AND j.owner_id=?
                       AND j.status IN ('queued','running','retry_wait','paused','failed')) AS has_jobs
         FROM chapters c JOIN sections s ON s.chapter_id=c.id
         JOIN section_revisions r ON r.id=s.current_revision_id AND r.section_id=s.id
         WHERE c.book_id=? ORDER BY c.position,s.position",
    )
    .bind(user)
    .bind(id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let mut sections = sections.into_iter().peekable();
    let mut items = Vec::new();
    for c in chapters {
        let chapter_id: &str = c.get("id");
        let mut section_items = Vec::new();
        while let Some(s) = sections.next_if(|s| s.get::<&str, _>("chapter_id") == chapter_id) {
            let id: &str = s.get("id");
            let count: i64 = s.get("rendition_count");
            let current: bool = s.get("has_current");
            let jobs = if s.get("has_jobs") {
                renditions::jobs(
                    tx,
                    user,
                    id,
                    s.get("current_revision_id"),
                    JobDetails::Status,
                )
                .await?
            } else {
                Vec::new()
            };
            let state = if jobs.iter().any(|j| {
                j["status"] == "running"
                    || (matches!(j["status"].as_str(), Some("queued" | "retry_wait"))
                        && matches!(
                            j["phase"].as_str(),
                            Some(
                                "queued"
                                    | "waiting_gpu"
                                    | "recovering"
                                    | "loading"
                                    | "synthesis_qa"
                                    | "repairing"
                                    | "encoding"
                                    | "poll"
                            )
                        ))
            }) {
                "running"
            } else if jobs.iter().any(|j| {
                ["queued", "retry_wait", "paused"].contains(&j["status"].as_str().unwrap_or(""))
            }) {
                "queued"
            } else if jobs.iter().any(|j| j["status"] == "failed") {
                "failed"
            } else if current {
                "current"
            } else if count > 0 {
                "outdated_only"
            } else {
                "none"
            };
            section_items.push(json!({"id":id,"title":s.get::<&str,_>("title"),"position":s.get::<i64,_>("position"),"version":s.get::<i64,_>("version"),"char_count":s.get::<i64,_>("char_count"),"revision_number":s.get::<i64,_>("number"),"audio":{"state":state,"rendition_count":count,"has_current":current}}));
        }
        items.push(json!({"id":chapter_id,"title":c.get::<String,_>("title"),"position":c.get::<i64,_>("position"),"version":c.get::<i64,_>("version"),"sections":section_items}));
    }
    Ok(
        json!({"id":id,"title":b.get::<String,_>("title"),"author":b.get::<String,_>("author"),"cover_url":cover_url(&b),"version":b.get::<i64,_>("version"),"created_at_ms":b.get::<i64,_>("created_at_ms"),"updated_at_ms":b.get::<i64,_>("updated_at_ms"),"chapters":items}),
    )
}
fn neighbor(s: &SqliteRow) -> Value {
    json!({"section_id":s.get::<String,_>("id"),"chapter_id":s.get::<String,_>("chapter_id"),"title":s.get::<String,_>("title")})
}
pub(crate) async fn section(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<Value> {
    let s = access::section_for_owner(tx, user, id).await?;
    let c = access::chapter_for_owner(tx, user, s.get("chapter_id")).await?;
    let b = access::book_for_owner(tx, user, c.get("book_id"), false).await?;
    let r = access::revision_metadata(tx, id, s.get("current_revision_id")).await?;
    let ordered=sqlx::query("SELECT s.id,s.chapter_id,s.title FROM sections s JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=? ORDER BY c.position,s.position").bind(b.get::<String,_>("id")).fetch_all(&mut **tx).await.map_err(internal)?;
    let index = ordered
        .iter()
        .position(|row| row.get::<String, _>("id") == id)
        .ok_or_else(missing)?;
    Ok(
        json!({"id":id,"book_id":b.get::<String,_>("id"),"chapter_id":s.get::<String,_>("chapter_id"),"title":s.get::<String,_>("title"),"position":s.get::<i64,_>("position"),"version":s.get::<i64,_>("version"),"book_title":b.get::<String,_>("title"),"chapter_title":c.get::<String,_>("title"),"current_revision":{"id":r.get::<String,_>("id"),"number":r.get::<i64,_>("number"),"char_count":r.get::<i64,_>("char_count"),"origin":r.get::<String,_>("origin"),"created_at_ms":r.get::<i64,_>("created_at_ms")},"prev":index.checked_sub(1).map(|i|neighbor(&ordered[i])),"next":ordered.get(index+1).map(neighbor)}),
    )
}
