//! 仅在例外情况下人工复核。只有所有者可试听被暂扣的原音频或明确放行该版本。
//! 复核不会重置请求上限。
use super::*;
use axum::http::Method;
use sha2::{Digest, Sha256};

pub(super) async fn summary(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
) -> Result<Option<Value>, ApiError> {
    let raw:Option<String>=sqlx::query_scalar("SELECT json_object(
        'phase',phase,'readings',readings,'checked',checked,'replaced',replaced,'current_part',current_part,
        'issue',issue,'extra_tts',extra_tts,'repair_limit',repair_limit*retake_enabled,
        'quick',json(CASE WHEN quick THEN 'true' ELSE 'false' END),
        'finish_tts',finish_tts,
        'requests',comparisons+(SELECT count(*) FROM tts_auto_calls WHERE job_id=a.job_id AND kind NOT IN ('synthesis','second','decision','candidate')))
        FROM tts_auto_jobs a WHERE job_id=?").bind(id).fetch_optional(&mut *c).await.map_err(internal)?;
    let Some(raw) = raw else { return Ok(None) };
    let mut summary: Value = serde_json::from_str(&raw).map_err(internal)?;
    if summary["phase"] == "finishing" {
        let (scheduled,remaining,held):(i64,i64,i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM tts_finish_parts WHERE job_id=?1),count(f.ordinal),count(*)
             FROM tts_auto_calls t LEFT JOIN tts_finish_parts f ON f.job_id=t.job_id AND f.ordinal=t.ordinal
             WHERE t.job_id=?1 AND t.kind='candidate' AND t.attempt=0 AND t.file_path IS NOT NULL"
        ).bind(id).fetch_one(&mut *c).await.map_err(internal)?;
        summary["finishing"] = json!({"scheduled":scheduled,"remaining":remaining,"held":held});
    }
    if summary["phase"] == "review" {
        if let Some(counts) = pending::counts(c, user, id).await? {
            summary["review_counts"] = counts;
        }
    }
    Ok(Some(summary))
}

