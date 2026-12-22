//! 预览不授予执行权限。除重放已提交的结果外，
//! 必须在媒体锁和 SQLite 写锁保护下重新计算完整的签名快照。
use super::*;
use crate::{admin::users::require_admin, auth, library::invalid};
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{os::unix::fs::MetadataExt, sync::LazyLock};
use subtle::ConstantTimeEq;

type Api<T> = std::result::Result<T, ApiError>;
const TTL: i64 = 300_000;
// A restart invalidates outstanding previews but leaves committed receipts usable.
static KEY: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let mut k = [0; 32];
    OsRng.fill_bytes(&mut k);
    k
});

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    preview_token: String,
    reason: String,
    confirm_id: String,
}

struct Impact {
    target: Value,
    fallback: Option<String>,
    repairs: usize,
    candidate: Candidate,
    token: String,
}

fn file_identity(files: &Files, path: &str) -> Api<Value> {
    let mut stamps = Vec::new();
    for suffix in [
        "",
        ".timings.json",
        ".srt",
        ".vtt",
        ".alignment-txn",
        ".alignment-txn/journal.json",
    ] {
        let p = files
            .resolve(&format!("{path}{suffix}"))
            .map_err(internal)?;
        match p.symlink_metadata() {
            Ok(m) => stamps.push(json!([
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec()
            ])),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => stamps.push(Value::Null),
            Err(_) => return Err(stale()),
        }
    }
    Ok(json!(stamps))
}

