//! 个人声音授权与试听生成相互独立。
use super::*;
use crate::tts::adapters::voicestudio as vs;
use sqlx::sqlite::SqliteRow;

pub(crate) fn supported(kind: &str, key: &str) -> bool {
    match kind {
        "fake" => true,
        "minimax" => super::super::adapters::minimax::supports_model(key),
        "voicestudio" => vs::engine(key).cloning(),
        "factory" => super::super::factory::provider::supported(key),
        _ => false,
    }
}

// These consumers all feed chunked generation, legacy registration or book
// defaults. Whole-section grants are checked separately by factory::provider.
const MODELS:&str="SELECT m.*,p.kind AS provider_kind,p.label AS provider_label,p.health_status FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id WHERE m.present=1 AND p.enabled=1 AND m.clone_enabled IS NOT 0";

async fn granted(c: &mut SqliteConnection, m: &SqliteRow, legacy: bool) -> Result<bool, ApiError> {
    if !supported(m.get("provider_kind"), m.get("model_key")) {
        return Ok(false);
    }
    if let Some(enabled) = m.get::<Option<bool>, _>("clone_enabled") {
        return Ok(enabled);
    }
    // Only test availability. Never borrow a preset voice or its parameters.
    let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM tts_presets WHERE provider_id=? AND model_key=? AND enabled=1 AND migration_book_id IS NULL").bind(m.get::<&str,_>("provider_id")).bind(m.get::<&str,_>("model_key")).fetch_all(&mut *c).await.map_err(internal)?;
    for id in ids {
        match super::super::presets::grant_model(c, &id, None, legacy).await {
            Ok(_) => return Ok(true),
            Err(e) if e.status().is_server_error() => return Err(e),
            Err(_) => continue,
        }
    }
    Ok(false)
}

pub(crate) async fn resolve(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<(SqliteRow, String), ApiError> {
    let m = sqlx::query(&format!("{MODELS} AND p.kind!='factory' AND m.id=?"))
        .bind(id)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(unavailable)?;
    check_support(&m)?;
    if !granted(c, &m, false).await? {
        return Err(unavailable());
    }
    let options = schema::validate(&schema::model(&m)?, &json!({})).map_err(|_| invalid())?;
    Ok((m, Value::Object(options).to_string()))
}

pub(super) fn languages(m: &SqliteRow) -> Result<Vec<String>, ApiError> {
    if m.get::<&str, _>("provider_kind") == "voicestudio" {
        use super::super::adapters::voicestudio;
        return Ok(voicestudio::languages(&voicestudio::options(
            m.get("model_key"),
        )));
    }
    let caps: Value = serde_json::from_str(m.get("capabilities_json")).map_err(internal)?;
    Ok(caps["languages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect())
}

pub(crate) async fn view(
    c: &mut SqliteConnection,
    owner: &str,
    m: &SqliteRow,
) -> Result<Value, ApiError> {
    let mut incompatible = Vec::<String>::new();
    let key: &str = m.get("model_key");
    let studio = m.get::<&str, _>("provider_kind") == "voicestudio";
    if studio {
        let rows=sqlx::query("SELECT r.id,r.file_sha256,r.language,r.transcript,b.content_hash,b.engines_json FROM reference_voices r JOIN reference_voice_bindings b ON r.id=b.reference_voice_id WHERE r.owner_id=? AND b.provider_id=? AND b.engines_json IS NOT NULL").bind(owner).bind(m.get::<&str,_>("provider_id")).fetch_all(&mut *c).await.map_err(internal)?;
        for r in rows {
            let hash = super::super::worker::reference::content_hash(
                r.get("file_sha256"),
                r.get("language"),
                r.get("transcript"),
            );
            if hash == r.get::<&str, _>("content_hash") {
                let engines: Vec<String> =
                    serde_json::from_str(r.get("engines_json")).map_err(internal)?;
                if super::super::adapters::voicestudio::validate_engines(key, &engines).is_err() {
                    incompatible.push(r.get("id"))
                }
            }
        }
    }
    let factory = m.get::<&str, _>("provider_kind") == "factory";
    if factory {
        let model = super::super::factory::provider::model(key).ok_or_else(unavailable)?;
        let rows = sqlx::query(
            "SELECT id,language,transcript,duration_ms FROM reference_voices
             WHERE owner_id=? ORDER BY id",
        )
        .bind(owner)
        .fetch_all(&mut *c)
        .await
        .map_err(internal)?;
        for r in rows {
            let language: &str = r.get("language");
            let transcript: &str = r.get("transcript");
            let duration: i64 = r.get("duration_ms");
            if language != "zh"
                || !(3000..=30000).contains(&duration)
                || model.transcript_error(transcript).is_some()
            {
                incompatible.push(r.get("id"));
            }
        }
    }
    let option_schema = super::super::schema::model(m)?;
    let default_options: Value =
        serde_json::from_str(m.get("default_options_json")).map_err(internal)?;
    let mut v = json!({"model_key":key,"languages":languages(m)?,"model_id":m.get::<&str,_>("id"),"provider_label":m.get::<&str,_>("provider_label"),"provider_kind":m.get::<&str,_>("provider_kind"),"model_display_name":m.get::<&str,_>("display_name"),"online":m.get::<&str,_>("health_status")=="ok","requires_transcript":factory||(studio&&vs::engine(key).transcript()),"incompatible_reference_ids":incompatible,"option_schema":option_schema,"default_options":default_options});
    vs::annotate(&mut v, m.get("provider_kind"), key);
    Ok(v)
}

pub(super) async fn list(
    State(s): State<LibraryState>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let rows = sqlx::query(&format!(
        "{MODELS} ORDER BY p.label,p.id,m.sort_order,m.display_name,m.id"
    ))
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut items = Vec::new();
    for m in rows {
        if granted(&mut tx, &m, false).await? {
            items.push(view(&mut tx, &u, &m).await?)
        }
    }
    Ok(Json(json!({"items":items})))
}

pub(super) async fn check_version(
    c: &mut SqliteConnection,
    user: &str,
    id: &str,
    expected: Option<i64>,
) -> Result<(), ApiError> {
    if let Some(expected) = expected {
        let version: i64 =
            sqlx::query_scalar("SELECT version FROM reference_voices WHERE id=? AND owner_id=?")
                .bind(id)
                .bind(user)
                .fetch_optional(c)
                .await
                .map_err(internal)?
                .ok_or_else(crate::reference_voices::reference_missing)?;
        if expected != version {
            return Err(ApiError::new(
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
                "参考声音已更新，请重新选择。",
                RequestId,
            ));
        }
    }
    Ok(())
}

pub(super) fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CLONE_MODEL_UNAVAILABLE",
        "个人声音模型未开放或已停用，请重新选择或联系管理员。",
        RequestId,
    )
}
fn check_support(m: &SqliteRow) -> Result<(), ApiError> {
    if supported(m.get("provider_kind"), m.get("model_key")) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERENCE_VOICE_UNSUPPORTED",
        "该模型不支持参考声音，请更换模型。",
        RequestId,
    ))
}

