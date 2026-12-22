//! 账号私有参考声音库。支持上传规范化、带鉴权的范围预览、按需转写和按所有者限定的生成引用。
//! 录音保存在 `reference_voices/<owner>/<id>.wav`，仅由 `file_deletions` 队列回收。
use crate::{
    error::ApiError,
    http::{RequestId, StrictJson, StrictMultipart},
    library::{begin, begin_preview, internal, invalid, missing, precondition, LibraryState},
};
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub const MAX_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
const MIN_DURATION_MS: i64 = 3000;
const MAX_DURATION_MS: i64 = 300_000;
const MAX_TRANSCRIPT_CHARS: usize = 2000;
/// 300 秒、44.1 kHz、16 位单声道 PCM 约占 26.5 MB。规范化文件超过上限视为转换异常，
/// 在 `std::fs::read` 读入内存前拦截。
const MAX_NORMALIZED_BYTES: u64 = 32_000_000;
/// 转码前先拒绝超过此时长的来源文件。最终上限为 300 秒，
/// 探测时放宽到 305 秒以容纳容器舍入误差，并拦截数小时的长录音。
const MAX_PROBE_DURATION_S: f64 = 305.0;
/// FFmpeg 最多读取 301 秒、写入 30 MB，防止高度压缩的输入在时长校验前膨胀为数百兆字节的 WAV。
const FFMPEG_DURATION_CAP: &str = "301";
const FFMPEG_SIZE_CAP: &str = "30000000";
/// 两个媒体解析器都直接处理上传内容。沿用 `stt::openai` 的协议白名单，阻止网络和特殊协议，
/// 防止伪装的 `#EXTM3U` 或 `ffconcat` 文件访问容器外资源。
const PROTOCOL_WHITELIST: &str = "file,pipe";
const LANGUAGES: [&str; 5] = ["zh", "yue", "en", "ja", "ko"];

pub(crate) fn routes(state: LibraryState) -> Router {
    Router::new()
        .route("/api/v1/reference-voices", get(list).post(upload))
        .route(
            "/api/v1/reference-voices/transcribe-availability",
            get(transcribe_availability),
        )
        .route(
            "/api/v1/reference-voices/{id}",
            get(read).patch(update).delete(delete),
        )
        .route(
            "/api/v1/reference-voices/{id}/audio",
            get(audio).head(audio),
        )
        .route("/api/v1/reference-voices/{id}/transcribe", post(transcribe))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES + 64 * 1024))
        .with_state(state)
}

fn fail(status: StatusCode, code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(status, code, message, RequestId)
}
fn unavailable() -> ApiError {
    fail(
        StatusCode::SERVICE_UNAVAILABLE,
        "STT_UNAVAILABLE",
        "语音识别暂不可用，可先手动输入参考文本",
    )
}
fn audio_invalid() -> ApiError {
    fail(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERENCE_AUDIO_INVALID",
        "无法识别这个音频文件，请上传有效的 WAV、MP3、M4A 或 FLAC 音频",
    )
}
fn too_large() -> ApiError {
    fail(
        StatusCode::PAYLOAD_TOO_LARGE,
        "REFERENCE_AUDIO_TOO_LARGE",
        "参考语音不能超过 50 MB",
    )
}
fn name_taken() -> ApiError {
    fail(
        StatusCode::CONFLICT,
        "REFERENCE_VOICE_NAME_TAKEN",
        "这个参考声音名称已经存在",
    )
}

fn language_ok(value: &str) -> Result<(), ApiError> {
    if !LANGUAGES.contains(&value) {
        return Err(invalid());
    }
    Ok(())
}
fn transcript_text(value: &str) -> Result<String, ApiError> {
    if value.chars().count() > MAX_TRANSCRIPT_CHARS || value.contains('\0') {
        return Err(invalid());
    }
    Ok(value.to_owned())
}
fn name_text(value: &str) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 40 || trimmed.contains('\0') {
        return Err(invalid());
    }
    Ok(trimmed.to_owned())
}

