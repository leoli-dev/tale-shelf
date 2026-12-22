//! 登记发送生成音频的授权，支持撤回。仅获文本权限的模型不能访问录音。
use super::*;
use crate::tts::planner::{Policy, COSY_NARRATION, NARRATION};
use sqlx::SqliteConnection;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tts) struct Grant {
    profile_id: String,
    profile_version: i64,
    scope_token: String,
    consent: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::tts::routes::non_null"
    )]
    finish: Option<workflow::Finish>,
}

pub(in crate::tts) async fn options(
    c: &mut SqliteConnection,
    user: &str,
    token: String,
) -> Result<Value, ApiError> {
    let admin: bool = sqlx::query_scalar("SELECT role='admin' FROM users WHERE id=? AND active")
        .bind(user)
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
    let items: Vec<_> = profile::list(c)
        .await?
        .into_iter()
        .filter(|p| p.enabled && (admin || p.shared) && p.repair_limit > 0)
        .map(profile::Profile::choice)
        .collect();
    Ok(json!({"scope_token":token,"items":items}))
}

pub(in crate::tts) async fn enroll(
    c: &mut SqliteConnection,
    id: &str,
    grant: &Grant,
    scope: &str,
) -> Result<(), ApiError> {
    if !grant.consent
        || grant.scope_token != scope
        || scope.is_empty()
        || grant.profile_id.is_empty()
        || grant.profile_id.len() > 128
    {
        return Err(stale());
    }
    if grant.profile_id == workflow::SITE {
        return workflow::enroll(c, id, grant.profile_version, grant.finish).await;
    }
    if grant.finish.is_some() {
        return Err(stale());
    }
    let n=sqlx::query("INSERT INTO tts_auto_jobs(job_id,profile_id,profile_version,provider_version,repair_limit)
        SELECT j.id,m.id,m.version,p.version,m.repair_limit FROM tts_jobs j
        JOIN users u ON u.id=j.owner_id AND u.active
        JOIN reading_models m ON m.id=? AND m.version=? AND m.enabled AND m.secret_envelope IS NOT NULL
          AND m.repair_limit>0 AND (m.shared OR u.role='admin')
        JOIN tts_providers p ON p.id=j.provider_id AND p.enabled AND p.kind='voicestudio'
        WHERE j.id=? AND j.kind='section' AND j.model_key=(j.planner_json->>'model')
          AND (j.planner_json->>'version') IN (?,?)
        AND NOT EXISTS (SELECT 1 FROM tts_quality WHERE job_id=j.id)")
       .bind(&grant.profile_id).bind(grant.profile_version).bind(id).bind(COSY_NARRATION).bind(NARRATION)
       .execute(c).await.map_err(internal)?.rows_affected();
    if n != 1 {
        return Err(stale());
    }
    Ok(())
}

// Caller holds the worker lease in a writer transaction. Recheck user, book,
// voice, source and profile before every egress and at publication.
pub(in crate::tts) async fn authorized(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<bool, sqlx::Error> {
    authorized_for(c, id, None).await
}

// A new grant is possible only on an owner-confirmed, fully synthesized
// review. Never reuse the old opt-in to send recordings to a new recipient.
pub(in crate::tts) async fn review_version(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let version: Option<i64> = sqlx::query_scalar(
        "SELECT w.version FROM speech_workflow w,tts_auto_jobs a JOIN tts_jobs j ON j.id=a.job_id
         WHERE j.id=? AND a.profile_id='site-workflow' AND j.status='paused' AND j.error_code='AUTO_REVIEW'
           AND w.settings->>'listen' IN ('fallback','suspect','always')
           AND a.manual_part IS NULL AND a.effective_plan IS NOT NULL
           AND j.chunks_total>0 AND j.chunks_done=j.chunks_total AND a.checked=j.chunks_total
           AND NOT EXISTS (SELECT 1 FROM tts_job_chunks WHERE job_id=j.id AND status!='done')")
        .bind(id).fetch_optional(&mut *c).await?;
    if version.is_some() && authorized_for(c, id, version).await? {
        return Ok(version);
    }
    Ok(None)
}

async fn authorized_for(
    c: &mut SqliteConnection,
    id: &str,
    new_review_version: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let site:Option<(i64,bool,bool)>=sqlx::query_as("SELECT a.profile_version,u.role='admin',a.listen_allowed FROM tts_auto_jobs a
        JOIN tts_jobs j ON j.id=a.job_id JOIN users u ON u.id=j.owner_id AND u.active
        JOIN tts_providers p ON p.id=j.provider_id AND p.enabled AND p.kind='voicestudio' AND p.version=a.provider_version
        WHERE a.job_id=? AND a.profile_id=? AND j.kind='section' AND j.model_key=(j.planner_json->>'model')
        AND (j.planner_json->>'version') IN (?,?) AND NOT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=j.id)")
        .bind(id).bind(workflow::SITE).bind(COSY_NARRATION).bind(NARRATION).fetch_optional(&mut *c).await?;
    if let Some((version, admin, listen_allowed)) = site {
        let Ok(mut current) = workflow::Site::load(c).await else {
            return Ok(false);
        };
        if !listen_allowed && new_review_version.is_none() {
            current.settings.listen = workflow::Listen::Off;
        }
        return Ok((current.valid_from..=current.version)
            .contains(&new_review_version.unwrap_or(version))
            && current.settings.mode != workflow::Mode::Disabled
            && current.describe(c, admin).await.is_ok()
            && crate::tts::queue::quality::invalid_snapshot(c, id)
                .await?
                .is_none());
    }
    if new_review_version.is_some() {
        return Ok(false);
    }
    let live:bool=sqlx::query_scalar("SELECT EXISTS(
        SELECT 1 FROM tts_auto_jobs a JOIN tts_jobs j ON j.id=a.job_id
        JOIN users u ON u.id=j.owner_id AND u.active
        JOIN reading_models m ON m.id=a.profile_id AND m.version=a.profile_version
         AND m.enabled AND m.repair_limit=a.repair_limit AND m.secret_envelope IS NOT NULL AND (m.shared OR u.role='admin')
        JOIN tts_providers p ON p.id=j.provider_id AND p.enabled AND p.kind='voicestudio' AND p.version=a.provider_version
        WHERE j.id=? AND j.kind='section' AND j.model_key=(j.planner_json->>'model')
          AND (j.planner_json->>'version') IN (?,?)
        AND NOT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=j.id))")
      .bind(id).bind(COSY_NARRATION).bind(NARRATION).fetch_one(&mut *c).await?;
    Ok(live
        && crate::tts::queue::quality::invalid_snapshot(c, id)
            .await?
            .is_none())
}

pub(in crate::tts) use super::hints::merge_windows;

pub(in crate::tts) async fn annotate(
    conn: &Connection,
    original: &Policy,
    source: &str,
) -> Result<(Policy, usize), ApiError> {
    let manual = original.cosy_readings.as_deref().unwrap_or_default().trim();
    let (layout, items) =
        phrasing::plan(conn, source, original.cosy_narration().then_some(manual)).await?;
    let mut next = original.clone();
    if !layout.protect.is_empty() || !layout.prefer.is_empty() {
        next.phrasing = Some(layout);
    }
    if !items.is_empty() {
        let mut lines = manual.to_owned();
        for hint in &items {
            if !lines.is_empty() {
                lines.push('\n');
            }
            lines.push_str(&hint.line);
        }
        next.cosy_readings = Some(lines);
    }
    Ok((next, items.len()))
}

pub(in crate::tts) async fn planning(
    conn: &Connection,
    source: &str,
    manual: Option<&str>,
    layout: bool,
) -> Result<(crate::tts::planner::Phrasing, Vec<String>), ApiError> {
    let (phrases, items) = if layout {
        phrasing::plan(conn, source, manual).await?
    } else {
        let result = chat::completion(conn, chat::request_body(&conn.view, source, false)).await?;
        let (items, _) = hints::decode(chat::content(&result)?, source, manual.unwrap_or_default())
            .ok_or_else(chat::malformed)?;
        (Default::default(), items)
    };
    Ok((phrases, items.into_iter().map(|h| h.line).collect()))
}