async fn impact(
    c: &mut sqlx::SqliteConnection,
    files: &Files,
    h: &HeaderMap,
    id: &String,
    issued: i64,
) -> Api<Impact> {
    let session = auth::lookup_in(c, h)
        .await
        .map_err(internal)?
        .ok_or_else(stale)?;
    let candidate = summary(c, files, Some(id))
        .await?
        .1
        .pop()
        .filter(|v| v.status == "failed")
        .ok_or_else(stale)?;
    let r=sqlx::query("SELECT t.text,s.current_revision_id,s.selected_rendition_id,coalesce(a.repair_root,a.id) AS root,
 json_array(a.created_by,a.media_sha256,a.repair_root,a.options_json,a.chunk_map_json,a.synthesis_identity,a.media_check,a.reference_voice_id,a.voice_key,a.model_key,a.provider_id,
 b.trashed_at_ms,r.last_error,r.audio_incomplete,r.latest_failure,r.previous_failure,r.force) AS identity
 FROM audio_renditions a JOIN sections s ON s.id=a.section_id
 JOIN chapters ch ON ch.id=s.chapter_id JOIN books b ON b.id=ch.book_id AND b.id=a.book_id
 JOIN section_revisions t ON t.id=a.section_revision_id AND t.section_id=s.id
 JOIN section_revisions cur ON cur.id=s.current_revision_id AND cur.section_id=s.id
 JOIN rendition_alignments r ON r.rendition_id=a.id WHERE a.id=?")
 .bind(id).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(stale)?;
    // Even stale readiness flags cannot authorize removal of usable words.
    let text: &str = r.get("text");
    if load_generation(files, id, &candidate.path, text, candidate.completed)
        .is_ok_and(|(t, _)| t.granularity == Granularity::Word)
    {
        return Err(stale());
    }
    let target = failures::details(c, &[id]).await?.pop().ok_or_else(stale)?;
    let family=sqlx::query("SELECT json_array(a.id,a.repair_of,a.section_id,a.section_revision_id,a.repair_budget,a.media_sha256,a.media_check) AS identity,
 EXISTS(SELECT 1 FROM tts_jobs j WHERE j.check_source=a.id AND j.status IN ('queued','running','paused','retry_wait')) AS active
 FROM audio_renditions a WHERE coalesce(a.repair_root,a.id)=? OR a.repair_of=? ORDER BY a.id")
 .bind(r.get::<&str,_>("root")).bind(id).fetch_all(&mut *c).await.map_err(internal)?;
    if family.iter().any(|f| f.get::<bool, _>("active")) {
        return Err(stale());
    }
    let members: Vec<&str> = family.iter().map(|f| f.get("identity")).collect();
    // The first two ranked rows cover both the current effective recording
    // and its successor when it is the removal target.
    let ranked=sqlx::query("SELECT a.id,a.file_path,json_array(a.id,a.section_revision_id,a.repair_of,a.created_at_ms,a.file_path,a.byte_size,a.media_sha256) AS identity
 FROM audio_renditions a JOIN sections s ON a.section_id=s.id
 WHERE s.id=? AND (a.id=s.selected_rendition_id OR (a.section_revision_id=s.current_revision_id AND a.repair_of IS NULL))
 ORDER BY (a.id IS s.selected_rendition_id) DESC,a.created_at_ms DESC,a.id DESC LIMIT 2")
 .bind(target["section_id"].as_str()).fetch_all(&mut *c).await.map_err(internal)?;
    let fallback = ranked
        .iter()
        .find(|v| v.get::<&str, _>("id") != id)
        .map(|v| v.get::<String, _>("id"));
    let fallback_files = ranked
        .iter()
        .find(|v| v.get::<&str, _>("id") != id)
        .map(|v| file_identity(files, v.get("file_path")))
        .transpose()?;
    let versions: Vec<&str> = ranked.iter().map(|v| v.get("identity")).collect();
    let snapshot = json!([
        issued,
        session.id,
        target,
        candidate,
        r.get::<&str, _>("identity"),
        r.get::<&str, _>("current_revision_id"),
        r.get::<Option<&str>, _>("selected_rendition_id"),
        Sha256::digest(text).as_slice(),
        file_identity(files, &candidate.path)?,
        members,
        versions,
        fallback_files,
        fallback
    ]);
    let mut mac = Hmac::<Sha256>::new_from_slice(&*KEY).map_err(internal)?;
    mac.update(snapshot.to_string().as_bytes());
    let token = format!("{issued}.{:x}", mac.finalize().into_bytes());
    Ok(Impact {
        target,
        fallback,
        repairs: members.len().saturating_sub(1),
        candidate,
        token,
    })
}

pub(super) async fn preview(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Api<Json<Value>> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let _guard = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut tx, _) = admin(&s, &h, false).await?;
    let v = impact(&mut tx, &s.files, &h, &id, auth::now_ms()).await?;
    Ok(Json(
        json!({"target":v.target,"fallback_id":v.fallback,"repair_count":v.repairs,"preview_token":v.token}),
    ))
}

fn result(id: &str) -> Json<Value> {
    Json(json!({"removed_id":id,"cleanup":"queued"}))
}
fn exactly_one(r: sqlx::sqlite::SqliteQueryResult) -> Api<()> {
    if r.rows_affected() != 1 {
        return Err(ApiError::internal(RequestId));
    }
    Ok(())
}

pub(super) async fn remove(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    uri: axum::http::Uri,
    StrictJson(req): StrictJson<Request>,
) -> Api<Json<Value>> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    if uri.query().is_some() {
        return Err(invalid());
    }
    let mut keys = h.get_all("idempotency-key").iter();
    let key = keys
        .next()
        .and_then(|v| v.to_str().ok())
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 128
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or_else(invalid)?;
    if keys.next().is_some()
        || req.preview_token.len() > 128
        || req.preview_token.is_empty()
        || req.confirm_id.chars().count() != 8
        || !matches!(
            req.reason.as_str(),
            "audio_missing" | "decode_failed" | "audio_incomplete" | "content_mismatch"
        )
    {
        return Err(invalid());
    }
    let key_hash = Sha256::digest(key).to_vec();
    let digest = Sha256::digest(
        json!([
            "POST",
            format!("/admin/alignment/failures/{id}/remove"),
            req
        ])
        .to_string(),
    )
    .to_vec();
    let _guard = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut tx, actor) = admin(&s, &h, true).await?;
    s.auth.origin.check(&h, RequestId)?;
    if let Some(found) = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT request_hash FROM removal_receipts WHERE actor_id=? AND key_hash=?",
    )
    .bind(&actor)
    .bind(&key_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    {
        if found != digest {
            return Err(stale());
        }
        return Ok(result(&id));
    }
    if id.get(..8) != Some(&req.confirm_id) {
        return Err(invalid());
    }
    let issued = req
        .preview_token
        .split_once('.')
        .and_then(|(t, _)| t.parse::<i64>().ok())
        .ok_or_else(stale)?;
    let now = auth::now_ms();
    if !(now - TTL..=now).contains(&issued) {
        return Err(stale());
    }
    let v = impact(&mut tx, &s.files, &h, &id, issued).await?;
    if !bool::from(v.token.as_bytes().ct_eq(req.preview_token.as_bytes())) {
        return Err(stale());
    }
    let event = uuid::Uuid::new_v4().to_string();
    let f = &v.target;
    exactly_one(sqlx::query("INSERT INTO alignment_removals(id,actor_id,owner_id,rendition_id,generation,reason,created_at_ms) VALUES(?,?,?,?,?,?,?)")
 .bind(&event).bind(&actor).bind(f["owner_id"].as_str()).bind(&id).bind(v.candidate.generation).bind(req.reason).bind(now).execute(&mut *tx).await.map_err(internal)?)?;
    let mut insert=sqlx::query("INSERT INTO notifications(id,created_at_ms,generated_at_ms,owner_id,book_id,chapter_id,section_id,book_title,chapter_title,section_title,voice_display_name) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
 .bind(&event).bind(now).bind(f["created_at_ms"].as_i64());
    for k in [
        "owner_id",
        "book_id",
        "chapter_id",
        "section_id",
        "book_title",
        "chapter_title",
        "section_title",
        "voice_display_name",
    ] {
        insert = insert.bind(f[k].as_str());
    }
    exactly_one(insert.execute(&mut *tx).await.map_err(internal)?)?;
    exactly_one(sqlx::query("DELETE FROM audio_renditions WHERE id=? AND repair_of IS NULL AND section_revision_id=? AND file_path=? AND EXISTS(SELECT 1 FROM rendition_alignments WHERE rendition_id=audio_renditions.id AND generation=? AND status='failed')")
 .bind(&id).bind(v.candidate.revision).bind(&v.candidate.path).bind(v.candidate.generation).execute(&mut *tx).await.map_err(internal)?)?;
    let tagged=sqlx::query("UPDATE file_deletions SET removal_id=? WHERE rel_path IN (?2,?2||'.timings.json',?2||'.srt',?2||'.vtt') AND removal_id IS NULL")
 .bind(&event).bind(v.candidate.path).execute(&mut *tx).await.map_err(internal)?;
    if tagged.rows_affected() != 4 {
        return Err(ApiError::internal(RequestId));
    }
    exactly_one(sqlx::query("INSERT INTO removal_receipts(actor_id,key_hash,request_hash,removal_id) VALUES(?,?,?,?)")
 .bind(actor).bind(key_hash).bind(digest).bind(event).execute(&mut *tx).await.map_err(internal)?)?;
    tx.commit().await.map_err(internal)?;
    Ok(result(&id))
}