async fn owned(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
) -> Result<sqlx::sqlite::SqliteRow, ApiError> {
    sqlx::query("SELECT * FROM reference_voices WHERE id=? AND owner_id=?")
        .bind(id)
        .bind(user)
        .fetch_optional(c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}

fn view(row: &sqlx::sqlite::SqliteRow, default_book_count: i64) -> Value {
    let id: &str = row.get("id");
    let transcript: &str = row.get("transcript");
    let duration_ms: i64 = row.get("duration_ms");
    json!({
        "id": id,
        "name": row.get::<&str, _>("name"),
        "language": row.get::<&str, _>("language"),
        "duration_ms": duration_ms,
        "byte_size": row.get::<i64, _>("byte_size"),
        "transcript": transcript,
        "has_transcript": !transcript.trim().is_empty(),
        "minimax_eligible": duration_ms >= 10_000,
        "default_book_count": default_book_count,
        "version": row.get::<i64, _>("version"),
        "audio_url": format!("/api/v1/reference-voices/{id}/audio"),
    })
}
async fn default_book_count(c: &mut SqliteConnection, id: &str) -> Result<i64, ApiError> {
    sqlx::query_scalar("SELECT count(*) FROM book_tts_defaults WHERE reference_voice_id=?")
        .bind(id)
        .fetch_one(c)
        .await
        .map_err(internal)
}

async fn list(State(s): State<LibraryState>, h: HeaderMap) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let rows = sqlx::query(
        "SELECT * FROM reference_voices WHERE owner_id=? ORDER BY updated_at_ms DESC,id",
    )
    .bind(&u)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: &str = row.get("id");
        items.push(view(row, default_book_count(&mut tx, id).await?));
    }
    Ok(Json(json!({"items":items})))
}

async fn read(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Response, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let row = owned(&mut tx, &u, &id).await?;
    let value = view(&row, default_book_count(&mut tx, row.get("id")).await?);
    let version = row.get::<i64, _>("version");
    tx.commit().await.map_err(internal)?;
    Ok(crate::library::response(StatusCode::OK, value, version))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default, deserialize_with = "non_null")]
    name: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    language: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    transcript: Option<String>,
}

async fn update(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Edit>,
) -> Result<Response, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    let row = owned(&mut tx, &u, &id).await?;
    precondition(&h, row.get::<i64, _>("version"))?;
    let name = match &input.name {
        Some(v) => Some(name_text(v)?),
        None => None,
    };
    if let Some(v) = &input.language {
        language_ok(v)?;
    }
    let transcript = match &input.transcript {
        Some(v) => Some(transcript_text(v)?),
        None => None,
    };
    if name.is_none() && input.language.is_none() && transcript.is_none() {
        return Err(invalid());
    }
    let next_name = name.unwrap_or_else(|| row.get::<&str, _>("name").to_owned());
    let next_language = input
        .language
        .unwrap_or_else(|| row.get::<&str, _>("language").to_owned());
    let next_transcript = transcript.unwrap_or_else(|| row.get::<&str, _>("transcript").to_owned());
    let duplicated: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM reference_voices WHERE owner_id=? AND lower(name)=lower(?) AND id<>?)",
    )
    .bind(&u)
    .bind(&next_name)
    .bind(&id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if duplicated {
        return Err(name_taken());
    }
    sqlx::query("UPDATE reference_voices SET name=?,language=?,transcript=?,version=version+1,updated_at_ms=? WHERE id=? AND owner_id=?")
        .bind(&next_name)
        .bind(&next_language)
        .bind(&next_transcript)
        .bind(crate::auth::now_ms())
        .bind(&id)
        .bind(&u)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let row = owned(&mut tx, &u, &id).await?;
    let value = view(&row, default_book_count(&mut tx, row.get("id")).await?);
    let version = row.get::<i64, _>("version");
    tx.commit().await.map_err(internal)?;
    Ok(crate::library::response(StatusCode::OK, value, version))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteQuery {
    #[serde(default)]
    force: Option<bool>,
}

async fn delete(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    query: Result<axum::extract::Query<DeleteQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, ApiError> {
    let axum::extract::Query(query) = query.map_err(|_| invalid())?;
    let (mut tx, u) = begin(&s, &h, true).await?;
    owned(&mut tx, &u, &id).await?;
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tts_jobs WHERE reference_voice_id=? AND status IN ('queued','running','paused','retry_wait')",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if active > 0 && query.force != Some(true) {
        return Err(fail(
            StatusCode::CONFLICT,
            "REFERENCE_VOICE_IN_USE",
            "仍有生成任务在使用这个参考声音，确认后可强制删除并解除关联",
        )
        .with_affected_jobs(active));
    }
    // The delete trigger queues the WAV for exclusive delayed reclamation.
    sqlx::query("DELETE FROM reference_voices WHERE id=? AND owner_id=?")
        .bind(&id)
        .bind(&u)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn multipart_error(error: axum::extract::multipart::MultipartError) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        too_large()
    } else {
        fail(
            StatusCode::BAD_REQUEST,
            "INVALID_MULTIPART",
            "参考语音上传格式无效",
        )
    }
}

