//! 检查任务通过租约只读访问原始文件，始终不取得文件所有权。
use super::*;
use sha2::{Digest, Sha256};

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Check {
    revision_id: String,
    confirm_audio_and_charges: bool,
}

pub(super) async fn start(
    State(s): State<LibraryState>,
    Path(source): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Check>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    let a = crate::audio::renditions::owned(&mut tx, &u, &source).await?;
    // Factory renditions already carry a verified timeline. Never route them
    // through the legacy local check/STT path, regardless of consent headers.
    if a.get::<&str, _>("provider_kind") == "factory" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "Factory 整节音频已提供时间轴，不能重复进行语音识别。",
            RequestId,
        ));
    }
    let v = quality::consent(&h)?.ok_or_else(invalid)?;
    let key = h
        .get("idempotency-key")
        .and_then(|k| k.to_str().ok())
        .ok_or_else(invalid)?;
    if h.get_all("idempotency-key").iter().count() != 1
        || !input.confirm_audio_and_charges
        || input.revision_id != a.get::<&str, _>("section_revision_id")
    {
        return Err(invalid());
    }
    let bytes = json!(["check", &source, input, v]).to_string();
    if let Some((_, body)) =
        crate::http::replay(&mut tx, &u, key, bytes.as_bytes(), RequestId).await?
    {
        return Ok(Json(serde_json::from_str(&body).map_err(internal)?));
    }
    quality::grant(&mut tx, v).await?;
    let now = crate::auth::now_ms();
    let id = uuid::Uuid::new_v4().to_string();
    let rank = next_queue_rank(&mut tx).await?;
    let n=sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,preset_id,preset_name,reference_voice_id,reference_voice_name,reference_version,reference_hash,check_source,chars_total,chars_done,planner_json,studio_policy)
 SELECT ?1,?2,'section',a.book_id,a.section_id,a.section_revision_id,a.provider_id,a.model_key,a.voice_key,a.options_json,'queued',?5,?3,?3,a.preset_id,a.preset_name,a.reference_voice_id,a.reference_voice_name,json_extract(a.synthesis_identity,'$.reference_version'),json_extract(a.synthesis_identity,'$.reference_hash'),a.id,r.char_count,r.char_count,a.planner_json,coalesce(json_extract(a.synthesis_identity,'$.studio_policy'),0)
 FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id AND r.section_id=a.section_id
 WHERE a.id=?4 AND NOT EXISTS(SELECT 1 FROM tts_jobs t JOIN audio_renditions sibling ON sibling.id=t.check_source WHERE coalesce(sibling.repair_root,sibling.id)=coalesce(a.repair_root,a.id) AND t.status IN ('queued','running','paused','retry_wait'))")
 .bind(&id).bind(&u).bind(now).bind(&source).bind(rank).execute(&mut *tx).await.map_err(internal)?.rows_affected();
    if n != 1 {
        return Err(invalid());
    }
    // No identity inference from display names or today's catalog. A previously
    // spent run may be inspected again but cannot reset its synthesis allowance.
    sqlx::query("INSERT INTO tts_quality(job_id,stt_version,provider_version,identity_hash,extra_tts,extra_stt,original_windows,prior_rounds)
 SELECT ?,?,CASE WHEN NOT coalesce(json_extract(repair_budget,'$.locked'),0)
 AND coalesce(json_extract(repair_budget,'$.tts'),0)<6
 AND NOT coalesce(json_extract(repair_budget,'$.stt')>=3*json_extract(repair_budget,'$.windows'),0) THEN json_extract(synthesis_identity,'$.version') END,json_extract(synthesis_identity,'$.hash'),
 coalesce(json_extract(repair_budget,'$.tts'),0),coalesce(json_extract(repair_budget,'$.stt'),0),
 json_extract(repair_budget,'$.windows'),coalesce(json_extract(repair_budget,'$.rounds'),'[]') FROM audio_renditions WHERE id=?")
 .bind(&id).bind(v).bind(&source).execute(&mut *tx).await.map_err(internal)?;
    let body = json!({"job_id":id});
    sqlx::query("INSERT INTO idempotency_keys(user_id,key,request_sha256,response_status,response_body,created_at_ms) VALUES(?,?,?,200,?,?)").bind(u).bind(key).bind(format!("{:x}",Sha256::digest(bytes))).bind(body.to_string()).bind(now).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(body))
}

