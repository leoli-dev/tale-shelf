use super::*;
use crate::http::StrictJson;
use diagnostics::*;
mod failures;
mod inbox;
mod removal;
use crate::{
    http::{ApiError, RequestId},
    library::{begin, internal, missing, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

pub(crate) fn routes() -> Router<LibraryState> {
    Router::new()
        .route(
            "/api/v1/admin/alignment/failures/{id}/remove-preview",
            get(removal::preview),
        )
        .route(
            "/api/v1/admin/alignment/failures/{id}/remove",
            axum::routing::post(removal::remove),
        )
        .route("/api/v1/me/notifications", get(inbox::list))
        .route(
            "/api/v1/me/notifications/{id}/read",
            axum::routing::post(inbox::read),
        )
        .route(
            "/api/v1/admin/alignment/failures/{id}/retry",
            get(progress).post(retry),
        )
        .route("/api/v1/admin/alignment/failures", get(failures::list))
        .route("/api/v1/audio/{id}/alignment", get(status).post(force))
        .route("/api/v1/audio/{id}/subtitles.srt", get(srt))
        .route("/api/v1/audio/{id}/subtitles.vtt", get(vtt))
        .route(
            "/api/v1/admin/alignment/backfill",
            get(stats).post(backfill),
        )
}
async fn authorized(
    c: &mut sqlx::SqliteConnection,
    user: &str,
    id: &str,
) -> std::result::Result<sqlx::sqlite::SqliteRow, ApiError> {
    sqlx::query("SELECT a.*,r.text FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id JOIN sections s ON s.id=r.section_id JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id WHERE a.id=? AND b.id=a.book_id AND s.id=a.section_id AND b.owner_id=? AND b.trashed_at_ms IS NULL").bind(id).bind(user).fetch_optional(c).await.map_err(internal)?.ok_or_else(missing)
}
async fn force(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    let row = authorized(&mut tx, &user, &id).await?;
    if row.get::<&str, _>("provider_kind") == "factory" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "Factory 整节音频已提供时间轴，不能重复进行语音识别。",
            RequestId,
        ));
    }
    enqueue(&mut tx, &id, true).await.map_err(internal)?;
    let status: String =
        sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::ACCEPTED, Json(json!({"status":status}))))
}
async fn status(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<Json<Value>, ApiError> {
    let (_snapshot, mut tx, user) = begin_snapshot(&s, &h).await?;
    let row = authorized(&mut tx, &user, &id).await?;
    let r = sqlx::query(
        "SELECT status,granularity,artifacts_ready,last_error,audio_incomplete FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let word = r.get::<&str, _>("granularity") == "word";
    let factory = row.get::<&str, _>("provider_kind") == "factory";
    let ready = r.get::<bool, _>("artifacts_ready")
        && (word || factory || row.get::<Option<&str>, _>("repair_of").is_some())
        && load_in(
            &mut tx,
            &s.files,
            &id,
            row.get("file_path"),
            row.get("text"),
        )
        .await
        .is_ok_and(|(t, _)| (t.granularity == Granularity::Word) == word);
    let stored: &str = r.get("status");
    // Readiness is a view of bound files, not just the last job outcome.
    // Keep 404 reserved for ownership/deletion and keep retry available.
    let mut value = json!({"status": if stored == "done" && !ready { "failed" } else { stored },
        "granularity": if ready && word { "word" } else { "chunk" }});
    let reason = if stored == "done" && !ready {
        Some("artifacts_unavailable")
    } else if stored == "failed" {
        match r.get::<Option<&str>, _>("last_error") {
            Some("stt disabled" | "speech helper not configured") => Some("speech_not_configured"),
            Some("stt auth failed" | "speech helper authentication failed") => {
                Some("speech_authentication")
            }
            Some("stt timeout" | "stt offline" | "speech helper unreachable or timed out") => {
                Some("speech_unreachable")
            }
            Some(
                "alignment media unavailable; retry after checking audio"
                | "alignment unavailable; retry after checking external STT"
                | "alignment unavailable; retry after checking the speech helper"
                // the STT answered with a content shape that is not
                // usable for this audio; the alignment still did not complete.
                | "STT response not usable for this audio",
            ) => Some("alignment_unavailable"),
            // the audio itself is missing text; the measurement is
            // fixed-category, the freeform percentage stays in last_error.
            Some(error) if category(Some(error)) == Category::AudioIncomplete => Some("audio_incomplete"),
            _ => None,
        }
    } else {
        None
    };
    if let Some(reason) = reason {
        value["failure_reason"] = json!(reason);
    }
    // expose the persisted completeness diagnostic (reject and
    // warning) as fixed-shape numbers; malformed content is never exposed.
    if let Some(diagnostic) = r
        .get::<Option<&str>, _>("audio_incomplete")
        .and_then(super::AudioIncomplete::parse)
        .filter(|d| d.level == Completeness::Warn || reason == Some("audio_incomplete"))
    {
        value["audio_incomplete"] = serde_json::from_str(&diagnostic.to_json()).unwrap();
    }
    Ok(Json(value))
}
async fn srt(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    download(s, id, h, "srt").await
}
async fn vtt(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    download(s, id, h, "vtt").await
}
async fn download(
    s: LibraryState,
    id: String,
    h: HeaderMap,
    extension: &str,
) -> std::result::Result<Response, ApiError> {
    let (_snapshot, mut tx, user) = begin_snapshot(&s, &h).await?;
    let row = authorized(&mut tx, &user, &id).await?;
    let (_, mut triple) = load_in(
        &mut tx,
        &s.files,
        &id,
        row.get("file_path"),
        row.get("text"),
    )
    .await
    .map_err(|_| missing())?;
    let bytes = std::mem::take(&mut triple[if extension == "srt" { 1 } else { 2 }]);
    tx.commit().await.map_err(internal)?;
    Ok((
        [
            (
                "content-type",
                if extension == "srt" {
                    "application/x-subrip; charset=utf-8".to_owned()
                } else {
                    "text/vtt; charset=utf-8".to_owned()
                },
            ),
            (
                "content-disposition",
                format!("attachment; filename=\"subtitles.{extension}\""),
            ),
            ("cache-control", "private, no-store".into()),
            ("vary", "Cookie".into()),
        ],
        bytes,
    )
        .into_response())
}
async fn admin(
    s: &LibraryState,
    h: &HeaderMap,
    write: bool,
) -> std::result::Result<(sqlx::Transaction<'static, sqlx::Sqlite>, String), ApiError> {
    if write {
        s.auth.origin.check(h, RequestId)?;
    }
    let mut tx = if write {
        s.auth.pool.begin_with("BEGIN IMMEDIATE").await
    } else {
        s.auth.pool.begin().await
    }
    .map_err(internal)?;
    let user = crate::admin::users::require_admin_in(&mut tx, h, RequestId, write).await?;
    Ok((tx, user.id))
}
#[derive(serde::Serialize)]
struct Candidate {
    id: String,
    generation: i64,
    status: String,
    category: Category,
    ready: bool,
    granularity: String,
    completed: Option<i64>,
    path: String,
    bytes: i64,
    revision: String,
}
impl Candidate {
    fn batch(&self) -> bool {
        !matches!(
            self.category,
            Category::ContentUnusable | Category::AudioIncomplete | Category::MediaUnavailable
        )
    }
}
async fn summary(
    c: &mut sqlx::SqliteConnection,
    files: &Files,
    target: Option<&str>,
) -> std::result::Result<(Value, Vec<Candidate>), ApiError> {
    // Never materialize the body per rendition. Only word candidates need
    // text, and even a heavily reused revision is fetched just once.
    let rows = sqlx::query(
        "SELECT r.rendition_id,r.status,r.generation,r.granularity,r.artifacts_ready,r.completed_generation,
        CASE WHEN length(CAST(r.last_error AS BLOB))<=160 THEN r.last_error END AS error,a.repair_of,a.provider_kind,a.file_path,a.byte_size,a.section_revision_id
        FROM rendition_alignments r JOIN audio_renditions a ON a.id=r.rendition_id WHERE ? IS NULL OR r.rendition_id=?",
    ).bind(target).bind(target)
    .fetch_all(&mut *c)
    .await
    .map_err(internal)?;
    if target.is_some() && rows.is_empty() {
        return Err(missing());
    }
    let version: i64 = sqlx::query_scalar("SELECT version FROM alignment_stt WHERE singleton=1")
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
    let (mut queued, mut running, mut complete, mut failed) = (0, 0, 0, 0);
    let mut eligible = Vec::new();
    let mut candidates = std::collections::HashMap::<&str, Vec<&sqlx::sqlite::SqliteRow>>::new();
    let mut repair = 0;
    let mut missing = |row: &sqlx::sqlite::SqliteRow| {
        if row.get::<Option<&str>, _>("repair_of").is_none() {
            let is_failed = row.get::<&str, _>("status") == "failed";
            eligible.push(Candidate {
                id: row.get("rendition_id"),
                generation: row.get("generation"),
                status: row.get("status"),
                category: if is_failed {
                    category(row.get("error"))
                } else {
                    Category::Unknown
                },
                ready: row.get("artifacts_ready"),
                granularity: row.get("granularity"),
                completed: row.get("completed_generation"),
                path: row.get("file_path"),
                bytes: row.get("byte_size"),
                revision: row.get("section_revision_id"),
            });
            if is_failed {
                failed += 1;
            }
        } else {
            repair += 1;
        }
    };
    for row in &rows {
        match row.get::<&str, _>("status") {
            "queued" => queued += 1,
            "running" => running += 1,
            _ if row.get::<&str, _>("granularity") == "word"
                && row.get::<bool, _>("artifacts_ready") =>
            {
                candidates
                    .entry(row.get("section_revision_id"))
                    .or_default()
                    .push(row);
            }
            // Factory timelines are supplied by the source and must never be
            // queued for local/external recognition, even if a row is damaged.
            _ if row.get::<&str, _>("provider_kind") == "factory" => {}
            _ => missing(row),
        }
    }
    let revisions: Vec<_> = candidates.keys().copied().collect();
    for ids in revisions.chunks(8) {
        let texts = sqlx::query(
            "SELECT id,text FROM section_revisions WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(json!(ids).to_string())
        .fetch_all(&mut *c)
        .await
        .map_err(internal)?;
        if texts.len() != ids.len() {
            return Err(ApiError::internal(RequestId));
        }
        for revision in texts {
            for row in &candidates[revision.get::<&str, _>("id")] {
                if load_generation(
                    files,
                    row.get("rendition_id"),
                    row.get("file_path"),
                    revision.get("text"),
                    row.get("completed_generation"),
                )
                .is_ok_and(|(t, _)| t.granularity == Granularity::Word)
                {
                    complete += 1;
                } else {
                    missing(row);
                }
            }
        }
    }
    use sha2::{Digest, Sha256};
    eligible.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let batch: Vec<_> = eligible.iter().filter(|v| v.batch()).collect();
    let token = format!("{:x}", Sha256::digest(json!(batch).to_string()));
    let count = |cat| eligible.iter().filter(|v| v.category == cat).count();
    Ok((
        json!({"current_stt_version":version,"preview_token":token,"batch_eligible":batch.len(),"skipped_content":count(Category::ContentUnusable),
        "skipped_incomplete":count(Category::AudioIncomplete),"skipped_media":count(Category::MediaUnavailable),"skipped_repair":repair,"total":rows.len(),"eligible":eligible.len(),"queued":queued,"running":running,"word_complete":complete,"failed":failed}),
        eligible,
    ))
}
async fn stats(
    State(s): State<LibraryState>,
    h: HeaderMap,
) -> std::result::Result<Json<Value>, ApiError> {
    let _snapshot = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut tx, _) = admin(&s, &h, false).await?;
    Ok(Json(summary(&mut tx, &s.files, None).await?.0))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    preview_token: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Retry {
    expected_generation: i64,
    #[serde(default)]
    reviewed: bool,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Progress {
    generation: i64,
}

fn stale() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "ALIGNMENT_CHANGED",
        "字幕状态已变更，请刷新",
        RequestId,
    )
}

async fn requeue(
    c: &mut sqlx::SqliteConnection,
    v: &Candidate,
    media: &str,
) -> std::result::Result<(), ApiError> {
    if v.status == "failed" {
        let error:Option<String>=sqlx::query_scalar("SELECT CASE WHEN length(CAST(last_error AS BLOB))<=160 THEN last_error END FROM rendition_alignments WHERE rendition_id=? AND generation=? AND status='failed'")
            .bind(&v.id).bind(v.generation).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(stale)?;
        if category(error.as_deref()) != v.category {
            return Err(stale());
        }
        preserve(c, &v.id, media).await.map_err(internal)?;
    }
    let changed=sqlx::query("UPDATE rendition_alignments SET status='queued',attempts=0,suspend_count=0,force=0,generation=generation+1,lease_owner=NULL,lease_expires_at_ms=NULL,last_error=NULL,next_attempt_at_ms=0,updated_at_ms=?
    WHERE rendition_id=? AND generation=? AND status=? AND status NOT IN ('queued','running') AND artifacts_ready=? AND granularity=? AND completed_generation IS ?
    AND EXISTS(SELECT 1 FROM audio_renditions WHERE id=rendition_id AND repair_of IS NULL AND provider_kind<>'factory' AND file_path=? AND byte_size=? AND section_revision_id=?)")
        .bind(crate::auth::now_ms()).bind(&v.id).bind(v.generation).bind(&v.status).bind(v.ready).bind(&v.granularity).bind(v.completed).bind(&v.path).bind(v.bytes).bind(&v.revision).execute(c).await.map_err(internal)?;
    if changed.rows_affected() != 1 {
        return Err(stale());
    }
    Ok(())
}

async fn backfill(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Batch>,
) -> std::result::Result<(StatusCode, Json<Value>), ApiError> {
    crate::admin::users::require_admin(&s.auth, &h, RequestId, true).await?;
    if input.preview_token.len() != 64
        || !input
            .preview_token
            .bytes()
            .all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
    {
        return Err(crate::library::invalid());
    }
    // Same lock order as maintenance. Retain the shared media guard across
    // the transaction boundary: same-generation file repair cannot slip in.
    let _media = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut snapshot, _) = admin(&s, &h, false).await?;
    let (preview, eligible) = summary(&mut snapshot, &s.files, None).await?;
    snapshot.commit().await.map_err(internal)?;
    let (mut tx, _) = admin(&s, &h, true).await?;
    if preview["preview_token"] != input.preview_token {
        return Err(stale());
    }
    let mut accepted = 0;
    for v in eligible.iter().filter(|v| v.batch()) {
        requeue(&mut tx, v, "unchecked").await?;
        accepted += 1;
    }
    tx.commit().await.map_err(internal)?;
    let (mut snapshot, _) = admin(&s, &h, false).await?;
    let stats = summary(&mut snapshot, &s.files, None).await?.0;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"accepted":accepted,"stats":stats})),
    ))
}