async fn text_field(field: axum::extract::multipart::Field<'_>) -> Result<String, ApiError> {
    let mut value = String::new();
    let mut field = field;
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        if value.len() + chunk.len() > 16 * 1024 {
            return Err(invalid());
        }
        value.push_str(&String::from_utf8_lossy(&chunk));
    }
    Ok(value)
}

async fn upload(
    State(s): State<LibraryState>,
    headers: HeaderMap,
    StrictMultipart(multipart): StrictMultipart,
) -> Result<Response, ApiError> {
    // Authenticate and verify CSRF before any media bytes are decoded.
    let (_, u) = begin_preview(&s, &headers).await?;
    let mut name = None;
    let mut language = None;
    let mut transcript = None;
    let mut raw: Option<(crate::files::Stage, PathBuf)> = None;
    let mut multipart = multipart;
    while let Some(mut field) = multipart.next_field().await.map_err(multipart_error)? {
        match field.name() {
            Some("file") => {
                if raw.is_some() {
                    return Err(invalid());
                }
                let (stage, file) = s.files.stage_file().map_err(internal)?;
                let path = stage.path.clone();
                let mut sink = tokio::fs::File::from_std(file);
                let mut total = 0usize;
                while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                    total += chunk.len();
                    if total > MAX_UPLOAD_BYTES {
                        return Err(too_large());
                    }
                    sink.write_all(&chunk).await.map_err(internal)?;
                }
                sink.sync_all().await.map_err(internal)?;
                drop(sink);
                raw = Some((stage, path));
            }
            Some("name") => name = Some(text_field(field).await?),
            Some("language") => language = Some(text_field(field).await?),
            Some("transcript") => transcript = Some(text_field(field).await?),
            _ => return Err(invalid()),
        }
    }
    let (raw_stage, raw_path) = raw.ok_or_else(invalid)?;
    let name = name_text(&name.ok_or_else(invalid)?)?;
    let language = language.ok_or_else(invalid)?;
    language_ok(&language)?;
    let transcript = transcript_text(&transcript.unwrap_or_default())?;
    let (normalized_stage, normalized) = normalize(&s, &raw_path).await?;
    // Bound the read: the transcoder caps output well below this, so a larger
    // file means something unexpected, and reading it first would spend the
    // memory before the duration gate can reject it.
    let normalized_size = std::fs::metadata(&normalized)
        .map(|m| m.len())
        .map_err(internal)?;
    if normalized_size > MAX_NORMALIZED_BYTES {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_AUDIO_TOO_LONG",
            "参考语音太长，请上传不超过 5 分钟的音频",
        ));
    }
    let bytes = std::fs::read(&normalized).map_err(internal)?;
    let duration_ms = wav_duration_ms(&bytes).ok_or_else(audio_invalid)?;
    if duration_ms < MIN_DURATION_MS {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_AUDIO_TOO_SHORT",
            "参考语音太短，请上传至少 3 秒的音频",
        ));
    }
    if duration_ms > MAX_DURATION_MS {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_AUDIO_TOO_LONG",
            "参考语音太长，请上传不超过 5 分钟的音频",
        ));
    }
    drop(raw_stage);
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let id = uuid::Uuid::new_v4().to_string();
    let rel = format!("reference_voices/{u}/{id}.wav");
    // A plain 409 before any reservation is committed; the writer
    // transaction below re-checks under the lock so concurrent duplicates
    // still lose exactly one, and a lost race leaves its reservation to the
    // reclaimer like every other failed publication.
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM reference_voices WHERE owner_id=? AND lower(name)=lower(?))",
    )
    .bind(&u)
    .bind(&name)
    .fetch_one(&s.auth.pool)
    .await
    .map_err(internal)?;
    if taken {
        return Err(name_taken());
    }
    // Commit a deletion reservation before publishing, exactly like covers:
    // a crash between rename and row insert leaves the worker the cleanup.
    let queued: i64 = sqlx::query_scalar(
        "INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(?,?) RETURNING id",
    )
    .bind(&rel)
    .bind(crate::auth::now_ms())
    .fetch_one(&s.auth.pool)
    .await
    .map_err(internal)?;
    let (mut tx, user) = begin(&s, &headers, true).await?;
    let reserved: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM file_deletions WHERE id=? AND rel_path=?)")
            .bind(queued)
            .bind(&rel)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !reserved {
        return Err(fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "REFERENCE_VOICE_UNAVAILABLE",
            "参考语音存储暂不可用，请重试上传",
        ));
    }
    let duplicated: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM reference_voices WHERE owner_id=? AND lower(name)=lower(?))",
    )
    .bind(&user)
    .bind(&name)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if duplicated {
        return Err(name_taken());
    }
    s.files.publish(&normalized_stage, &rel).map_err(internal)?;
    let now = crate::auth::now_ms();
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,language,file_path,byte_size,file_sha256,duration_ms,transcript,version,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?,1,?,?)")
        .bind(&id)
        .bind(&user)
        .bind(&name)
        .bind(&language)
        .bind(&rel)
        .bind(bytes.len() as i64)
        .bind(&digest)
        .bind(duration_ms)
        .bind(&transcript)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM file_deletions WHERE id=? AND rel_path=?")
        .bind(queued)
        .bind(&rel)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let row = owned(&mut tx, &user, &id).await?;
    let value = view(&row, 0);
    tx.commit().await.map_err(internal)?;
    Ok(crate::library::response(StatusCode::CREATED, value, 1))
}

