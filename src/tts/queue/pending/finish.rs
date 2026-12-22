//! 自动完成只适用于所有者明确批准的候选。结束操作不代表授权把音频片段发往云端。
use super::*;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tts::queue) struct FinishRequest {
    selections: Vec<Selection>,
    workflow_version: i64,
    mode: workflow::Finish,
    confirm_finish: bool,
    #[serde(default)]
    listen_parts: Vec<i64>,
    #[serde(default)]
    confirm_openai_audio: bool,
}

pub(in crate::tts::queue) async fn finish(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<FinishRequest>,
) -> Result<Json<Value>, ApiError> {
    // Bound each explicit grant to fit the JSON body limit. Keep every
    // authorization that might send audio within the existing review cap.
    let limit = if input.confirm_openai_audio {
        REVIEW_LIMIT
    } else {
        512
    };
    validate(&input.selections, limit)?;
    let listen: HashSet<_> = input.listen_parts.iter().copied().collect();
    if !input.confirm_finish
        || input.mode == workflow::Finish::Quick
        || input.confirm_openai_audio == listen.is_empty()
        || listen.len() != input.listen_parts.len()
        || listen.len() > input.selections.len()
        || input.mode == workflow::Finish::Text && input.confirm_openai_audio
    {
        return Err(invalid());
    }
    let (mut tx, user) = begin(&s, &h, true).await?;
    let site = workflow::Site::load(&mut tx).await?;
    let local = input.mode == workflow::Finish::Local;
    if site.version != input.workflow_version
        || local && site.finish_option() != input.mode
        || input.mode == workflow::Finish::Text && site.judge().is_none()
    {
        return Err(changed());
    }
    let mut selections = Vec::new();
    for p in &input.selections {
        candidate(&mut tx, &user, &id, p.part, 0, &p.digest).await?;
        check_latest(&mut tx, &id, p).await?;
        if listen.contains(&p.part) {
            selections.push(p.clone());
        }
        if !schedule_finish(&mut tx, &id, p.part - 1, Some(input.mode))
            .await
            .map_err(internal)?
        {
            return Err(changed());
        }
    }
    if selections.len() != listen.len() {
        return Err(invalid());
    }
    if !automatic::authorized(&mut tx, &id)
        .await
        .map_err(internal)?
    {
        return Err(changed());
    }
    if input.confirm_openai_audio {
        let grant = Listen {
            selections,
            workflow_version: input.workflow_version,
            confirm_openai_audio: true,
        };
        schedule_listening(&mut tx, &user, &id, &grant).await?;
    } else {
        sqlx::query("UPDATE tts_auto_jobs SET phase='finishing',current_part=NULL,review_digest=NULL WHERE job_id=?")
           .bind(&id).execute(&mut *tx).await.map_err(internal)?;
    }
    complete(tx, &id, "queued").await
}

// One cap for the whole life of the segment. Count reserved calls, including
// unsuccessful synthesis, split packets and earlier owner-requested retakes.
// When no new mode is passed only an explicit grant at enrollment applies.
pub(in crate::tts) async fn schedule_finish(
    c: &mut SqliteConnection,
    id: &str,
    ordinal: i64,
    mode: Option<workflow::Finish>,
) -> Result<bool, sqlx::Error> {
    let n=sqlx::query("INSERT INTO tts_finish_parts(job_id,ordinal,first_try,tries,use_text)
        SELECT a.job_id,?2,max(2,coalesce(x.latest,0))+1,
          CASE WHEN coalesce(?3,a.finish_mode) IN ('local','text') AND a.retake_enabled
             AND EXISTS(SELECT 1 FROM speech_workflow w,stt_settings s WHERE w.settings->>'transcribe'
                 AND s.routes->>'$.automatic.service'='local')
          THEN max(0,2-x.used) ELSE 0 END,coalesce(?3,a.finish_mode)='text'
        FROM tts_auto_jobs a CROSS JOIN (
          SELECT count(*) AS used,max(attempt) AS latest FROM tts_auto_calls
          WHERE job_id=?1 AND ordinal=?2 AND kind IN ('synthesis','second')
        ) x WHERE a.job_id=?1 AND a.profile_id='site-workflow'
          AND (?3 IS NOT NULL OR a.finish_mode IS NOT NULL)
        ON CONFLICT(job_id,ordinal) DO NOTHING")
        .bind(id).bind(ordinal).bind(mode.map(workflow::Finish::name)).execute(c).await?;
    Ok(n.rows_affected() == 1)
}
