//! 后台任务暂停后，所有者可以撤回剩余工作。仅允许在本轮已安排的候选中做本地选择。
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Review,
    Existing,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tts::queue) struct Resolution {
    action: Action,
    paused_at_ms: i64,
    remaining: i64,
    confirm: bool,
}

pub(in crate::tts::queue) async fn paused_at(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
) -> Result<Option<i64>, ApiError> {
    let stamp = sqlx::query_scalar(
        "SELECT j.updated_at_ms FROM tts_jobs j JOIN tts_auto_jobs a ON a.job_id=j.id
         JOIN sections s ON s.id=j.section_id AND s.current_revision_id=j.section_revision_id
         JOIN books b ON b.id=j.book_id AND b.owner_id=j.owner_id AND b.trashed_at_ms IS NULL
         WHERE j.owner_id=? AND j.id=? AND j.kind='section' AND j.status='paused'
           AND j.lease_owner IS NULL AND j.control IS NULL AND j.error_code IS NULL
           AND j.chunks_total>0 AND j.chunks_total=j.chunks_done AND j.chunks_total=a.checked
           AND a.phase='finishing' AND a.profile_id='site-workflow'
           AND a.review_digest IS NULL AND a.manual_part IS NULL
           AND NOT EXISTS(SELECT 1 FROM tts_review_listens l WHERE l.job_id=j.id AND l.outcome='pending')
           AND NOT EXISTS(SELECT 1 FROM tts_job_chunks c WHERE c.job_id=j.id AND (c.status!='done' OR c.sending))"
    ).bind(user).bind(id).fetch_optional(&mut *c).await.map_err(internal)?;
    if stamp.is_none() || !automatic::authorized(c, id).await.map_err(internal)? {
        return Ok(None);
    }
    Ok(stamp)
}

pub(in crate::tts::queue) async fn resolve(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<Resolution>,
) -> Result<Json<Value>, ApiError> {
    if !input.confirm || input.remaining <= 0 {
        return Err(invalid());
    }
    let (mut tx, user) = begin(&s, &h, true).await?;
    if paused_at(&mut tx, &user, &id).await? != Some(input.paused_at_ms) {
        return Err(changed());
    }
    // Only revoke grants with a live original. Never change committed
    // decisions, count another owner's job, or expand a partial selection.
    let change = match input.action {
        Action::Review => "DELETE FROM tts_finish_parts",
        Action::Existing => {
            "UPDATE tts_finish_parts SET tries=0,use_text=0,comparison_hash=NULL,winner=NULL"
        }
    };
    let affected = sqlx::query(&format!("{change} WHERE job_id=? AND ordinal IN
        (SELECT ordinal FROM tts_auto_calls WHERE job_id=? AND kind='candidate' AND attempt=0 AND file_path IS NOT NULL)"))
        .bind(&id).bind(&id).execute(&mut *tx).await.map_err(internal)?.rows_affected();
    if affected != input.remaining as u64 {
        return Err(changed());
    }
    let status = match input.action {
        Action::Review => {
            if after_selection(&mut tx, &id).await? != "paused" {
                return Err(changed());
            }
            sqlx::query("UPDATE tts_jobs SET error_code='AUTO_REVIEW',error_message='已停止自动择优，请在待复核中选定剩余片段' WHERE id=?")
                .bind(&id).execute(&mut *tx).await.map_err(internal)?;
            "paused"
        }
        Action::Existing => {
            sqlx::query("UPDATE tts_auto_jobs SET current_part=NULL WHERE job_id=?")
                .bind(&id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            "queued"
        }
    };
    complete(tx, &id, status).await
}