async fn owner(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
) -> Result<sqlx::sqlite::SqliteRow, ApiError> {
    sqlx::query("SELECT a.review_digest,a.checked,a.issue,j.status,j.control,j.started_at_ms,j.finished_at_ms,
        j.chunks_total,c.file_path,c.start_char,c.end_char,
        (SELECT duration_ms FROM audio_renditions WHERE id=j.result_rendition_id AND book_id=j.book_id) AS audio_ms,
        CASE WHEN j.chunks_total>0 AND a.checked=j.chunks_total AND j.status IN ('running','queued','paused','retry_wait')
        THEN (SELECT sum(d.duration_ms) FROM tts_job_chunks d WHERE d.job_id=j.id AND d.status='done'
               HAVING count(d.duration_ms)=j.chunks_total) END AS parts_ms,
        CASE WHEN a.profile_id!='site-workflow' AND a.review_digest IS NOT NULL AND j.status='paused' AND s.current_revision_id=j.section_revision_id
        THEN substr(r.text,c.start_char+1,c.end_char-c.start_char) END AS passage
        FROM tts_auto_jobs a JOIN tts_jobs j ON j.id=a.job_id AND j.owner_id=?
        JOIN books b ON j.book_id=b.id AND b.owner_id=j.owner_id AND b.trashed_at_ms IS NULL
        JOIN sections s ON s.id=j.section_id JOIN chapters h ON h.id=s.chapter_id AND h.book_id=b.id
        JOIN section_revisions r ON r.id=j.section_revision_id AND r.section_id=s.id
        LEFT JOIN tts_job_chunks c ON c.job_id=j.id AND c.ordinal=a.checked AND c.status='done'
        WHERE j.id=? AND j.kind='section'")
        .bind(user).bind(id).fetch_optional(c).await.map_err(internal)?.ok_or_else(missing)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReportPage {
    after: Option<i64>,
}

// A reserved send already appears in the totals even if its reply is pending.
// Only compute this for the open report, not for every job on every queue poll.
async fn remaining_calls(c: &mut SqliteConnection, id: &str) -> Result<Value, ApiError> {
    let (tts, checks): (i64, i64) = sqlx::query_as(
        "WITH pending AS (
            SELECT f.tries, f.use_text, f.comparison_hash,
                count(x.kind) FILTER (WHERE x.kind='synthesis') AS spoken,
                count(x.kind) FILTER (WHERE x.kind IN ('asr','tone','analysis')) AS checked,
                f.tries>0 OR EXISTS(SELECT 1 FROM tts_auto_calls alt WHERE alt.job_id=f.job_id
                    AND alt.ordinal=f.ordinal AND alt.kind='candidate' AND alt.attempt>0
                    AND alt.file_path IS NOT NULL) AS multiple
            FROM tts_finish_parts f
            JOIN tts_auto_calls t ON t.job_id=f.job_id AND t.ordinal=f.ordinal AND t.kind='candidate'
                AND t.attempt=0 AND t.file_path IS NOT NULL
            LEFT JOIN tts_auto_calls x ON x.job_id=f.job_id AND x.ordinal=f.ordinal
                AND x.attempt>=f.first_try AND x.attempt<f.first_try+f.tries
            WHERE f.job_id=? GROUP BY f.ordinal
         )
         SELECT coalesce(sum(tries-spoken),0),
            coalesce(sum(max(0,tries*(1+use_text+coalesce((SELECT settings->>'tones' FROM speech_workflow),1))-checked)
                + (multiple AND use_text AND comparison_hash IS NULL)),0)
         FROM pending",
    ).bind(id).fetch_one(c).await.map_err(internal)?;
    Ok(json!({"tts":tts,"requests":checks}))
}

pub(super) async fn report(
    crate::http::StrictQuery(page): crate::http::StrictQuery<ReportPage>,
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let job = owner(&mut tx, &user, &id).await?;
    let summary = summary(&mut tx, &user, &id).await?.ok_or_else(missing)?;
    let paused = if summary["finishing"]["remaining"]
        .as_i64()
        .is_some_and(|v| v > 0)
        && job.get::<&str, _>("status") == "paused"
    {
        pending::paused_at(&mut tx, &user, &id).await?
    } else {
        None
    };
    let elapsed = job.get::<Option<i64>, _>("started_at_ms").map(|start| {
        job.get::<Option<i64>, _>("finished_at_ms")
            .unwrap_or_else(crate::auth::now_ms)
            .saturating_sub(start)
            .max(0)
    });
    let counts: String = sqlx::query_scalar(
        "SELECT json_object(
        'planning',count(*) FILTER(WHERE kind IN ('reading','annotation')),
        'asr',count(*) FILTER(WHERE kind='asr'),
        'tone',count(*) FILTER(WHERE kind='tone'),
        'analysis',count(*) FILTER(WHERE kind='analysis'),
        'comparison',(SELECT comparisons FROM tts_auto_jobs WHERE job_id=?1),
        'listening',count(*) FILTER(WHERE kind IN ('ab','ba','listen')))
        FROM tts_auto_calls WHERE job_id=?1",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let counts: Value = serde_json::from_str(&counts).map_err(internal)?;
    let mut activity = json!({"status":job.get::<&str,_>("status"),"control":job.get::<Option<&str>,_>("control"),
        "paused_at_ms":paused,"elapsed_ms":elapsed,"audio_ms":job.get::<Option<i64>,_>("audio_ms"),
        "parts_ms":job.get::<Option<i64>,_>("parts_ms"),"requests":counts});
    if summary["phase"] == "finishing" {
        activity["remaining_max"] = remaining_calls(&mut tx, &id).await?;
    }
    let after = page.after.unwrap_or(0);
    if after < 0 {
        return Err(invalid());
    }

    // Use one ordinal cursor for decisions and still-held listening outcomes.
    // A held part has no decision until selection releases its candidate files.
    let mut rows:Vec<(i64,i64,Option<String>,String)>=sqlx::query_as(
        "SELECT d.ordinal,d.attempt,d.result,coalesce(l.outcome,'')
         FROM tts_auto_calls d LEFT JOIN tts_review_listens l
         ON l.job_id=d.job_id AND l.ordinal=d.ordinal
         WHERE d.job_id=?1 AND d.kind='decision' AND d.ordinal>=?2 AND d.result IS NOT NULL
           AND (json_extract(d.result,'$.issue') IS NOT NULL OR d.result->>'tone_note'=1 OR l.outcome='selected')
         UNION ALL
         SELECT l.ordinal,l.last_attempt,NULL,l.outcome FROM tts_review_listens l
         WHERE l.job_id=?1 AND l.ordinal>=?2 AND l.outcome IN ('undecided','blocked','interrupted','unavailable')
          AND l.last_attempt=(SELECT max(t.attempt) FROM tts_auto_calls t WHERE t.job_id=l.job_id AND t.ordinal=l.ordinal
            AND t.kind='candidate' AND t.file_path IS NOT NULL)
         ORDER BY 1 LIMIT 129"
    ).bind(&id).bind(after).fetch_all(&mut *tx).await.map_err(internal)?;
    let next = (rows.len() > 128).then(|| rows[127].0 + 1);
    rows.truncate(128);
    let mut astra_parts = vec![];
    let mut listen_pending = vec![];
    let mut choices = vec![];
    let mut tone_notes = vec![];
    for (ord, attempt, raw, outcome) in rows {
        let Some(raw) = raw else {
            listen_pending.push(json!({"part":ord+1,"outcome":outcome}));
            continue;
        };
        if outcome == "selected" {
            astra_parts.push(ord + 1)
        }
        let mut v: Value = serde_json::from_str(&raw).map_err(internal)?;
        if v.as_object_mut().ok_or_else(invalid)?.remove("tone_note") == Some(json!(true)) {
            tone_notes.push(ord + 1);
        }
        if !v["issue"].is_null() {
            v["part"] = json!(ord + 1);
            v["attempt"] = json!(attempt);
            choices.push(v);
        }
    }
    let mut review = Value::Null;
    if let Some(text) = job.get::<Option<&str>, _>("passage") {
        if automatic::authorized(&mut tx, &id)
            .await
            .map_err(internal)?
        {
            review = json!({"part":job.get::<i64,_>("checked")+1,"passage":text,"digest":job.get::<&str,_>("review_digest")});
        }
    }
    Ok(Json(
        json!({"activity":activity,"next":next,"summary":summary,"total":job.get::<i64,_>("chunks_total").max(job.get::<i64,_>("checked")),"choices":choices,"review":review,"tone_notes":tone_notes,"astra_parts":astra_parts,"listen_pending":listen_pending}),
    ))
}

pub(super) async fn checked_file(
    s: &LibraryState,
    r: &sqlx::sqlite::SqliteRow,
    digest: &str,
) -> Result<tokio::fs::File, ApiError> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    if r.get::<Option<&str>, _>("passage").is_none()
        || r.get::<Option<&str>, _>("review_digest") != Some(digest)
    {
        return Err(missing());
    }
    let path = s
        .files
        .resolve(r.get::<Option<&str>, _>("file_path").ok_or_else(missing)?)
        .map_err(internal)?;
    let mut file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .await
        .map_err(|_| missing())?;
    let meta = file.metadata().await.map_err(internal)?;
    if !meta.is_file() || meta.len() > crate::tts::reading_ai::listening::MAX_BYTES as u64 {
        return Err(missing());
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 65536];
    loop {
        let n = file.read(&mut buf).await.map_err(internal)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if format!("{:x}", hash.finalize()) != digest {
        return Err(missing());
    }
    file.rewind().await.map_err(internal)?;
    Ok(file)
}

pub(super) async fn audio(
    State(s): State<LibraryState>,
    Path((id, digest)): Path<(String, String)>,
    h: HeaderMap,
    method: Method,
) -> Result<Response, ApiError> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let job = owner(&mut tx, &user, &id).await?;
    if !automatic::authorized(&mut tx, &id)
        .await
        .map_err(internal)?
    {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    let file = checked_file(&s, &job, &digest).await?;
    crate::audio::serve::opened_as(file, &id, h, method, "audio/mpeg", "private, no-store").await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirmation {
    digest: String,
    part: i64,
    accept_original: bool,
}
pub(super) async fn accept(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Confirmation>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    let job = owner(&mut tx, &user, &id).await?;
    let ordinal = job.get::<i64, _>("checked");
    if !input.accept_original
        || input.part != ordinal + 1
        || !automatic::authorized(&mut tx, &id)
            .await
            .map_err(internal)?
    {
        return Err(invalid());
    }
    checked_file(&s, &job, &input.digest).await?;
    let issue = job.get::<Option<&str>, _>("issue");
    let decision = json!({"seed":null,"split":false,"issue":issue,"manual":true});
    sqlx::query(
        "INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint,result)
        VALUES(?,?,0,'decision',?,?)",
    )
    .bind(&id)
    .bind(ordinal)
    .bind(&input.digest)
    .bind(decision.to_string())
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    crate::tts::worker::automatic::finish_part(&mut tx, &id, ordinal, false, issue)
        .await
        .map_err(internal)?;
    let n = sqlx::query(
        "UPDATE tts_jobs SET status='queued',error_code=NULL,error_message=NULL,updated_at_ms=?
       WHERE id=? AND status='paused' AND error_code='AUTO_REVIEW'",
    )
    .bind(crate::auth::now_ms())
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if n.rows_affected() != 1 {
        return Err(invalid());
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"status":"queued"})))
}