pub(crate) async fn snapshot(c: &mut SqliteConnection, id: &str) -> Result<Value, sqlx::Error> {
    let row=sqlx::query("SELECT p.version,p.kind,j.studio_policy,j.reference_version,j.reference_hash,b.id AS binding,b.remote_voice_id FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id LEFT JOIN reference_voice_bindings b ON b.provider_id=p.id AND b.reference_voice_id=j.reference_voice_id AND b.content_hash=j.reference_hash WHERE j.id=?").bind(id).fetch_one(&mut *c).await?;
    let mut value = json!({"version":row.get::<i64,_>("version"),"hash":quality::identity(c,id).await?,"reference_version":row.get::<Option<i64>,_>("reference_version"),"reference_hash":row.get::<Option<&str>,_>("reference_hash"),"binding":row.get::<Option<&str>,_>("binding"),"remote_hash":row.get::<Option<&str>,_>("remote_voice_id").map(|s|format!("{:x}",Sha256::digest(s)))});
    // repairable compares the complete identity. Preserve the exact shape
    // of pre-policy renditions and of non-VoiceStudio sources.
    if row.get::<&str, _>("kind") == "voicestudio" && row.get::<i64, _>("studio_policy") != 0 {
        value["studio_policy"] = json!(row.get::<i64, _>("studio_policy"));
    }
    Ok(value)
}

pub(crate) async fn repairable(c: &mut SqliteConnection, id: &str) -> Result<bool, sqlx::Error> {
    let value:Option<String>=sqlx::query_scalar(
        "SELECT a.synthesis_identity FROM tts_jobs j
         JOIN audio_renditions a ON a.id=j.check_source
         JOIN tts_quality q ON q.job_id=j.id
         JOIN sections s ON s.id=j.section_id AND s.current_revision_id=j.section_revision_id
         JOIN tts_providers p ON p.id=j.provider_id AND p.enabled AND p.version=q.provider_version
         JOIN tts_models m ON m.provider_id=p.id AND m.model_key=j.model_key AND m.present
         WHERE j.id=? AND a.media_sha256=q.source_digest AND a.provider_id=p.id
           AND a.synthesis_identity IS NOT NULL AND a.created_by=j.owner_id
           AND a.reference_voice_id IS j.reference_voice_id AND a.model_key=j.model_key
           AND a.planner_json IS j.planner_json AND a.voice_key=j.voice_key AND a.options_json=j.options_json
           AND p.health_status IN ('ok','unknown')
           AND (j.reference_voice_id IS NULL OR (j.reference_version IS NOT NULL
            AND EXISTS(SELECT 1 FROM reference_voices v WHERE v.id=j.reference_voice_id AND v.version=j.reference_version)
            AND j.reference_hash IS NOT NULL AND json_extract(a.synthesis_identity,'$.binding') IS NOT NULL))"
    ).bind(id).fetch_optional(&mut *c).await?;
    let Some(value) = value else { return Ok(false) };
    if quality::invalid_voice(c, id).await?.is_some() {
        return Ok(false);
    }
    let job = sqlx::query("SELECT * FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(&mut *c)
        .await?;
    if let Some(reference) = job.get::<Option<&str>, _>("reference_voice_id") {
        if !matches!(
            crate::tts::worker::Worker::read_binding(
                c,
                reference,
                job.get("provider_id"),
                job.get("reference_hash"),
                job.get("model_key")
            )
            .await,
            Ok(Some(_))
        ) {
            return Ok(false);
        }
    }
    Ok(Some(snapshot(c, id).await?) == serde_json::from_str::<Value>(&value).ok())
}
