//! 共用的固定文本试听。准入检查始终在调用方的写事务中执行。
mod routes;
#[cfg(test)]
mod tests;
use crate::{
    files::Files,
    http::ApiError,
    library::{internal, invalid},
};
pub(crate) use routes::routes;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{sqlite::SqliteRow, Row, SqliteConnection};

pub(crate) const NO_SAMPLE: &str = "所选生成语言暂无试听文本，仍可正常生成章节。";

pub(crate) fn sample(lang: &str) -> &'static str {
    match lang {
        "en" => "Hello, this is a short voice preview. The night grew deep, and the wind beyond the gate carried the smell of the sea.",
        "ja" => "こんにちは、これは音声のプレビューです。夜が更けて、門の外の風は潮の香りを運んでいました。",
        "ko" => "안녕하세요, 이것은 음성 미리 듣기입니다. 밤이 깊어지자 성문 밖의 바람이 바다 냄새를 실어 왔습니다.",
        "yue" => "你好，呢段係語音試聽。夜深咗，城門外面嘅風帶住海水嘅味道。",
        _ => "你好，这是一段语音试听。夜色渐深，城门外的风带着海水的味道，她轻声说：“我们明天就出发。”",
    }
}
fn language_code(value: &str) -> Option<&'static str> {
    let lower = value.trim().to_lowercase().replace('_', "-");
    match lower.as_str() {
        "chinese,yue" | "cantonese" | "yue" | "zh-hk" => Some("yue"),
        "chinese" | "mandarin" | "zh" | "zh-cn" | "zh-tw" => Some("zh"),
        "english" | "en" | "en-us" | "en-gb" => Some("en"),
        "japanese" | "ja" | "ja-jp" => Some("ja"),
        "korean" | "ko" | "ko-kr" => Some("ko"),
        _ => None,
    }
}
pub(crate) fn language(options: &Value, voice: Option<&str>) -> &'static str {
    [
        options.get("language").and_then(Value::as_str),
        options.get("language_boost").and_then(Value::as_str),
        voice,
    ]
    .into_iter()
    .flatten()
    .find_map(language_code)
    .unwrap_or("zh")
}
fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn options_hash(options: &str) -> Result<String, ApiError> {
    let value = serde_json::from_str(options).map_err(internal)?;
    Ok(hash(&super::queue::identity::canonical_options(&value)))
}
pub(crate) async fn identity(
    c: &mut SqliteConnection,
    model: &str,
    voice: &str,
    options: &Value,
) -> Result<(SqliteRow, String, String), ApiError> {
    identity_mode(c, model, voice, options, false).await
}
async fn identity_mode(
    c: &mut SqliteConnection,
    model: &str,
    voice: &str,
    options: &Value,
    present: bool,
) -> Result<(SqliteRow, String, String), ApiError> {
    let (m, options) = if present {
        super::queue::resolve_present(c, model, voice, options).await?
    } else {
        super::queue::resolve_parameters(c, model, voice, options).await?
    };
    let lang:Option<String>=sqlx::query_scalar("SELECT language FROM tts_voices WHERE provider_id=? AND voice_key=? AND present=1 AND (model_key='' OR model_key=?) ORDER BY model_key DESC LIMIT 1")
        .bind(m.get::<&str,_>("provider_id")).bind(voice).bind(m.get::<&str,_>("model_key")).fetch_one(&mut *c).await.map_err(internal)?;
    let values: Value = serde_json::from_str(&options).map_err(internal)?;
    if m.get::<&str, _>("provider_kind") == "voicestudio"
        && values["language"]
            .as_str()
            .and_then(language_code)
            .is_none()
    {
        return Err(crate::library::fail(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            NO_SAMPLE,
        ));
    }
    let lang = language(&values, lang.as_deref());
    Ok((m, options, lang.into()))
}
async fn cached(
    c: &mut SqliteConnection,
    m: &SqliteRow,
    voice: &str,
    options: &str,
    lang: &str,
    files: Option<&Files>,
) -> Result<Option<SqliteRow>, ApiError> {
    // Retain pre-canonical caches, files and in-flight leases without rewriting
    // validated synthesis payloads. Old duplicate identities are left intact;
    // prefer pending leases, then ready rows, before admitting more work.
    let identity = options_hash(options)?;
    let rows = sqlx::query("SELECT * FROM tts_demo_clips WHERE provider_id=? AND model_key=? AND voice_key=? AND sample_sha256=? ORDER BY CASE status WHEN 'pending' THEN 0 WHEN 'ready' THEN 1 ELSE 2 END,(options_sha256=?) DESC,created_at_ms,id")
        .bind(m.get::<&str,_>("provider_id")).bind(m.get::<&str,_>("model_key")).bind(voice).bind(hash(sample(lang))).bind(&identity).fetch_all(c).await.map_err(internal)?;
    let mut fallback = None;
    for row in rows {
        if options_hash(row.get("options_json"))? == identity {
            if reusable(&row, files)? {
                return Ok(Some(row));
            }
            if fallback.is_none() {
                fallback = Some(row);
            }
        }
    }
    Ok(fallback)
}
fn reusable(r: &SqliteRow, files: Option<&Files>) -> Result<bool, ApiError> {
    Ok(match r.get::<&str, _>("status") {
        "pending" => r.get::<Option<&str>, _>("job_id").is_some(),
        "ready" => {
            if let Some(files) = files {
                match r.get::<Option<&str>, _>("file_path") {
                    Some(path) => files.resolve(path).map_err(internal)?.is_file(),
                    None => false,
                }
            } else {
                true
            }
        }
        _ => false,
    })
}
pub(crate) async fn capacity(c: &mut SqliteConnection, owner: &str) -> Result<(), ApiError> {
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE kind='demo' AND owner_id=? AND status IN ('queued','running','retry_wait','paused')").bind(owner).fetch_one(c).await.map_err(internal)?;
    if count >= 5 {
        return Err(crate::library::fail(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "TOO_MANY_PREVIEWS",
            "已有 5 段试听在生成，请稍候再试。",
        ));
    }
    Ok(())
}
pub(crate) async fn enqueue(
    c: &mut SqliteConnection,
    owner: &str,
    model: &str,
    voice: &str,
    options: &Value,
    files: Option<&Files>,
    regenerate: bool,
) -> Result<(Value, bool), ApiError> {
    enqueue_mode(c, owner, model, voice, options, files, regenerate, false).await
}
pub(crate) async fn enqueue_present(
    c: &mut SqliteConnection,
    owner: &str,
    model: &str,
    voice: &str,
    options: &Value,
    files: Option<&Files>,
    regenerate: bool,
) -> Result<(Value, bool), ApiError> {
    let (v, new) = enqueue_mode(c, owner, model, voice, options, files, regenerate, true).await?;
    sqlx::query("UPDATE tts_demo_clips SET preset_preview=1 WHERE id=?")
        .bind(v["id"].as_str().ok_or_else(invalid)?)
        .execute(c)
        .await
        .map_err(internal)?;
    Ok((v, new))
}
#[allow(clippy::too_many_arguments)]
async fn enqueue_mode(
    c: &mut SqliteConnection,
    owner: &str,
    model: &str,
    voice: &str,
    options: &Value,
    files: Option<&Files>,
    regenerate: bool,
    present: bool,
) -> Result<(Value, bool), ApiError> {
    let (m, options, lang) = identity_mode(c, model, voice, options, present).await?;
    let old = cached(c, &m, voice, &options, &lang, files).await?;
    if let Some(r) = &old {
        // Never delete an in-flight lease: concurrent regeneration coalesces with it.
        if reusable(r, files)? && (!regenerate || r.get::<&str, _>("status") == "pending") {
            return Ok((view(r, model), false));
        }
    }
    capacity(c, owner).await?;
    if let Some(r) = old {
        sqlx::query("DELETE FROM tts_demo_clips WHERE id=?")
            .bind(r.get::<&str, _>("id"))
            .execute(&mut *c)
            .await
            .map_err(internal)?;
    }
    // A legacy duplicate may coexist with an unusable canonical row. Reusable
    // pending/canonical-ready rows won selection above; remove only this stale
    // identity before inserting its replacement (normal cascade/file cleanup).
    sqlx::query("DELETE FROM tts_demo_clips WHERE provider_id=? AND model_key=? AND voice_key=? AND options_sha256=? AND sample_sha256=?")
        .bind(m.get::<&str,_>("provider_id")).bind(m.get::<&str,_>("model_key")).bind(voice).bind(options_hash(&options)?).bind(hash(sample(&lang))).execute(&mut *c).await.map_err(internal)?;
    let id = uuid::Uuid::new_v4().to_string();
    let job = uuid::Uuid::new_v4().to_string();
    let now = crate::auth::now_ms();
    let caps: super::Capabilities =
        serde_json::from_str(m.get("capabilities_json")).map_err(internal)?;
    sqlx::query("INSERT INTO tts_demo_clips(id,provider_id,model_key,voice_key,options_json,options_sha256,sample_lang,sample_sha256,status,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,'pending',?,?)")
        .bind(&id).bind(m.get::<&str,_>("provider_id")).bind(m.get::<&str,_>("model_key")).bind(voice).bind(&options).bind(options_hash(&options)?).bind(&lang).bind(hash(sample(&lang))).bind(now).bind(now).execute(&mut *c).await.map_err(internal)?;
    let rank: i64 = sqlx::query_scalar("SELECT coalesce(max(queue_rank),0)+1 FROM tts_jobs")
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,provider_id,model_key,voice_key,options_json,status,priority,queue_rank,chars_total,created_at_ms,updated_at_ms,demo_clip_id) VALUES(?,?,'demo',?,?,?,?,'queued',1,?,?,?,?,?)")
        .bind(&job).bind(owner).bind(m.get::<&str,_>("provider_id")).bind(m.get::<&str,_>("model_key")).bind(voice).bind(&options).bind(rank).bind(super::chunker::count(sample(&lang),&caps.count_rule) as i64).bind(now).bind(now).bind(&id).execute(&mut *c).await.map_err(internal)?;
    sqlx::query("UPDATE tts_demo_clips SET job_id=? WHERE id=?")
        .bind(job)
        .bind(&id)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    let r = sqlx::query("SELECT * FROM tts_demo_clips WHERE id=?")
        .bind(id)
        .fetch_one(c)
        .await
        .map_err(internal)?;
    Ok((view(&r, model), true))
}
pub(crate) fn view(r: &SqliteRow, model: &str) -> Value {
    json!({"id":r.get::<&str,_>("id"),"status":r.get::<&str,_>("status"),"model_id":model,"voice_key":r.get::<&str,_>("voice_key"),"options":serde_json::from_str::<Value>(r.get("options_json")).unwrap_or(Value::Null),"duration_ms":r.get::<Option<i64>,_>("duration_ms"),"error_message":r.get::<Option<&str>,_>("error_message"),"file_url":if r.get::<&str,_>("status")=="ready" {Some(format!("/api/v1/tts/demos/{}/file",r.get::<&str,_>("id")))} else {None}})
}
pub(crate) async fn default_demo(
    c: &mut SqliteConnection,
    m: &SqliteRow,
    files: Option<&Files>,
) -> Result<Value, ApiError> {
    let Some(voice) = m.get::<Option<&str>, _>("default_voice_key") else {
        return Ok(Value::Null);
    };
    voice_demo(c, m.get("id"), voice, files).await
}
pub(crate) async fn voice_demo(
    c: &mut SqliteConnection,
    model: &str,
    voice: &str,
    files: Option<&Files>,
) -> Result<Value, ApiError> {
    let (m, options, lang) = match identity(c, model, voice, &json!({})).await {
        Ok(v) => v,
        Err(e) if e.code() == "VALIDATION_FAILED" => return Ok(Value::Null),
        Err(e) => return Err(e),
    };
    Ok(cached(c, &m, voice, &options, &lang, files)
        .await?
        .map(|r| {
            // Preserve failed/pending display state, but never advertise a ready
            // URL that admission would reject. Only metadata is read, no audio.
            if r.get::<&str, _>("status") == "ready" && !reusable(&r, files)? {
                Ok(Value::Null)
            } else {
                Ok(view(&r, model))
            }
        })
        .transpose()?
        .unwrap_or(Value::Null))
}
pub(crate) async fn settings_demo(
    c: &mut SqliteConnection,
    model: &str,
    voice: &str,
    options: &Value,
    files: Option<&Files>,
) -> Result<Value, ApiError> {
    let (m, options, lang) = identity_mode(c, model, voice, options, true).await?;
    Ok(cached(c, &m, voice, &options, &lang, files)
        .await?
        .map(|r| view(&r, model))
        .unwrap_or(Value::Null))
}
pub(crate) async fn automatic(
    c: &mut SqliteConnection,
    owner: &str,
    model: &str,
    files: Option<&Files>,
) -> Result<(), ApiError> {
    let voice:Option<String>=sqlx::query_scalar("SELECT default_voice_key FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id WHERE m.id=? AND m.enabled=1 AND m.present=1 AND p.enabled=1").bind(model).fetch_optional(&mut *c).await.map_err(internal)?.flatten();
    if let Some(voice) = voice {
        match enqueue(c, owner, model, &voice, &json!({}), files, false).await {
            Err(e) if e.code() == "VALIDATION_FAILED" => {}
            result => {
                result?;
            }
        }
    }
    Ok(())
}
pub(crate) async fn refresh(
    c: &mut SqliteConnection,
    owner: &str,
    provider: &str,
    files: Option<&Files>,
) -> Result<(), ApiError> {
    let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? AND enabled=1 AND present=1 ORDER BY sort_order,model_key,id").bind(provider).fetch_all(&mut *c).await.map_err(internal)?;
    for id in ids {
        match automatic(c, owner, &id, files).await {
            Err(e) if e.code() == "TOO_MANY_PREVIEWS" => {}
            result => result?,
        }
    }
    Ok(())
}