async fn retry(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Retry>,
) -> std::result::Result<(StatusCode, Json<Value>), ApiError> {
    crate::admin::users::require_admin(&s.auth, &h, RequestId, true).await?;
    if !(1..=9_007_199_254_740_990).contains(&input.expected_generation) {
        return Err(crate::library::invalid());
    }
    let _media = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut snapshot, _) = admin(&s, &h, false).await?;
    let v = summary(&mut snapshot, &s.files, Some(&id))
        .await?
        .1
        .pop()
        .filter(|v| v.status == "failed" && v.generation == input.expected_generation)
        .ok_or_else(stale)?;
    if matches!(
        v.category,
        Category::ContentUnusable | Category::AudioIncomplete
    ) && !input.reviewed
    {
        return Err(crate::library::invalid());
    }
    snapshot.commit().await.map_err(internal)?;
    let media = if v.category == Category::MediaUnavailable {
        probe(&s.files, &v.path, v.bytes).await
    } else {
        "unchecked"
    };
    let (mut tx, _) = admin(&s, &h, true).await?;
    if !matches!(media, "unchecked" | "ok") {
        // Keep the file guard, then compare the same publication and source
        // under the writer before recording even an inconclusive check.
        let current:Option<String>=sqlx::query_scalar("SELECT r.last_error FROM rendition_alignments r JOIN audio_renditions a ON a.id=r.rendition_id
          WHERE r.rendition_id=? AND r.generation=? AND r.status='failed' AND r.artifacts_ready=? AND r.granularity=? AND r.completed_generation IS ?
          AND a.repair_of IS NULL AND a.file_path=? AND a.byte_size=? AND a.section_revision_id=? AND r.last_error IS NOT NULL")
            .bind(&v.id).bind(v.generation).bind(v.ready).bind(&v.granularity).bind(v.completed).bind(&v.path).bind(v.bytes).bind(&v.revision).fetch_optional(&mut *tx).await.map_err(internal)?;
        if category(current.as_deref()) != Category::MediaUnavailable {
            return Err(stale());
        }
        preserve(&mut tx, &v.id, media).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        return Err(stale());
    }
    requeue(&mut tx, &v, media).await?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"rendition_id":id,"generation":v.generation+1})),
    ))
}

