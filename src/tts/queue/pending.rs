//! 每个未解决片段向所有者展示一张复核卡。选择录音不改动正文，也不会把整节重新加入合成队列。
use super::*;
use crate::http::StrictQuery;
use crate::tts::{planner, reading_ai::workflow};
use axum::http::Method;
use serde_json::Value;
mod finish;
mod resolution;
pub(super) use finish::finish;
pub(in crate::tts) use finish::schedule_finish;
pub(super) use resolution::{paused_at, resolve};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    after: Option<i64>,
    job: Option<String>,
}
const FROM: &str = "FROM tts_auto_calls t
 JOIN tts_auto_jobs a ON a.job_id=t.job_id AND a.profile_id='site-workflow'
 JOIN tts_jobs j ON j.id=t.job_id AND j.status='paused' AND j.error_code='AUTO_REVIEW'
 JOIN books b ON b.id=j.book_id AND b.owner_id=j.owner_id AND b.trashed_at_ms IS NULL
 JOIN sections s ON s.id=j.section_id AND s.current_revision_id=j.section_revision_id
 JOIN chapters h ON h.id=s.chapter_id AND h.book_id=b.id
 JOIN section_revisions r ON r.id=j.section_revision_id AND r.section_id=s.id
 JOIN tts_job_chunks c ON c.job_id=j.id AND c.ordinal=t.ordinal AND c.status='done'
 WHERE j.owner_id=? AND t.kind='candidate' AND t.file_path IS NOT NULL AND a.manual_part IS NULL";

// A manual retake makes a new candidate set. An earlier review applies only
// to the exact set that was submitted, both here and on the review page.
const LISTEN_OUTCOME: &str = "(SELECT l.outcome FROM tts_review_listens l
    WHERE l.job_id=t.job_id AND l.ordinal=t.ordinal AND l.last_attempt=(
        SELECT max(x.attempt) FROM tts_auto_calls x WHERE x.job_id=t.job_id
          AND x.ordinal=t.ordinal AND x.kind='candidate' AND x.file_path IS NOT NULL))";

// Counts only. Polling the queue must not prefetch passages, file hashes or
// recordings. Match the same live candidate set as the per-section list.
pub(super) async fn counts(
    c: &mut SqliteConnection,
    owner: &str,
    id: &str,
) -> Result<Option<Value>, ApiError> {
    let (pending, eligible): (i64, i64) = sqlx::query_as(&format!(
        "SELECT count(*), count(*) FILTER (WHERE coalesce({LISTEN_OUTCOME}='unavailable',1))
         {FROM} AND j.id=? AND t.attempt=0"
    ))
    .bind(owner)
    .bind(id)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    if pending == 0 {
        return Ok(None);
    }
    let astra = if eligible > 0
        && automatic::review_version(c, id)
            .await
            .map_err(internal)?
            .is_some()
    {
        eligible
    } else {
        0
    };
    let finish = automatic::authorized(c, id).await.map_err(internal)?;
    Ok(Some(
        json!({"pending":pending,"astra":astra,"finish":finish}),
    ))
}