/// 探测上传媒体并转换为 16 位单声道 PCM WAV。通常用 24 kHz，
/// 原采样率达到 44.1 kHz 时用 44.1 kHz。返回的暂存对象须保留到发布完成，
/// 失败统一返回音频无效的 422 错误。
async fn normalize(
    s: &LibraryState,
    raw: &std::path::Path,
) -> Result<(crate::files::Stage, PathBuf), ApiError> {
    let mut probe_command = tokio::process::Command::new("ffprobe");
    probe_command
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            PROTOCOL_WHITELIST,
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=sample_rate",
            "-of",
            "csv=p=0",
        ])
        .arg(raw)
        .stderr(std::process::Stdio::null());
    probe_command.kill_on_drop(true);
    let probe = bounded_probe(&mut probe_command).await?;
    if !probe.status.success() {
        return Err(audio_invalid());
    }
    let source_rate: u32 = String::from_utf8_lossy(&probe.stdout)
        .trim()
        .parse()
        .map_err(|_| audio_invalid())?;
    let rate = if source_rate >= 44_100 {
        44_100
    } else {
        24_000
    };
    // Duration gate before transcoding: container-reported durations beyond
    // the hard limit plus rounding margin are rejected outright.
    let mut duration_command = tokio::process::Command::new("ffprobe");
    duration_command
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            PROTOCOL_WHITELIST,
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(raw)
        .stderr(std::process::Stdio::null());
    duration_command.kill_on_drop(true);
    let duration = bounded_probe(&mut duration_command).await?;
    if !duration.status.success() {
        return Err(audio_invalid());
    }
    let seconds: f64 = String::from_utf8_lossy(&duration.stdout)
        .trim()
        .parse()
        .map_err(|_| audio_invalid())?;
    if seconds > MAX_PROBE_DURATION_S {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_AUDIO_TOO_LONG",
            "参考语音太长，请上传不超过 5 分钟的音频",
        ));
    }
    let (stage, file) = s.files.stage_file().map_err(internal)?;
    let path = stage.path.clone();
    // ffmpeg rewrites the reserved staging path; the Stage guard reclaims it
    // if conversion fails before publication.
    drop(file);
    let conversion = tokio::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            PROTOCOL_WHITELIST,
            "-xerror",
            "-i",
        ])
        .arg(raw)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "1",
            "-ar",
            &rate.to_string(),
            "-c:a",
            "pcm_s16le",
            "-t",
            FFMPEG_DURATION_CAP,
            "-fs",
            FFMPEG_SIZE_CAP,
            "-f",
            "wav",
            "-y",
        ])
        .arg(&path)
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(std::time::Duration::from_secs(300), conversion)
        .await
        .map_err(|_| audio_invalid())?
        .map_err(|_| audio_invalid())?;
    let written = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if !output.status.success() || written == 0 {
        return Err(audio_invalid());
    }
    Ok((stage, path))
}

