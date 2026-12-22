//! 此次授权仅适用于本次生成和已告知的语音识别配置版本。
use super::*;
use crate::stt::Config;
use sha2::{Digest, Sha256};

// Admission freezes the public preset into the job. Its current name,
// selection and availability cannot authorize a different voice. Personal
// cloning retains its separate live grants and content fingerprint.
type Failure = (&'static str, &'static str);
// Keep configuration identity separate from the candidate audio digest.
// The clone content hash is pinned independently by tts_jobs.reference_hash.
pub(crate) async fn identity(c: &mut SqliteConnection, id: &str) -> Result<String, sqlx::Error> {
    let value:String=sqlx::query_scalar(
        "SELECT json_array(j.owner_id,j.section_revision_id,j.provider_id,p.kind,m.id,
            j.model_key,j.voice_key,j.reference_voice_id,j.options_json,
            (SELECT v.id FROM tts_voices v WHERE v.provider_id=j.provider_id AND v.model_key IN ('',j.model_key)
             AND v.voice_key=j.voice_key AND v.present=1 ORDER BY v.model_key DESC LIMIT 1)) || coalesce(
            (SELECT effective_plan FROM tts_auto_jobs WHERE job_id=j.id), j.planner_json, '')
         FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id
         LEFT JOIN tts_models m ON m.provider_id=p.id AND m.model_key=j.model_key WHERE j.id=?")
        .bind(id).fetch_one(c).await?;
    Ok(format!("{:x}", Sha256::digest(value)))
}

