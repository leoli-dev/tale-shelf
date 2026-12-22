use crate::{
    http::StrictJson,
    library::{begin, internal, invalid, missing, LibraryState},
    tts::queue,
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection};

pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/sections/{id}/audio", get(list))
        .route("/api/v1/sections/{id}/audio/selection", put(select))
        .route("/api/v1/audio/{id}", delete(remove))
}
pub(crate) async fn owned(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
) -> Result<sqlx::sqlite::SqliteRow, crate::error::ApiError> {
    sqlx::query("SELECT a.* FROM audio_renditions a JOIN books b ON b.id=a.book_id WHERE a.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL").bind(id).bind(u).fetch_optional(c).await.map_err(internal)?.ok_or_else(missing)
}
pub(crate) enum JobDetails {
    Status,
    Full,
}

/// 包含未完成任务，以及当前正文版本中尚无更新的同参数尝试取代的失败任务。
/// 重试保留原始创建时间，最后活动时间会计入重试。
pub(crate) async fn jobs(
    c: &mut SqliteConnection,
    u: &str,
    section: &str,
    revision: &str,
    details: JobDetails,
) -> Result<Vec<Value>, crate::error::ApiError> {
    let rows=sqlx::query("SELECT * FROM tts_jobs WHERE owner_id=? AND section_id=? ORDER BY updated_at_ms DESC,rowid DESC").bind(u).bind(section).fetch_all(&mut *c).await.map_err(internal)?;
    let mut result = Vec::new();
    let mut included_failure = false;
    for (i, r) in rows.iter().enumerate() {
        let status: &str = r.get("status");
        let failed =
            status == "failed" && r.get::<Option<&str>, _>("section_revision_id") == Some(revision);
        if failed {
            if included_failure {
                continue;
            }
            let options: Value = serde_json::from_str(r.get("options_json")).map_err(internal)?;
            let superseded = rows[..i].iter().any(|newer| {
                [
                    "section_revision_id",
                    "provider_id",
                    "model_key",
                    "voice_key",
                    "reference_voice_id",
                ]
                .iter()
                .all(|k| newer.get::<Option<&str>, _>(*k) == r.get::<Option<&str>, _>(*k))
                    && serde_json::from_str::<Value>(newer.get("options_json"))
                        .is_ok_and(|v| queue::identity::same_options(&v, &options))
            });
            if superseded {
                continue;
            }
        }
        if failed || ["queued", "running", "retry_wait", "paused"].contains(&status) {
            included_failure |= failed;
            let id = r.get("id");
            let job = match details {
                JobDetails::Status => queue::views::job_without_schedule(c, u, id).await?,
                JobDetails::Full => queue::views::job(c, u, id).await?,
            };
            result.push(job);
        }
    }
    Ok(result)
}
pub(crate) async fn view(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
) -> Result<Value, crate::error::ApiError> {
    let s=sqlx::query("SELECT s.* FROM sections s JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL").bind(id).bind(u).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(missing)?;
    let revision: &str = s.get("current_revision_id");
    let selected: Option<&str> = s.get("selected_rendition_id");
    let rows=sqlx::query("WITH checked AS (SELECT j.result_rendition_id,j.section_revision_id,j.book_id,j.id FROM tts_jobs j JOIN tts_quality q ON q.job_id=j.id WHERE j.owner_id=? AND j.section_id=? AND j.status='completed') SELECT a.*,r.number,j.id AS quality_job_id,fr.verdict AS factory_verdict,fr.summary_json AS factory_summary,fr.warning_count AS factory_warning_count,
    (SELECT t.id FROM tts_jobs t JOIN tts_auto_jobs n ON n.job_id=t.id
     WHERE t.owner_id=? AND t.status='completed' AND t.section_id=a.section_id AND t.book_id=a.book_id
     AND t.section_revision_id=a.section_revision_id AND t.result_rendition_id=a.id) AS narration_job_id,
    (a.synthesis_identity IS NULL OR a.media_sha256 IS NULL OR a.created_by<>? OR
     coalesce(json_extract(a.repair_budget,'$.locked'),0) OR json_extract(a.repair_budget,'$.tts')>=6 IS TRUE OR
     coalesce(json_extract(a.repair_budget,'$.stt')>=3*json_extract(a.repair_budget,'$.windows'),0) OR
     NOT EXISTS(SELECT 1 FROM tts_providers p JOIN tts_models m ON m.provider_id=p.id AND m.model_key=a.model_key
      WHERE p.id=a.provider_id AND p.enabled AND m.present AND p.health_status IN ('ok','unknown')
      AND p.version=json_extract(a.synthesis_identity,'$.version') AND
      ((a.reference_voice_name IS NULL AND a.reference_voice_id IS NULL AND EXISTS(
       SELECT 1 FROM tts_voices v WHERE v.provider_id=p.id AND v.model_key IN ('',a.model_key) AND v.voice_key=a.voice_key AND v.present)
       AND NOT EXISTS(SELECT 1 FROM tts_private_voice_ids x WHERE x.provider_id=p.id AND x.remote_voice_id=a.voice_key))
      OR (m.clone_enabled IS NOT 0 AND EXISTS(SELECT 1 FROM reference_voice_bindings b JOIN reference_voices v ON v.id=b.reference_voice_id
       WHERE b.id=json_extract(a.synthesis_identity,'$.binding') AND b.reference_voice_id=a.reference_voice_id AND b.provider_id=p.id
       AND v.owner_id=a.created_by AND v.version=json_extract(a.synthesis_identity,'$.reference_version')
       AND b.content_hash=json_extract(a.synthesis_identity,'$.reference_hash')))))) AS check_only,(SELECT t.id FROM tts_jobs t WHERE t.check_source=a.id AND t.owner_id=? AND t.book_id=a.book_id AND t.section_revision_id=a.section_revision_id ORDER BY t.created_at_ms DESC,t.rowid DESC LIMIT 1) AS check_job_id FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id LEFT JOIN checked j ON j.result_rendition_id=a.id AND j.section_revision_id=a.section_revision_id AND j.book_id=a.book_id LEFT JOIN tts_factory_reports fr ON fr.rendition_id=a.id WHERE a.section_id=? ORDER BY (a.section_revision_id=?) DESC,r.number DESC,a.created_at_ms DESC,a.id DESC").bind(u).bind(id).bind(u).bind(u).bind(u).bind(id).bind(revision).fetch_all(&mut *c).await.map_err(internal)?;
    let effective = selected
        .filter(|id| rows.iter().any(|r| r.get::<&str, _>("id") == *id))
        .or_else(|| {
            rows.iter()
                .find(|r| {
                    r.get::<&str, _>("section_revision_id") == revision
                        && r.get::<Option<&str>, _>("repair_of").is_none()
                })
                .map(|r| r.get::<&str, _>("id"))
        });
    let items:Vec<_>=rows.iter().map(|r| {
        let options: Value = serde_json::from_str(r.get("options_json")).map_err(internal)?;
        let check:Option<Value>=r.get::<Option<&str>,_>("media_check").map(serde_json::from_str).transpose().map_err(internal)?;
        let quality_summary: Option<Value> = r
            .get::<Option<&str>, _>("factory_summary")
            .map(|raw| serde_json::from_str(raw).map_err(internal))
            .transpose()?;
        let mut item = json!({"check_only":r.get::<bool,_>("check_only")||r.get::<&str,_>("section_revision_id")!=revision,"repair_of":r.get::<Option<&str>,_>("repair_of"),"check_job_id":r.get::<Option<&str>,_>("check_job_id"),"media_check":check,"quality_job_id":r.get::<Option<&str>,_>("quality_job_id"),"id":r.get::<&str,_>("id"),"revision_id":r.get::<&str,_>("section_revision_id"),"revision_number":r.get::<i64,_>("number"),"is_current_revision":r.get::<&str,_>("section_revision_id")==revision,"preset_id":r.get::<Option<&str>,_>("preset_id"),"preset_name":r.get::<Option<&str>,_>("preset_name").filter(|_|queue::views::reference_label(r).is_none()),"provider_label":r.get::<&str,_>("provider_label"),"model_display_name":r.get::<&str,_>("model_display_name"),"voice_display_name":queue::views::voice_label(r),"options":options,"duration_ms":r.get::<i64,_>("duration_ms"),"byte_size":r.get::<i64,_>("byte_size"),"created_at_ms":r.get::<i64,_>("created_at_ms"),"file_url":format!("/api/v1/audio/{}/file",r.get::<&str,_>("id")),"quality_verdict":r.get::<Option<&str>,_>("factory_verdict"),"quality_summary":quality_summary,"warning_count":r.get::<Option<i64>,_>("factory_warning_count")});
        if let Some(job) = r.get::<Option<&str>, _>("narration_job_id") {
            item["narration_job_id"] = json!(job);
        }
        queue::views::planner_label(&mut item,r);
        if crate::tts::adapters::voicestudio::native(r.get("provider_kind"),r.get("model_key")) {
            item["omnivoice_request"] = crate::tts::adapters::voicestudio::omnivoice_request(&options);
        }
        Ok(item)
    }).collect::<Result<_,crate::error::ApiError>>()?;
    Ok(
        json!({"section_id":id,"current_revision_id":revision,"selected_rendition_id":selected,"effective_rendition_id":effective,"items":items,"active_jobs":jobs(c,u,id,revision,JobDetails::Full).await?}),
    )
}
async fn list(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, crate::error::ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    Ok(Json(view(&mut tx, &u, &id).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    rendition_id: Value,
}
async fn select(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Selection>,
) -> Result<Json<Value>, crate::error::ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    view(&mut tx, &u, &id).await?;
    let rendition = if input.rendition_id.is_null() {
        None
    } else {
        Some(input.rendition_id.as_str().ok_or_else(invalid)?)
    };
    if let Some(r) = rendition {
        let a = owned(&mut tx, &u, r).await?;
        if a.get::<&str, _>("section_id") != id {
            return Err(invalid());
        }
    }
    sqlx::query("UPDATE sections SET selected_rendition_id=? WHERE id=?")
        .bind(rendition)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = view(&mut tx, &u, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
async fn remove(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<StatusCode, crate::error::ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    owned(&mut tx, &u, &id).await?;
    sqlx::query("DELETE FROM audio_renditions WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
