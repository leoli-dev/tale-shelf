use crate::{
    http::{ApiError, RequestId, StrictQuery},
    library::{internal, invalid, missing, precondition, LibraryState, Tx},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

pub(crate) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/admin/resources", get(list))
        .route("/api/v1/admin/resources/{kind}/{id}", get(file))
        .route("/api/v1/admin/resources/{kind}/{id}/{action}", post(change))
}

async fn authorized(s: &LibraryState, h: &HeaderMap, write: bool) -> Result<Tx<'static>, ApiError> {
    let mut tx = if write {
        s.auth.origin.check(h, RequestId)?;
        s.auth.pool.begin_with("BEGIN IMMEDIATE").await
    } else {
        s.auth.pool.begin().await
    }
    .map_err(internal)?;
    super::users::require_admin_in(&mut tx, h, RequestId, write).await?;
    Ok(tx)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    kind: String,
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: u32,
}

async fn list(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictQuery(f): StrictQuery<Filter>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = authorized(&s, &h, false).await?;
    if f.q.chars().count() > 200 {
        return Err(invalid());
    }
    // Only project public display metadata. Never serialize provider options, storage paths or text bodies.
    let source = match f.kind.as_str(){
        "audio" => "
            SELECT a.id,u.username owner,b.title book,c.title||' / '||s.title title,
            a.model_display_name||' · '||a.voice_display_name||' · 正文 v'||r.number detail,
            a.duration_ms duration,a.created_at_ms created,CASE WHEN EXISTS(SELECT 1 FROM rendition_alignments WHERE rendition_id=a.id AND status='failed') THEN 'alignment_failed' ELSE 'ready' END state,NULL version,NULL book_id,NULL digest,NULL file_index
            FROM audio_renditions a JOIN books b ON b.id=a.book_id JOIN users u ON u.id=b.owner_id
            JOIN sections s ON s.id=a.section_id JOIN chapters c ON c.id=s.chapter_id JOIN section_revisions r ON r.id=a.section_revision_id",
        "demo" => "
            SELECT d.id,coalesce(u.username,'系统') owner,'' book,CASE d.preset_preview WHEN 1 THEN '预设试听' ELSE '声音试听' END title,
            d.model_key||' · '||d.sample_lang detail,d.duration_ms duration,d.updated_at_ms created,'ready' state,NULL version,NULL book_id,NULL digest,NULL file_index
            FROM tts_demo_clips d LEFT JOIN tts_jobs j ON j.id=d.job_id LEFT JOIN users u ON u.id=j.owner_id WHERE d.status='ready' AND d.file_path IS NOT NULL",
        "voice" => "
            SELECT v.id,u.username owner,'' book,v.name title,v.language detail,v.duration_ms duration,v.created_at_ms created,'ready' state,v.version,NULL book_id,NULL digest,NULL file_index
            FROM reference_voices v JOIN users u ON u.id=v.owner_id",
        "text" => "
            SELECT r.id,u.username owner,b.title book,c.title||' / '||s.title title,
            coalesce(r.source_name||' · ','')||'v'||r.number||CASE WHEN s.current_revision_id=r.id THEN '（当前）' ELSE '' END||' · '||r.char_count||' 字' detail,
            NULL duration,r.created_at_ms created,CASE WHEN b.trashed_at_ms IS NULL THEN 'active' ELSE 'trash' END state,b.version,b.id book_id,NULL digest,NULL file_index
            FROM section_revisions r JOIN sections s ON s.id=r.section_id JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id JOIN users u ON u.id=b.owner_id",
        "upload" => "
            SELECT i.id,u.username owner,coalesce(i.book_title,b.title,'') book,f.title title,
            f.rel_path||' · '||f.byte_size||' 字节 · 共 '||i.file_count||' 个文件' detail,
            NULL duration,i.created_at_ms created,f.status state,i.updated_at_ms version,NULL book_id,NULL digest,f.idx file_index
            FROM imports i JOIN users u ON u.id=i.owner_id JOIN import_files f ON f.import_id=i.id LEFT JOIN books b ON b.id=i.target_book_id WHERE i.status='uploading'",
        "job" => "
            SELECT j.id,u.username owner,coalesce(b.title,'') book,coalesce(s.title,'试听生成') title,
            CASE WHEN p.kind='factory' THEN
              j.model_key||' · 第 '||coalesce(fa.attempt_no,1)||' 轮 · '||
              CASE coalesce(fa.remote_phase,fa.phase)
                WHEN 'pending' THEN '等待上传'
                WHEN 'uncertain' THEN '上传待确认'
                WHEN 'resend' THEN '等待确认上传'
                WHEN 'poll' THEN '查询来源'
                WHEN 'queued' THEN '来源排队中'
                WHEN 'waiting_gpu' THEN '等待 GPU'
                WHEN 'recovering' THEN '恢复任务'
                WHEN 'loading' THEN '加载模型'
                WHEN 'synthesis_qa' THEN '合成与质检'
                WHEN 'repairing' THEN '补录中'
                WHEN 'encoding' THEN '编码成品'
                WHEN 'ready' THEN '成品待入库'
                WHEN 'reusable' THEN '失败可复用'
                WHEN 'rejected' THEN '上传被拒'
                WHEN 'retired' THEN '已失效'
                WHEN 'conflict' THEN '任务冲突'
                WHEN 'failed' THEN '质检未通过'
                ELSE coalesce(fa.remote_phase,fa.phase,'等待上传')
              END||' · '||coalesce(fa.percent,0)||'%'
            ELSE j.model_key||' · '||j.chunks_done||' / '||j.chunks_total||' 块' END detail,NULL duration,j.created_at_ms created,
            j.error_code,CASE
              WHEN j.control IS NOT NULL THEN j.control
              WHEN j.status='paused' THEN CASE WHEN q.state='review' THEN 'review' ELSE 'paused' END
              WHEN p.kind='factory' THEN CASE coalesce(fa.remote_phase,fa.phase)
                WHEN 'uncertain' THEN 'factory_confirming'
                WHEN 'resend' THEN 'factory_confirming'
                WHEN 'pending' THEN CASE WHEN j.status='running' THEN 'factory_uploading' ELSE 'factory_pending' END
                WHEN 'queued' THEN 'factory_running'
                WHEN 'waiting_gpu' THEN 'factory_running'
                WHEN 'recovering' THEN 'factory_running'
                WHEN 'loading' THEN 'factory_running'
                WHEN 'synthesis_qa' THEN 'factory_running'
                WHEN 'repairing' THEN 'factory_running'
                WHEN 'encoding' THEN 'factory_running'
                WHEN 'poll' THEN 'factory_running'
                WHEN 'ready' THEN CASE WHEN j.status='running' THEN 'factory_publishing' ELSE 'factory_ready' END
                ELSE j.status
              END
              ELSE j.status
            END state,
            NULL version,NULL book_id,CASE WHEN q.state='review' AND j.status='paused' AND q.preview_path IS NOT NULL THEN q.digest END digest,NULL file_index
            FROM tts_jobs j JOIN users u ON u.id=j.owner_id LEFT JOIN books b ON b.id=j.book_id LEFT JOIN sections s ON s.id=j.section_id LEFT JOIN tts_quality q ON q.job_id=j.id
            LEFT JOIN tts_providers p ON p.id=j.provider_id
            LEFT JOIN tts_factory_attempts fa ON fa.job_id=j.id AND fa.current=1
            WHERE j.status IN ('queued','running','paused','retry_wait')",
        _ => return Err(invalid()),
    };
    let sql=format!("SELECT * FROM ({source}) WHERE instr(lower(owner||' '||book||' '||title||' '||detail||' '||id),lower(?))>0 ORDER BY (state='running') DESC,created DESC,id,file_index LIMIT 31 OFFSET ?");
    let rows = sqlx::query(&sql)
        .bind(f.q.trim())
        .bind(i64::from(f.offset))
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
    let items: Vec<_> = rows
        .iter()
        .take(30)
        .map(|r| {
            let state: &str = r.get("state");
            let state = if f.kind == "job"
                && state == "paused"
                && crate::tts::queue::owner_confirmation_required(r.get("error_code"))
            {
                "owner_action"
            } else {
                state
            };
            json!({
                "file_index": r.get::<Option<i64>, _>("file_index"),
                "id": r.get::<String, _>("id"),
                "owner": r.get::<String, _>("owner"),
                "book": r.get::<String, _>("book"),
                "title": r.get::<String, _>("title"),
                "detail": r.get::<String, _>("detail"),
                "state": state,
                "duration": r.get::<Option<i64>, _>("duration"),
                "created": r.get::<i64, _>("created"),
                "version": r.get::<Option<i64>, _>("version"),
                "book_id": r.get::<Option<String>, _>("book_id"),
                "digest": r.get::<Option<String>, _>("digest")
            })
        })
        .collect();
    Ok(Json(json!({"items":items,"more":rows.len()>30})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Download {
    index: Option<u32>,
    digest: Option<String>,
}

async fn file(
    State(s): State<LibraryState>,
    Path((kind, id)): Path<(String, String)>,
    h: HeaderMap,
    method: Method,
    StrictQuery(query): StrictQuery<Download>,
) -> Result<Response, ApiError> {
    let mut tx = authorized(&s, &h, false).await?;
    if kind == "upload" {
        let body:String=sqlx::query_scalar("SELECT f.text FROM import_files f JOIN imports i ON i.id=f.import_id WHERE i.id=? AND i.status='uploading' AND f.idx=? AND f.status='ready' AND f.text IS NOT NULL")
            .bind(id).bind(i64::from(query.index.ok_or_else(invalid)?)).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
        return Ok(body.into_response());
    }
    if kind == "text" {
        let body: String = sqlx::query_scalar("SELECT text FROM section_revisions WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
        return Ok(body.into_response());
    }
    let sql = match kind.as_str(){
        "audio" => "SELECT file_path FROM audio_renditions WHERE id=?",
        "demo" => "SELECT file_path FROM tts_demo_clips WHERE id=? AND status='ready' AND file_path IS NOT NULL",
        "voice" => "SELECT file_path FROM reference_voices WHERE id=?",
        "review" =>  {
            let owner=job_owner(&mut tx,&id).await?;
            let digest=query.digest.ok_or_else(invalid)?;
            return crate::tts::queue::quality::serve_review(s,tx,owner,id,digest,h,method,false).await
        }
        _ => return Err(missing()),
    };
    let path: String = sqlx::query_scalar(sql)
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(s.files.resolve(&path).map_err(internal)?)
        .await
        .map_err(|_| missing())?;
    tx.commit().await.map_err(internal)?;
    crate::audio::serve::opened_as(
        file,
        &id,
        h,
        method,
        if kind == "voice" {
            "audio/wav"
        } else {
            "audio/mpeg"
        },
        "private, no-store",
    )
    .await
}

async fn job_owner(tx: &mut Tx<'_>, id: &str) -> Result<String, ApiError> {
    sqlx::query_scalar("SELECT owner_id FROM tts_jobs WHERE id=? AND status IN ('queued','running','paused','retry_wait')").bind(id).fetch_optional(&mut **tx).await.map_err(internal)?.ok_or_else(missing)
}

async fn change(
    State(s): State<LibraryState>,
    Path((kind, id, action)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let mut tx = authorized(&s, &h, true).await?;
    match (kind.as_str(), action.as_str()) {
        ("job", "pause" | "resume" | "cancel") => {
            let owner = job_owner(&mut tx, &id).await?;
            crate::tts::queue::control_job(
                &mut tx,
                &owner,
                &id,
                &action,
                crate::tts::queue::ControlSource::Admin,
            )
            .await?;
        }
        ("book", "trash" | "restore") => {
            let row = sqlx::query("SELECT version,trashed_at_ms FROM books WHERE id=?")
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
            precondition(&h, row.get("version"))?;
            let trash = action == "trash";
            if row.get::<Option<i64>, _>("trashed_at_ms").is_some() == trash {
                return Err(invalid());
            }
            sqlx::query("UPDATE books SET trashed_at_ms=?,version=version+1,updated_at_ms=max(updated_at_ms+1,?) WHERE id=?").bind(trash.then(crate::auth::now_ms)).bind(crate::auth::now_ms()).bind(id).execute(&mut *tx).await.map_err(internal)?;
        }
        ("upload", "delete") => {
            let version = sqlx::query_scalar(
                "SELECT updated_at_ms FROM imports WHERE id=? AND status='uploading'",
            )
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
            precondition(&h, version)?;
            sqlx::query("DELETE FROM imports WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        ("audio" | "demo" | "voice", "delete") => {
            let sql = match kind.as_str() {
                "audio" => "DELETE FROM audio_renditions WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM rendition_alignments WHERE rendition_id=?1 AND status='failed')",
                "demo" => "DELETE FROM tts_demo_clips WHERE id=? AND status='ready'",
                _ => {
                    let version =
                        sqlx::query_scalar("SELECT version FROM reference_voices WHERE id=?")
                            .bind(&id)
                            .fetch_optional(&mut *tx)
                            .await
                            .map_err(internal)?
                            .ok_or_else(missing)?;
                    precondition(&h, version)?;
                    "DELETE FROM reference_voices WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM tts_jobs WHERE reference_voice_id=?1 AND status IN ('queued','running','paused','retry_wait'))"
                }
            };
            if sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?
                .rows_affected()
                == 0
            {
                if kind == "voice" {
                    return Err(crate::library::fail(
                        StatusCode::CONFLICT,
                        "REFERENCE_VOICE_IN_USE",
                        "仍有生成任务在使用这个参考声音。",
                    ));
                }
                return Err(missing());
            }
        }
        _ => return Err(invalid()),
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