pub(crate) async fn invalid_snapshot(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<Option<Failure>, sqlx::Error> {
    let source = sqlx::query(
        "SELECT q.generation,EXISTS(
           SELECT 1 FROM audio_renditions a
           JOIN books b ON b.id=a.book_id
           JOIN users u ON u.id=b.owner_id AND u.active
           JOIN sections s ON s.id=a.section_id
           JOIN chapters ch ON ch.id=s.chapter_id AND ch.book_id=b.id
           JOIN section_revisions r ON r.id=a.section_revision_id AND r.section_id=s.id
           WHERE a.id=j.check_source AND b.owner_id=j.owner_id AND b.trashed_at_ms IS NULL
             AND a.book_id=j.book_id AND a.section_id=j.section_id
             AND a.section_revision_id=j.section_revision_id
             AND a.provider_kind<>'factory'
             AND (q.source_digest IS NULL OR q.source_digest=a.media_sha256)
        ) AS valid FROM tts_jobs j JOIN tts_quality q ON q.job_id=j.id
        WHERE j.id=? AND j.check_source IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await?;
    if let Some(row) = source {
        if !row.get::<bool, _>("valid") {
            return Ok(Some(("QUALITY_STALE", "原音频已变化")));
        }
        if row.get::<i64, _>("generation") == 0 {
            return Ok(None);
        }
        if !local::repairable(c, id).await? {
            return Ok(Some(("QUALITY_STALE", "原声音或授权已变化")));
        }
    }
    invalid_voice(c, id).await
}

pub(super) async fn invalid_voice(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<Option<Failure>, sqlx::Error> {
    let j=sqlx::query("SELECT j.*,p.kind AS provider_kind,(SELECT identity_hash FROM tts_quality WHERE job_id=j.id) AS frozen,
        EXISTS(SELECT 1 FROM tts_models m WHERE m.provider_id=p.id AND m.model_key=j.model_key AND m.present=1 AND p.enabled=1) AS model_present,
        EXISTS(SELECT 1 FROM tts_voices v WHERE v.provider_id=p.id AND v.model_key IN ('',j.model_key) AND v.voice_key=j.voice_key AND v.present=1) AS voice_present
        FROM tts_jobs j
        JOIN users u ON u.id=j.owner_id AND u.active=1
        JOIN books b ON b.id=j.book_id AND b.owner_id=u.id AND b.trashed_at_ms IS NULL
        JOIN chapters ch ON ch.book_id=b.id
        JOIN sections s ON s.chapter_id=ch.id AND s.id=j.section_id AND s.current_revision_id=j.section_revision_id
        JOIN section_revisions r ON r.id=s.current_revision_id AND r.section_id=s.id
        JOIN tts_providers p ON p.id=j.provider_id
        WHERE j.id=? AND j.kind='section' AND NOT EXISTS(SELECT 1 FROM tts_quality q WHERE q.job_id=j.id AND q.provider_version<>p.version)").bind(id).fetch_optional(&mut *c).await?;
    let Some(j) = j else {
        return Ok(Some(("QUALITY_STALE", "正文或所属关系已变更，请重新生成")));
    };
    if let Err(e) = cloning::job_allowed(c, &j, None).await {
        if e.status().is_server_error() {
            return Err(sqlx::Error::Protocol("reference validation failed".into()));
        }
        return Ok(Some((e.code(), e.message())));
    }
    if let Some(frozen) = j.get::<Option<&str>, _>("frozen") {
        if identity(c, id).await? != frozen {
            return Ok(Some(("QUALITY_STALE", "生成来源或声音已变更")));
        }
    }
    if !j.get::<bool, _>("model_present") {
        return Ok(Some(("INVALID_REQUEST", "生成模型不可用")));
    }
    if j.get::<Option<&str>, _>("reference_voice_id").is_none()
        && (!j.get::<bool, _>("voice_present")
            || (j.get::<&str, _>("provider_kind") == "voicestudio"
                && crate::tts::catalog::private_voice(c, j.get("provider_id"), j.get("voice_key"))
                    .await?))
    {
        return Ok(Some((
            "INVALID_REQUEST",
            crate::tts::catalog::PRIVATE_VOICE,
        )));
    }
    Ok(None)
}

// Called only after the caller fenced the running lease or paused owner
// decision, in the same writer transaction.
pub(crate) async fn invalidate(
    c: &mut SqliteConnection,
    id: &str,
    (code, message): Failure,
) -> Result<(), sqlx::Error> {
    let now = crate::auth::now_ms();
    sqlx::query("UPDATE tts_quality SET state='invalidated' WHERE job_id=?")
        .bind(id)
        .execute(&mut *c)
        .await?;
    sqlx::query("UPDATE tts_jobs SET status='failed',lease_owner=NULL,lease_expires_at_ms=NULL,error_code=?,error_message=?,finished_at_ms=?,updated_at_ms=? WHERE id=?")
        .bind(code).bind(message).bind(now).bind(now).bind(id).execute(&mut *c).await?;
    sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?")
        .bind(id)
        .execute(c)
        .await?;
    Ok(())
}

pub(super) fn consent(h: &HeaderMap) -> Result<Option<i64>, ApiError> {
    version_header(h, "x-quality-external-stt-and-charges-consent")
}

pub(super) async fn grant(c: &mut SqliteConnection, v: i64) -> Result<(), ApiError> {
    let view = Config::routed(c, "manual").await.map_err(internal)?.view;
    if !view.generation_quality || !view.enabled || view.version != v {
        return Err(invalid());
    }
    Ok(())
}

pub(super) async fn enroll(
    c: &mut SqliteConnection,
    id: &str,
    consent: Option<i64>,
) -> Result<(), ApiError> {
    if let Some(v) = consent {
        grant(c, v).await?;
        let frozen = identity(c, id).await.map_err(internal)?;
        sqlx::query("INSERT INTO tts_quality(job_id,stt_version,provider_version,identity_hash) SELECT j.id,?2,p.version,?3 FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id WHERE j.id=?1")
            .bind(id)
            .bind(v)
            .bind(frozen)
            .execute(c)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

pub(super) async fn blocked(
    c: &mut SqliteConnection,
    id: &str,
    status: &str,
) -> Result<bool, ApiError> {
    if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=? AND (review_digest IS NOT NULL OR ? IN ('failed','canceled')))")
        .bind(id).bind(status).fetch_one(&mut *c).await.map_err(internal)?{return Ok(true)}
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tts_quality q JOIN tts_jobs j ON j.id=q.job_id WHERE job_id=? AND
      (state IN ('invalidated','review','missing','repeat','unavailable','reserved') OR batch_hold
       OR inflight IS NOT NULL OR j.error_code='QUALITY_UNCERTAIN' OR exhausted OR ?='canceled'))",
    )
    .bind(id)
    .bind(status)
    .fetch_one(c)
    .await
    .map_err(internal)
}

pub(super) async fn policy(
    State(s): State<LibraryState>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, _) = begin(&s, &h, false).await?;
    let v = Config::routed(&mut tx, "manual")
        .await
        .map_err(internal)?
        .view;
    let recipient = if v.generation_quality && v.enabled {
        crate::stt::endpoint(&v.endpoint_url)
            .ok()
            .map(|u| u.origin().ascii_serialization())
    } else {
        None
    };
    Ok(Json(json!({"recipient":recipient,"version":v.version})))
}

pub(super) async fn owned(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
) -> Result<sqlx::sqlite::SqliteRow, ApiError> {
    sqlx::query("SELECT q.*,EXISTS(SELECT 1 FROM sections s WHERE s.id=j.section_id AND s.current_revision_id=j.section_revision_id) AS current_revision,(SELECT v.id FROM reference_voices v WHERE v.id=j.reference_voice_id AND v.owner_id=j.owner_id) AS owned_reference,j.check_source,j.status,j.error_code,j.section_revision_id,j.section_id,coalesce(j.provider_id,'archived') AS provider_id,j.model_key,j.options_json,j.book_id,j.reference_voice_id FROM tts_quality q JOIN tts_jobs j ON j.id=q.job_id
        JOIN books b ON b.id=j.book_id AND b.owner_id=j.owner_id
        WHERE j.id=? AND j.owner_id=? AND b.trashed_at_ms IS NULL")
        .bind(id).bind(user).fetch_optional(c).await.map_err(internal)?.ok_or_else(missing)
}

// Map only exact UTF-16 boundaries. Never round through a surrogate pair.
pub(super) fn scalar_range(text: &str, start: u64, end: u64) -> Option<(usize, usize)> {
    if start == end {
        let mut offset = 0;
        for (i, c) in text.chars().enumerate() {
            if offset == start {
                return Some((i, i));
            }
            offset += c.len_utf16() as u64;
        }
        return (offset == start).then(|| (text.chars().count(), text.chars().count()));
    }
    if start > end {
        return None;
    }
    let mut offset = 0;
    let mut first = None;
    for (i, ch) in text.chars().enumerate() {
        if offset == start {
            first = Some(i);
        }
        offset += ch.len_utf16() as u64;
        if offset >= end {
            return (offset == end).then_some((first?, i + 1));
        }
    }
    None
}

#[test]
fn quality_scalar_boundaries() {
    assert_eq!(scalar_range("🌙甲乙", 2, 4), Some((1, 3)));
    for (a, b) in [(1, 3), (0, 1), (3, 2), (2, 5)] {
        assert_eq!(scalar_range("🌙甲乙", a, b), None);
    }
}

pub(super) async fn status(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let r = owned(&mut tx, &u, &id).await?;
    let mut diagnostic: Option<Value> = r
        .get::<Option<&str>, _>("diagnostic")
        .map(serde_json::from_str)
        .transpose()
        .map_err(internal)?;
    if let Some(d) = diagnostic.as_mut() {
        let text: Option<String> =
            sqlx::query_scalar("SELECT text FROM section_revisions WHERE id=? AND section_id=?")
                .bind(r.get::<&str, _>("section_revision_id"))
                .bind(r.get::<&str, _>("section_id"))
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
        let bounds = d["start_utf16"].as_u64().zip(d["end_utf16"].as_u64());
        if let Some((a, b)) = bounds.and_then(|(a, b)| scalar_range(text.as_deref()?, a, b)) {
            d["start_char"] = json!(a);
            d["end_char"] = json!(b);
        }
    }
    Ok(Json(
        json!({"source_id":r.get::<Option<&str>,_>("check_source"),"model_key":r.get::<&str,_>("model_key"),"provider_id":r.get::<&str,_>("provider_id"),
        "reference_voice_id":r.get::<Option<&str>,_>("owned_reference"),"current_revision":r.get::<bool,_>("current_revision"),
        "state":r.get::<&str,_>("state"),"section_revision_id":r.get::<&str,_>("section_revision_id"),
        "digest":r.get::<Option<&str>,_>("digest"),"requests":r.get::<i64,_>("requests"),
        "windows_done":r.get::<i64,_>("windows_done"),"stt_version":r.get::<i64,_>("stt_version"),
        "diagnostic":diagnostic,"recovery":recovery::report(&mut tx,&r).await?}),
    ))
}

pub(super) async fn audio(
    State(s): State<LibraryState>,
    Path((id, digest)): Path<(String, String)>,
    h: HeaderMap,
    method: axum::http::Method,
) -> Result<Response, ApiError> {
    let (tx, u) = begin(&s, &h, false).await?;
    serve_review(s, tx, u, id, digest, h, method, true).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve_review(
    s: LibraryState,
    mut tx: crate::library::Tx<'static>,
    u: String,
    id: String,
    digest: String,
    h: HeaderMap,
    method: axum::http::Method,
    record_listen: bool,
) -> Result<Response, ApiError> {
    let r = owned(&mut tx, &u, &id).await?;
    if r.get::<&str, _>("state") != "review"
        || r.get::<&str, _>("status") != "paused"
        || r.get::<Option<&str>, _>("digest") != Some(&digest)
        || invalid_snapshot(&mut tx, &id)
            .await
            .map_err(internal)?
            .is_some()
    {
        return Err(missing());
    }
    let path = r
        .get::<Option<&str>, _>("preview_path")
        .ok_or_else(missing)?;
    tx.commit().await.map_err(internal)?;
    let absolute = s.files.resolve(path).map_err(internal)?;
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&absolute)
        .await
        .map_err(|_| missing())?;
    let get = method == axum::http::Method::GET;
    let mut file = file;
    let local = get && r.get::<Option<&str>, _>("check_source").is_some();
    let stamp = |m: std::fs::Metadata| {
        use std::os::unix::fs::MetadataExt;
        m.is_file()
            .then(|| {
                format!(
                    "{}:{}:{}:{}:{}",
                    m.dev(),
                    m.ino(),
                    m.len(),
                    m.ctime(),
                    m.ctime_nsec()
                )
            })
            .ok_or_else(missing)
    };
    let fingerprint = stamp(file.metadata().await.map_err(internal)?)?;
    let cached = r.get::<Option<&str>, _>("listened_digest") == Some(&digest)
        && r.get::<Option<&str>, _>("listened_stamp") == Some(&fingerprint);
    if local && !cached {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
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
    }
    let response = crate::audio::serve::opened_as(
        file,
        &id,
        h.clone(),
        method,
        "audio/mpeg",
        "private, no-store",
    )
    .await?;
    if record_listen && local && response.status().is_success() {
        // Never upgrade a WAL read snapshot after I/O. Reauthenticate GET
        // without requiring a mutation CSRF token from the audio element.
        let (mut tx, user) = crate::library::begin_checked(&s, &h, true, false).await?;
        if user != u {
            return Err(missing());
        }
        let current = owned(&mut tx, &u, &id).await?;
        if current.get::<&str, _>("state") != "review"
            || current.get::<&str, _>("status") != "paused"
            || current.get::<Option<&str>, _>("digest") != Some(&digest)
            || current.get::<Option<&str>, _>("preview_path") != Some(path)
            || current.get::<i64, _>("generation") != r.get::<i64, _>("generation")
            || current.get::<Option<&str>, _>("check_source")
                != r.get::<Option<&str>, _>("check_source")
            || invalid_snapshot(&mut tx, &id)
                .await
                .map_err(internal)?
                .is_some()
            || stamp(absolute.symlink_metadata().map_err(|_| missing())?)? != fingerprint
        {
            return Err(missing());
        }
        if !cached {
            sqlx::query("UPDATE tts_quality SET listened_digest=?,listened_stamp=? WHERE job_id=?")
                .bind(&digest)
                .bind(fingerprint)
                .bind(&id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
    }
    Ok(response)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    digest: String,
    requests: i64,
    action: String,
}

pub(super) async fn decide(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(d): StrictJson<Decision>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    let r = owned(&mut tx, &u, &id).await?;
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?;
    let version = consent(&h)?;
    let bytes = json!({"quality_job":id,"decision":d,"version":version}).to_string();
    if let Some((_, body)) =
        crate::http::replay(&mut tx, &u, key, bytes.as_bytes(), RequestId).await?
    {
        return Ok(Json(serde_json::from_str(&body).map_err(internal)?));
    }
    if r.get::<&str, _>("status") != "paused"
        || r.get::<Option<&str>, _>("digest") != Some(&d.digest)
        || r.get::<i64, _>("requests") != d.requests
    {
        return Err(invalid());
    }
    let state = r.get::<&str, _>("state");
    let old: i64 = r.get("stt_version");
    let v = version.unwrap_or(old);
    let next = match (state, d.action.as_str()) {
        ("review", "approve") => "approved",
        ("review", "missing" | "repeat") => d.action.as_str(),
        ("unavailable" | "reserved", "retry") if version.is_some() => "pending",
        _ => return Err(invalid()),
    };
    if r.get::<Option<&str>, _>("check_source").is_some()
        && next == "approved"
        && r.get::<Option<&str>, _>("listened_digest") != Some(&d.digest)
    {
        return Err(invalid());
    }
    let rejected = matches!(next, "missing" | "repeat");
    if !rejected {
        if let Some(reason) = invalid_snapshot(&mut tx, &id).await.map_err(internal)? {
            invalidate(&mut tx, &id, reason).await.map_err(internal)?;
            tx.commit().await.map_err(internal)?;
            return Err(invalid());
        }
    }
    if next == "pending" {
        grant(&mut tx, v).await?;
        // No ordinary queue transition can release a review. A retry at a
        // new recipient starts at zero, with explicit fresh consent.
        if v != old {
            sqlx::query("UPDATE tts_quality SET windows_done=0,matched_units=0,last_anchor=0,last_end=0,anchor_run=0,trailing_units=0 WHERE job_id=?").bind(&id).execute(&mut *tx).await.map_err(internal)?;
        }
    }
    sqlx::query("UPDATE tts_quality SET state=?,preview_path=NULL,stt_version=? WHERE job_id=?")
        .bind(next)
        .bind(if next == "pending" { v } else { old })
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let now = crate::auth::now_ms();
    if rejected {
        sqlx::query("UPDATE tts_jobs SET status='failed',error_code=?,error_message='已确认朗读异常，未发布',finished_at_ms=?,updated_at_ms=? WHERE id=?")
            .bind(if next=="missing"{"QUALITY_MISSING"}else{"QUALITY_REPEAT"}).bind(now).bind(now).bind(&id).execute(&mut *tx).await.map_err(internal)?;
        sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    } else {
        apply_control(&mut tx, &u, &id, "resume").await?;
        sqlx::query("UPDATE tts_jobs SET error_code=NULL,error_message=NULL WHERE id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    let body = json!({"state":next});
    sqlx::query("INSERT INTO idempotency_keys(user_id,key,request_sha256,response_status,response_body,created_at_ms) VALUES(?,?,?,200,?,?)").bind(u).bind(key).bind(format!("{:x}",Sha256::digest(bytes))).bind(body.to_string()).bind(now).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(body))
}