/// 准入版本包含显示信息的修改。运行时，仅已派发或持久化音频的内容指纹约束后续修改。
pub(crate) async fn job_allowed(
    c: &mut SqliteConnection,
    j: &SqliteRow,
    dispatch: Option<&str>,
) -> Result<(), ApiError> {
    let Some(id) = j.get::<Option<&str>, _>("reference_voice_id") else {
        return if j.get::<Option<&str>, _>("reference_voice_name").is_none() {
            Ok(())
        } else {
            Err(crate::reference_voices::reference_missing())
        };
    };
    let owner = j.get::<&str, _>("owner_id");
    let r=sqlx::query("SELECT r.file_sha256,r.language,r.transcript,j.reference_hash FROM tts_jobs j JOIN reference_voices r ON r.id=j.reference_voice_id AND r.owner_id=j.owner_id WHERE j.id=? AND r.id=? AND j.owner_id=?")
        .bind(j.get::<&str,_>("id")).bind(id).bind(owner).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(crate::reference_voices::reference_missing)?;
    check_grant(c, j, owner, id).await?;

    let hash = super::super::worker::reference::content_hash(
        r.get("file_sha256"),
        r.get("language"),
        r.get("transcript"),
    );
    if [dispatch, r.get("reference_hash")]
        .into_iter()
        .flatten()
        .any(|h| h != hash)
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_VOICE_CHANGED",
            "参考声音内容已变化，请恢复原录音、语言和逐字稿，或取消后重新生成。",
            RequestId,
        ));
    }
    Ok(())
}

pub(crate) fn worker_error(e: ApiError) -> crate::tts::AdapterError {
    if e.status().is_server_error() {
        crate::tts::AdapterError::Unavailable(String::new())
    } else {
        crate::tts::AdapterError::InvalidRequest(e.message().into())
    }
}

pub(crate) async fn check_grant(
    c: &mut SqliteConnection,
    j: &SqliteRow,
    owner: &str,
    id: &str,
) -> Result<(), ApiError> {
    let m = sqlx::query(&format!("{MODELS} AND m.provider_id=? AND m.model_key=?"))
        .bind(j.get::<&str, _>("provider_id"))
        .bind(j.get::<&str, _>("model_key"))
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(unavailable)?;
    check_support(&m)?;
    let legacy =
        m.get::<&str, _>("provider_kind") == "voicestudio" && j.get::<i64, _>("studio_policy") == 0;
    // Before migration, a job was authorized by its snapshot. An explicit
    // clone denial, absent model or disabled provider still blocks it above.
    if j.get::<Option<i64>, _>("reference_version").is_some() {
        if j.get::<&str, _>("voice_key").is_empty() {
            if !granted(c, &m, legacy).await? {
                return Err(unavailable());
            }
        } else {
            let preset = j
                .get::<Option<&str>, _>("preset_id")
                .ok_or_else(unavailable)?;
            let target = super::super::presets::grant_model(c, preset, j.get("book_id"), legacy)
                .await
                .map_err(|e| {
                    if e.status().is_server_error() {
                        e
                    } else {
                        unavailable()
                    }
                })?;
            if target != m.get::<&str, _>("id") {
                return Err(unavailable());
            }
        }
    }
    require_reference_for_provider(c, owner, m.get("provider_id"), m.get("model_key"), id).await?;
    Ok(())
}