/// 限制每次 ffprobe 的运行时间，避免探测停滞或异常输入长期占用上传请求。
async fn bounded_probe(
    command: &mut tokio::process::Command,
) -> Result<std::process::Output, ApiError> {
    tokio::time::timeout(std::time::Duration::from_secs(15), command.output())
        .await
        .map_err(|_| audio_invalid())?
        .map_err(|_| audio_invalid())
}

async fn audio(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    method: Method,
) -> Result<Response, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let row = owned(&mut tx, &u, &id).await?;
    let path = row.get::<&str, _>("file_path").to_owned();
    // Authenticate against the owning record before opening private media.
    let file = tokio::fs::File::open(s.files.resolve(&path).map_err(internal)?)
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing()
            } else {
                internal(e)
            }
        })?;
    tx.commit().await.map_err(internal)?;
    crate::audio::serve::opened_wav(file, &id, h, method).await
}

/// 单段转写接口。正式环境调用外部兼容 OpenAI 的识别服务，测试时注入结果固定的替身。
pub(crate) trait SingleShotStt {
    fn shot<'a>(
        &'a self,
        wav: Vec<u8>,
        language: &'a str,
        duration: f64,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::audio::speech::SpeechResult> + Send + 'a>,
    >;
    fn latency_ms(&self) -> Option<i64>;
}
impl SingleShotStt for crate::stt::OpenAiCompatibleTimestamper {
    fn shot<'a>(
        &'a self,
        wav: Vec<u8>,
        language: &'a str,
        duration: f64,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::audio::speech::SpeechResult> + Send + 'a>,
    > {
        Box::pin(async move { self.request(wav, language, duration).await })
    }
    fn latency_ms(&self) -> Option<i64> {
        use crate::audio::speech::SpeechTimestamper;
        self.observation().map(|o| o.latency_ms)
    }
}

/// 用一个布尔值向编辑界面说明当前能否尝试转写，判断条件与 `transcribe` 一致。
/// 用于控制“自动转写”按钮和提示文字，不暴露密钥或健康详情。
async fn transcribe_availability(
    State(s): State<LibraryState>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, _) = begin(&s, &h, false).await?;
    let config = crate::stt::Config::load(&mut tx).await.map_err(internal)?;
    Ok(Json(
        json!({"available": crate::stt::transcribe_available(&config.view)}),
    ))
}