pub(super) async fn list(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictQuery(page): StrictQuery<Page>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let rows=sqlx::query(&format!("SELECT t.rowid AS cursor,j.id,j.model_key,t.ordinal,b.title AS book,h.title AS chapter,s.title AS section,
        substr(r.text,c.start_char+1,c.end_char-c.start_char) AS passage,
        substr(r.text,max(c.start_char-23,1),min(c.start_char,24)) AS prior,
        substr(r.text,c.end_char+1,24) AS following,
        {LISTEN_OUTCOME} AS listen_outcome,
        (SELECT max(0,2-count(*)) FROM tts_auto_calls x WHERE x.job_id=t.job_id AND x.ordinal=t.ordinal
          AND x.kind IN ('synthesis','second')) AS retries,
        (SELECT json_object('fault',result->>'fault','confidence',result->>'confidence') FROM tts_auto_calls x
         WHERE x.job_id=t.job_id AND x.ordinal=t.ordinal AND x.kind='listen' AND x.attempt=0
           AND x.fingerprint=t.fingerprint AND x.result IS NOT NULL) AS finding,
        (SELECT max(attempt) FROM tts_auto_calls x WHERE x.job_id=j.id AND x.ordinal=t.ordinal AND x.kind='synthesis') AS latest
        {FROM} AND t.attempt=0 AND t.rowid>? AND (? IS NULL OR j.id=?) ORDER BY t.rowid LIMIT 21"))
        .bind(&user).bind(page.after.unwrap_or(0)).bind(&page.job).bind(&page.job).fetch_all(&mut *tx).await.map_err(internal)?;
    let next = (rows.len() > 20).then(|| rows[19].get::<i64, _>("cursor"));
    let mut items = Vec::new();
    let mut grants = std::collections::HashMap::new();
    for r in rows.iter().take(20) {
        let id = r.get::<&str, _>("id");
        let ordinal = r.get::<i64, _>("ordinal");
        let candidates:Vec<(i64,String,String)>=sqlx::query_as("SELECT attempt,fingerprint,result FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND kind='candidate' AND file_path IS NOT NULL ORDER BY attempt")
            .bind(id).bind(ordinal).fetch_all(&mut *tx).await.map_err(internal)?;
        let mut takes = vec![];
        for (attempt, hash, raw) in candidates {
            let mut info: Value = serde_json::from_str(&raw).map_err(internal)?;
            info["attempt"] = json!(attempt);
            info["digest"] = json!(hash);
            takes.push(info);
        }
        if !grants.contains_key(id) {
            let current = automatic::authorized(&mut tx, id).await.map_err(internal)?;
            let version = automatic::review_version(&mut tx, id)
                .await
                .map_err(internal)?;
            let finish = if current {
                let site = workflow::Site::load(&mut tx).await?;
                Some((
                    site.version,
                    site.finish_option(),
                    site.judge_label(&mut tx).await?,
                ))
            } else {
                None
            };
            grants.insert(id, (current, version, finish));
        }
        let (current, version, ref finish) = grants[id];
        let outcome = r.get::<Option<&str>, _>("listen_outcome");
        let can_listen = matches!(outcome, None | Some("unavailable"));
        let outcome = outcome
            .filter(|s| matches!(*s, "undecided" | "interrupted" | "blocked" | "unavailable"));
        let finding = r
            .get::<Option<&str>, _>("finding")
            .map(serde_json::from_str::<Value>)
            .transpose()
            .map_err(internal)?;
        items.push(json!({"job_id":id,"book":r.get::<&str,_>("book"),"chapter":r.get::<&str,_>("chapter"),
            "section":r.get::<&str,_>("section"),"part":ordinal+1,"before":r.get::<&str,_>("prior"),"passage":r.get::<&str,_>("passage"),
            "after":r.get::<&str,_>("following"),"model":r.get::<&str,_>("model_key"),"takes":takes,
            "remaining":5-r.get::<Option<i64>,_>("latest").unwrap_or(2).max(2),
            "current":current,"listen_version":version.filter(|_|can_listen),"listen_outcome":outcome,
            "finish_version":finish.as_ref().map(|v|v.0),"finish":finish.as_ref().map(|v|v.1),
            "text_judge":finish.as_ref().and_then(|v|v.2.as_deref()),
            "local_retries":r.get::<i64,_>("retries"),"original_finding":finding}));
    }
    Ok(Json(json!({"items":items,"next":next})))
}

async fn candidate(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
    part: i64,
    attempt: i64,
    digest: &str,
) -> Result<sqlx::sqlite::SqliteRow, ApiError> {
    if part < 1 || !(0..=5).contains(&attempt) || digest.len() != 64 {
        return Err(missing());
    }
    sqlx::query(&format!("SELECT t.file_path,t.result,t.fingerprint AS review_digest,
        substr(r.text,c.start_char+1,c.end_char-c.start_char) AS passage,a.effective_plan,c.start_char,c.end_char,r.text
        {FROM} AND j.id=? AND t.ordinal=? AND t.attempt=? AND t.fingerprint=?"))
        .bind(user).bind(id).bind(part-1).bind(attempt).bind(digest).fetch_optional(c).await.map_err(internal)?.ok_or_else(missing)
}
pub(super) async fn preview(
    State(s): State<LibraryState>,
    h: HeaderMap,
    method: Method,
    Path((id, part, attempt, digest)): Path<(String, i64, i64, String)>,
) -> Result<Response, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let row = candidate(&mut tx, &user, &id, part, attempt, &digest).await?;
    tx.commit().await.map_err(internal)?;
    let file = automatic_review::checked_file(&s, &row, &digest).await?;
    let etag = uuid::Uuid::parse_str(digest.get(..32).ok_or_else(missing)?)
        .map_err(internal)?
        .to_string();
    crate::audio::serve::opened_as(file, &etag, h, method, "audio/mpeg", "private, no-store").await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    action: String,
    attempt: i64,
    digest: String,
    #[serde(default)]
    rule: Option<String>,
    #[serde(default)]
    confirm_synthesis: bool,
    remaining: Option<i64>,
}
pub(super) async fn decide(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path((id, part)): Path<(String, i64)>,
    StrictJson(input): StrictJson<Choice>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    let row = candidate(&mut tx, &user, &id, part, input.attempt, &input.digest).await?;
    if !automatic::authorized(&mut tx, &id)
        .await
        .map_err(internal)?
    {
        return Err(invalid());
    }
    automatic_review::checked_file(&s, &row, &input.digest).await?;
    let ordinal = part - 1;
    let mut status = "queued";
    match input.action.as_str() {
        "accept"
            if input.rule.is_none() && !input.confirm_synthesis && input.remaining.is_none() =>
        {
            select_take(
                &mut tx,
                &id,
                ordinal,
                input.attempt,
                &input.digest,
                &row,
                true,
            )
            .await?;
            status = after_selection(&mut tx, &id).await?;
        }
        "regenerate" if input.confirm_synthesis => {
            if let Some(rule) = &input.rule {
                let plan: planner::Policy =
                    serde_json::from_str(row.get("effective_plan")).map_err(internal)?;
                let a = row.get::<i64, _>("start_char") as usize;
                let b = row.get::<i64, _>("end_char") as usize;
                if !crate::tts::worker::automatic::valid_manual(&plan, row.get("text"), a, b, rule)
                {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "READING_RULE",
                        "请填写本段唯一出现的词语和带调拼音，确保它能改变该模型的实际输入",
                        RequestId,
                    ));
                }
            }
            let attempt:i64=sqlx::query_scalar("SELECT max(2,coalesce(max(attempt),0))+1 FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND kind='synthesis'")
                .bind(&id).bind(ordinal).fetch_one(&mut *tx).await.map_err(internal)?;
            // A client can replay its POST even after the worker has finished
            // and paused again. Check the remaining attempts in this write
            // transaction, including attempts without a playable response.
            if attempt > 5 || input.remaining != Some(6 - attempt) {
                return Err(invalid());
            }
            sqlx::query("UPDATE tts_auto_jobs SET manual_part=?,manual_attempt=?,manual_rule=?,review_digest=NULL,phase='synthesis',current_part=? WHERE job_id=? AND profile_id=?")
                .bind(ordinal).bind(attempt).bind(&input.rule).bind(part).bind(&id).bind(workflow::SITE).execute(&mut *tx).await.map_err(internal)?;
        }
        _ => return Err(invalid()),
    }
    complete(tx, &id, status).await
}

pub(in crate::tts) async fn select_take(
    c: &mut SqliteConnection,
    id: &str,
    ordinal: i64,
    attempt: i64,
    digest: &str,
    row: &sqlx::sqlite::SqliteRow,
    manual: bool,
) -> Result<(), ApiError> {
    let take: Value = serde_json::from_str(row.get("result")).map_err(internal)?;
    let issue: Option<String> = sqlx::query_scalar(
        "SELECT result->>'issue' FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND kind='candidate' AND attempt=0",
    )
    .bind(id)
    .bind(ordinal)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    let report = json!({"manual":manual,"seed":take["seed"],"split":take["split"],"reading_method":take["reading_method"],"issue":issue});
    // Release the verified retained recording, not the original temp path.
    let n = sqlx::query(
        "UPDATE tts_job_chunks SET file_path=?,duration_ms=?,repair_seed=CASE WHEN ?=0 THEN repair_seed ELSE ? END
         WHERE job_id=? AND ordinal=? AND status='done' AND EXISTS (
          SELECT 1 FROM tts_auto_calls t WHERE t.job_id=tts_job_chunks.job_id AND t.ordinal=tts_job_chunks.ordinal
            AND t.kind='candidate' AND t.attempt=? AND t.file_path=? AND t.fingerprint=?)",
    )
    .bind(row.get::<&str, _>("file_path"))
    .bind(take["duration_ms"].as_i64().ok_or_else(invalid)?)
    .bind(attempt)
    .bind(take["seed"].as_i64())
    .bind(id)
    .bind(ordinal)
    .bind(attempt)
    .bind(row.get::<&str, _>("file_path"))
    .bind(digest)
    .execute(&mut *c).await.map_err(internal)?;
    if n.rows_affected() != 1 {
        return Err(changed());
    }
    sqlx::query(
        "INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint,result) VALUES(?,?,?,'decision',?,?)",
    )
    .bind(id).bind(ordinal).bind(attempt).bind(digest).bind(report.to_string())
    .execute(&mut *c).await.map_err(internal)?;
    sqlx::query(
        "UPDATE tts_auto_calls SET file_path=NULL WHERE job_id=? AND ordinal=? AND file_path IS NOT NULL",
    )
    .bind(id).bind(ordinal).execute(&mut *c).await.map_err(internal)?;
    if attempt != 0 {
        sqlx::query("UPDATE tts_auto_jobs SET replaced=replaced+1 WHERE job_id=?")
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

async fn after_selection(c: &mut SqliteConnection, id: &str) -> Result<&'static str, ApiError> {
    let next: Option<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT ordinal+1,fingerprint,result->>'issue' FROM tts_auto_calls WHERE job_id=?
         AND kind='candidate' AND attempt=0 AND file_path IS NOT NULL ORDER BY ordinal LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?;
    sqlx::query(
        "UPDATE tts_auto_jobs SET review_digest=?,current_part=?,issue=?,phase=? WHERE job_id=?",
    )
    .bind(next.as_ref().map(|x| &x.1))
    .bind(next.as_ref().map(|x| x.0))
    .bind(next.as_ref().and_then(|x| x.2.as_deref()))
    .bind(if next.is_some() {
        "review"
    } else {
        "generating"
    })
    .bind(id)
    .execute(&mut *c)
    .await
    .map_err(internal)?;
    Ok(if next.is_some() { "paused" } else { "queued" })
}

async fn complete(
    mut tx: sqlx::Transaction<'_, sqlx::Sqlite>,
    id: &str,
    status: &str,
) -> Result<Json<Value>, ApiError> {
    sqlx::query("UPDATE tts_jobs SET status=?,error_code=CASE WHEN ?='paused' THEN error_code END,error_message=CASE WHEN ?='paused' THEN error_message END,updated_at_ms=?,next_attempt_at_ms=NULL WHERE id=? AND status='paused'")
        .bind(status).bind(status).bind(status).bind(crate::auth::now_ms()).bind(id).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"status":status})))
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Selection {
    part: i64,
    digest: String,
    last_attempt: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Originals {
    selections: Vec<Selection>,
    confirm_originals: bool,
}

// Hash outside the SQLite writer lock. Only immutable, owner-scoped recordings
// can be selected. Recheck every path and the candidate set in the commit.
pub(super) async fn originals(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<Originals>,
) -> Result<Json<Value>, ApiError> {
    let (mut read, owner) = crate::library::begin_preview(&s, &h).await?;
    let picks = input.selections;
    if !input.confirm_originals {
        return Err(invalid());
    }
    validate(&picks, REVIEW_LIMIT)?;
    let mut paths = Vec::with_capacity(picks.len());
    for p in &picks {
        let row = candidate(&mut read, &owner, &id, p.part, 0, &p.digest).await?;
        automatic_review::checked_file(&s, &row, &p.digest).await?;
        paths.push(row.get::<String, _>("file_path"));
    }
    read.commit().await.map_err(internal)?;
    let (mut tx, user) = begin(&s, &h, true).await?;
    if owner != user
        || !automatic::authorized(&mut tx, &id)
            .await
            .map_err(internal)?
    {
        return Err(invalid());
    }
    for (p, path) in picks.iter().zip(&paths) {
        let row = candidate(&mut tx, &user, &id, p.part, 0, &p.digest).await?;
        // Attempts only append. A new manual take invalidates the preview.
        if row.get::<&str, _>("file_path") != path {
            return Err(changed());
        }
        check_latest(&mut tx, &id, p).await?;
        select_take(&mut tx, &id, p.part - 1, 0, &p.digest, &row, true).await?;
    }
    let status = after_selection(&mut tx, &id).await?;
    complete(tx, &id, status).await
}

const REVIEW_LIMIT: usize = 128;

fn validate(picks: &[Selection], limit: usize) -> Result<(), ApiError> {
    let mut seen = std::collections::HashSet::new();
    if !(1..=limit).contains(&picks.len())
        || picks
            .iter()
            .any(|p| p.part < 1 || !(0..=5).contains(&p.last_attempt) || !seen.insert(p.part))
    {
        return Err(invalid());
    }
    Ok(())
}

fn changed() -> ApiError {
    ApiError::new(
        StatusCode::PRECONDITION_FAILED,
        "VERSION_MISMATCH",
        "候选或听审授权已改变，请刷新待复核列表",
        RequestId,
    )
}
async fn check_latest(c: &mut SqliteConnection, id: &str, p: &Selection) -> Result<(), ApiError> {
    let last:i64=sqlx::query_scalar("SELECT max(attempt) FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND kind='candidate' AND file_path IS NOT NULL")
        .bind(id).bind(p.part-1).fetch_one(&mut *c).await.map_err(internal)?;
    if last != p.last_attempt {
        return Err(changed());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Listen {
    selections: Vec<Selection>,
    workflow_version: i64,
    confirm_openai_audio: bool,
}

pub(super) async fn listen(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<Listen>,
) -> Result<Json<Value>, ApiError> {
    if !input.confirm_openai_audio {
        return Err(invalid());
    }
    validate(&input.selections, REVIEW_LIMIT)?;
    let (mut tx, user) = begin(&s, &h, true).await?;
    schedule_listening(&mut tx, &user, &id, &input).await?;
    complete(tx, &id, "queued").await
}

async fn schedule_listening(
    tx: &mut SqliteConnection,
    user: &str,
    id: &str,
    input: &Listen,
) -> Result<(), ApiError> {
    for p in &input.selections {
        candidate(tx, user, id, p.part, 0, &p.digest).await?;
        check_latest(tx, id, p).await?;
        let n=sqlx::query("INSERT INTO tts_review_listens(job_id,ordinal,last_attempt,workflow_version,outcome)
             VALUES(?,?,?,?,'pending') ON CONFLICT(job_id,ordinal) DO UPDATE SET
             last_attempt=excluded.last_attempt,workflow_version=excluded.workflow_version,outcome='pending'
             WHERE (last_attempt<excluded.last_attempt AND outcome!='pending')
                OR (last_attempt=excluded.last_attempt AND outcome='unavailable')")
            .bind(id).bind(p.part-1).bind(p.last_attempt).bind(input.workflow_version)
            .execute(&mut *tx).await.map_err(internal)?;
        if n.rows_affected() != 1 {
            return Err(changed());
        }
    }
    if automatic::review_version(tx, id).await.map_err(internal)? != Some(input.workflow_version) {
        return Err(changed());
    }
    // A fresh grant for the completed plan. The worker verifies each
    // retained digest and can only dispatch listening or blind comparisons.
    sqlx::query("UPDATE tts_auto_jobs SET profile_version=?,listen_allowed=1,phase='listen',current_part=NULL,review_digest=NULL WHERE job_id=?")
        .bind(input.workflow_version).bind(id).execute(&mut *tx).await.map_err(internal)?;
    Ok(())
}