async fn progress(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    q: std::result::Result<
        axum::extract::Query<Progress>,
        axum::extract::rejection::QueryRejection,
    >,
) -> std::result::Result<Json<Value>, ApiError> {
    let _media = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut tx, _) = admin(&s, &h, false).await?;
    let generation = q.map_err(|_| crate::library::invalid())?.generation;
    if !(1..=9_007_199_254_740_991).contains(&generation) {
        return Err(crate::library::invalid());
    }
    let r=sqlx::query("SELECT j.generation,j.status,j.suspend_count,j.latest_failure,j.previous_failure,
        CASE WHEN length(CAST(j.last_error AS BLOB))<=160 THEN j.last_error END AS error,
        j.granularity,j.artifacts_ready,j.completed_generation,a.file_path,a.section_revision_id FROM rendition_alignments j JOIN audio_renditions a ON a.id=j.rendition_id WHERE j.rendition_id=?")
        .bind(&id).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
    let mut result = json!({"rendition_id":id,"generation":generation,"status":"superseded","reason":null,"latest":null,"previous":null});
    if generation == r.get::<i64, _>("generation") {
        let status = match r.get::<&str, _>("status") {
            "queued" if r.get::<i64, _>("suspend_count") > 0 => "suspended",
            "queued" => {
                let hold:Option<String>=sqlx::query_scalar("SELECT CASE WHEN enabled=0 OR endpoint_url='' THEN 'stt disabled' WHEN health_status='auth_failed' THEN 'stt auth failed' END FROM alignment_stt WHERE singleton=1").fetch_one(&mut *tx).await.map_err(internal)?;
                if let Some(reason) = hold {
                    result["reason"] = json!(category(Some(&reason)));
                    "suspended"
                } else {
                    "queued"
                }
            }
            "done" => {
                let text: String =
                    sqlx::query_scalar("SELECT text FROM section_revisions WHERE id=?")
                        .bind(r.get::<&str, _>("section_revision_id"))
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(internal)?;
                if r.get::<bool, _>("artifacts_ready")
                    && r.get::<&str, _>("granularity") == "word"
                    && load_generation(
                        &s.files,
                        &id,
                        r.get("file_path"),
                        &text,
                        r.get("completed_generation"),
                    )
                    .is_ok_and(|(t, _)| t.granularity == Granularity::Word)
                {
                    "ready"
                } else {
                    "artifacts_unavailable"
                }
            }
            v => v,
        };
        result["status"] = json!(status);
        if let Some(error) = r
            .get::<Option<&str>, _>("error")
            .filter(|_| result["reason"].is_null())
        {
            result["reason"] = json!(category(Some(error)))
        }
        result["latest"] = json!(history(r.get("latest_failure")));
        result["previous"] = json!(history(r.get("previous_failure")));
    }
    Ok(Json(result))
}