/// 调用外部语音识别服务逐字转写单段录音。只返回草稿，不修改数据库。
async fn transcribe(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin_preview(&s, &h).await?;
    let row = owned(&mut tx, &u, &id).await?;
    let config = crate::stt::Config::load(&mut tx).await.map_err(internal)?;
    let path = row.get::<&str, _>("file_path").to_owned();
    let language = row.get::<&str, _>("language").to_owned();
    let duration_ms: i64 = row.get("duration_ms");
    tx.commit().await.map_err(internal)?;
    // Only a disabled configuration, an empty endpoint or a pinned auth
    // failure short-circuits; `offline`/`unknown` health still gets one live,
    // timeout-bounded request so a recovered STT node self-heals.
    if !crate::stt::transcribe_available(&config.view) {
        return Err(unavailable());
    }
    // STT uploads follow the alignment-flow convention: a 16 kHz mono
    // preparation of the stored normalized WAV, never the storage format.
    let stored =
        std::fs::File::open(s.files.resolve(&path).map_err(internal)?).map_err(|_| missing())?;
    let prepared = crate::stt::wav(stored, 0., duration_ms as f64 / 1000.)
        .await
        .map_err(|_| unavailable())?;
    let engine = crate::stt::OpenAiCompatibleTimestamper::new(config);
    let version = engine.config.view.version;
    let result = transcribe_draft(&engine, prepared, &language, duration_ms).await?;
    // A successful live transcription is a success observation: it heals a
    // cached `offline` health bit and refreshes the latency exactly like the
    // alignment flow, without touching the voice row itself. A concurrent
    // settings edit (version mismatch) simply skips the observation.
    let observation =
        <crate::stt::OpenAiCompatibleTimestamper as crate::audio::speech::SpeechTimestamper>::observation(&engine);
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::stt::observe(
        &mut tx,
        version,
        observation
            .map(|o| o.started_at_ms)
            .unwrap_or_else(crate::auth::now_ms),
        "ok",
        observation.map(|o| o.latency_ms).unwrap_or(0).max(0),
        false,
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(result)
}

async fn transcribe_draft(
    engine: &impl SingleShotStt,
    wav: Vec<u8>,
    language: &str,
    duration_ms: i64,
) -> Result<Json<Value>, ApiError> {
    let tokens = engine
        .shot(wav, language, duration_ms as f64 / 1000.)
        .await
        .map_err(|e| {
            if e == "stt key unavailable" {
                fail(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "KEYRING_UNAVAILABLE",
                    "密钥存储暂时不可用",
                )
            } else {
                unavailable()
            }
        })?;
    let latency_ms = engine.latency_ms().unwrap_or(0).max(0);
    let transcript: String = tokens_text(&tokens)
        .chars()
        .take(MAX_TRANSCRIPT_CHARS)
        .collect();
    Ok(Json(
        json!({"transcript":transcript,"latency_ms":latency_ms}),
    ))
}

/// 将识别结果合成一个纯文本段落。拉丁词之间保留空格，中日韩文字直接拼接。
fn tokens_text(tokens: &[crate::audio::align::RecToken]) -> String {
    let mut out = String::new();
    for token in tokens {
        let text = token.text.trim();
        if text.is_empty() {
            continue;
        }
        let separated = out
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric())
            && text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if separated {
            out.push(' ');
        }
        out.push_str(text);
    }
    out.trim().to_owned()
}

/// 根据 RIFF WAVE 中 `fmt ` 的字节率和 `data` 块大小计算整数毫秒时长，不依赖媒体解析器。
/// 奇数长度的块按 RIFF 规格补齐。
fn wav_duration_ms(bytes: &[u8]) -> Option<i64> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate = 0u32;
    let mut data: Option<usize> = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let kind = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
        let body = offset + 8;
        if kind == b"fmt " && size >= 12 && body + 12 <= bytes.len() {
            // fmt body: format(2) channels(2) sample_rate(4) byte_rate(4)...
            byte_rate = u32::from_le_bytes(bytes[body + 8..body + 12].try_into().ok()?);
        } else if kind == b"data" {
            data = Some(size.min(bytes.len().saturating_sub(body)));
            break;
        }
        offset = body.saturating_add(size).saturating_add(size % 2);
    }
    let data = data?;
    if byte_rate == 0 {
        return None;
    }
    Some((((data as i64) * 1000) + (byte_rate as i64 / 2)) / byte_rate as i64)
}

pub(crate) fn reference_missing() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "REFERENCE_VOICE_NOT_FOUND",
        "找不到参考声音，请重新选择本人的录音。",
        RequestId,
    )
}

/// 生成请求引用的声音必须在所属账号的私有库中，否则统一返回 404。返回已保存的名称和时长，
/// 供调用方校验服务商的克隆长度限制，无需再次查询。
pub(crate) async fn require_reference(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
) -> Result<(String, i64), ApiError> {
    sqlx::query("SELECT name,duration_ms FROM reference_voices WHERE id=? AND owner_id=?")
        .bind(id)
        .bind(user)
        .fetch_optional(c)
        .await
        .map_err(internal)?
        .map(|row| (row.get("name"), row.get("duration_ms")))
        .ok_or_else(reference_missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(rate: u32, samples: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + samples * 2) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&((samples * 2) as u32).to_le_bytes());
        out.extend_from_slice(&vec![0u8; samples * 2]);
        out
    }

    #[test]
    fn reference_voice_languages_include_yue_but_not_arbitrary_codes() {
        // `yue` stays a selectable reference-voice language
        // (it travels as-is to the PC host) even though the shared VoiceStudio
        // generation options deliberately exclude it.
        for code in ["zh", "yue", "en", "ja", "ko"] {
            assert!(language_ok(code).is_ok(), "{code}");
        }
        assert!(language_ok("de").is_err());
        assert!(language_ok("").is_err());
    }

    #[test]
    fn durations_round_to_whole_milliseconds() {
        assert_eq!(wav_duration_ms(&wav(24000, 24000 * 3)), Some(3000));
        assert_eq!(wav_duration_ms(&wav(44100, 44100 * 300)), Some(300_000));
        assert_eq!(wav_duration_ms(&wav(24000, 12000)), Some(500));
        assert_eq!(wav_duration_ms(b"not a wav at all!!"), None);
        assert_eq!(wav_duration_ms(&[]), None);
    }

    #[test]
    fn latin_tokens_keep_spaces_and_cjk_does_not() {
        let token = |text: &str| crate::audio::align::RecToken {
            text: text.into(),
            start: 0.,
            end: 1.,
        };
        assert_eq!(tokens_text(&[token("你好"), token("世界")]), "你好世界");
        assert_eq!(
            tokens_text(&[token("hello"), token("world")]),
            "hello world"
        );
        assert_eq!(tokens_text(&[token("  "), token("")]), "");
    }

    struct FakeEngine {
        result: crate::audio::speech::SpeechResult,
        latency: Option<i64>,
    }
    impl SingleShotStt for FakeEngine {
        fn shot<'a>(
            &'a self,
            _wav: Vec<u8>,
            _language: &'a str,
            _duration: f64,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = crate::audio::speech::SpeechResult> + Send + 'a>,
        > {
            Box::pin(async move { self.result.clone() })
        }
        fn latency_ms(&self) -> Option<i64> {
            self.latency
        }
    }

    fn token(text: &str) -> crate::audio::align::RecToken {
        crate::audio::align::RecToken {
            text: text.into(),
            start: 0.,
            end: 1.,
        }
    }

    #[tokio::test]
    async fn transcribe_draft_joins_tokens_and_reports_latency() {
        let engine = FakeEngine {
            result: Ok(vec![
                token("北京"),
                token("今天"),
                token("hello"),
                token("world"),
            ]),
            latency: Some(42),
        };
        let draft = transcribe_draft(&engine, vec![0], "zh", 3500)
            .await
            .unwrap()
            .0;
        assert_eq!(draft["transcript"], "北京今天hello world");
        assert_eq!(draft["latency_ms"], 42);
    }

    #[tokio::test]
    async fn transcribe_draft_truncates_to_the_stored_limit() {
        let long = "字".repeat(2500);
        let engine = FakeEngine {
            result: Ok(vec![token(&long)]),
            latency: None,
        };
        let draft = transcribe_draft(&engine, vec![0], "zh", 3500)
            .await
            .unwrap()
            .0;
        assert_eq!(draft["transcript"].as_str().unwrap().chars().count(), 2000);
        assert_eq!(draft["latency_ms"], 0);
    }

    #[tokio::test]
    async fn transcribe_draft_maps_service_failures_to_actionable_503() {
        for (error, code) in [
            ("stt offline", "STT_UNAVAILABLE"),
            ("stt unavailable", "STT_UNAVAILABLE"),
            ("stt auth failed", "STT_UNAVAILABLE"),
            ("stt key unavailable", "KEYRING_UNAVAILABLE"),
        ] {
            let engine = FakeEngine {
                result: Err(error),
                latency: None,
            };
            let failure = transcribe_draft(&engine, vec![0], "zh", 3500)
                .await
                .unwrap_err();
            assert_eq!(failure.code(), code, "{error}");
            assert_eq!(failure.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
    }
}
