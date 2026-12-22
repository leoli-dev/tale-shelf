use super::*;
use serde_json::json;
use sqlx::{Row, SqliteConnection};
#[derive(Serialize)]
pub struct RefreshResult {
    pub models_total: usize,
    pub models_new: usize,
    pub models_missing: i64,
    pub voices_total: usize,
}
pub(crate) const PRIVATE_VOICE: &str = "此声音不可用，请重新选择预设或自己的参考声音。";

/// 手动创建、排队快照和重试共用排除规则。仅在排除时折叠大小写，不能通过模糊匹配附加元数据。
pub(crate) async fn private_voice(
    conn: &mut SqliteConnection,
    provider: &str,
    key: &str,
) -> Result<bool, sqlx::Error> {
    if adapters::voicestudio::is_clone_profile(None, key) {
        return Ok(true);
    }
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_private_voice_ids WHERE provider_id=? AND remote_voice_id=?)")
        .bind(provider).bind(key.trim()).fetch_one(conn).await
}

/// 事务由调用方管理，目录条目缺失标记和新增或更新操作一起提交。
pub async fn upsert(
    conn: &mut SqliteConnection,
    provider: &str,
    mut catalog: Catalog,
) -> Result<RefreshResult, sqlx::Error> {
    let now = crate::auth::now_ms();
    let kind: String = sqlx::query_scalar("SELECT kind FROM tts_providers WHERE id=?")
        .bind(provider)
        .fetch_one(&mut *conn)
        .await?;
    if kind == "voicestudio" {
        // A reserved name can exclude a profile but never grants a binding.
        for profile in catalog.profiles.iter().filter(|p| p.reserved) {
            sqlx::query("INSERT INTO tts_private_voice_ids VALUES(?,?) ON CONFLICT DO NOTHING")
                .bind(provider)
                .bind(profile.id.trim())
                .execute(&mut *conn)
                .await?;
        }
        // Read under the writer transaction, after discovery. A worker may
        // have registered a profile while the HTTP response was in flight.
        let hidden: std::collections::HashSet<_> = sqlx::query_scalar::<_, String>(
            "SELECT remote_voice_id FROM tts_private_voice_ids WHERE provider_id=?",
        )
        .bind(provider)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .map(|id| id.trim().to_ascii_lowercase())
        .collect();
        let private = |id: &str| hidden.contains(&id.trim().to_ascii_lowercase());
        catalog.voices.retain(|v| {
            !private(&v.voice_key) && !adapters::voicestudio::is_clone_profile(None, &v.voice_key)
        });
        for profile in catalog.profiles.iter().filter(|p| private(&p.id)) {
            // Missing metadata on a listed profile is unknown. Only an
            // exact ID can change compatibility, never a name or case alias.
            sqlx::query("UPDATE reference_voice_bindings SET engines_json=?, engines_checked_at_ms=? WHERE provider_id=? AND remote_voice_id=? AND created_at_ms<? AND (engines_checked_at_ms IS NULL OR engines_checked_at_ms<?)")
                .bind(profile.engines.as_ref().map(|ids| json!(ids).to_string()))
                .bind(profile.checked_at_ms).bind(provider).bind(&profile.id)
                .bind(profile.checked_at_ms).bind(profile.checked_at_ms)
                .execute(&mut *conn).await?;
        }
    }
    // Seed only INSERTs: NULL is also an administrator's explicit choice.
    let initial_voice = if kind == "voicestudio" {
        Some("default")
    } else if kind == "xai" {
        Some("eve")
    } else {
        (kind == "minimax").then(|| {
            catalog
                .voices
                .iter()
                .filter(|v| matches!(v.kind, VoiceKind::Builtin))
                .filter(|v| {
                    v.display_name.contains("旁白")
                        || v.display_name.to_lowercase().contains("narrat")
                })
                .min_by(|a, b| {
                    a.display_name
                        .cmp(&b.display_name)
                        .then(a.voice_key.cmp(&b.voice_key))
                })
                .map(|v| v.voice_key.as_str())
                .unwrap_or("Calm_Woman")
        })
    };
    let mut added = 0;
    sqlx::query("UPDATE tts_models SET present=0,updated_at_ms=? WHERE provider_id=?")
        .bind(now)
        .bind(provider)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE tts_voices SET present=0,updated_at_ms=? WHERE provider_id=? AND kind!='manual'",
    )
    .bind(now)
    .bind(provider)
    .execute(&mut *conn)
    .await?;
    for m in &catalog.models {
        let old = sqlx::query("SELECT id FROM tts_models WHERE provider_id=? AND model_key=?")
            .bind(provider)
            .bind(&m.model_key)
            .fetch_optional(&mut *conn)
            .await?;
        if old.is_none() {
            added += 1;
        }
        let order: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(sort_order),-1)+1 FROM tts_models WHERE provider_id=?",
        )
        .bind(provider)
        .fetch_one(&mut *conn)
        .await?;
        sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,sort_order,capabilities_json,option_schema_json,default_options_json,default_voice_key,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(provider_id,model_key) DO UPDATE SET capabilities_json=excluded.capabilities_json,option_schema_json=excluded.option_schema_json,present=1,updated_at_ms=excluded.updated_at_ms")
   .bind(uuid::Uuid::new_v4().to_string()).bind(provider).bind(&m.model_key).bind(&m.display_name).bind(order).bind(json!(m.capabilities).to_string()).bind(json!(m.option_schema).to_string()).bind(Value::Object(m.default_options.clone()).to_string()).bind(initial_voice.filter(|v|adapters::voicestudio::voice_allowed(&kind,&m.model_key,v))).bind(now).bind(now).execute(&mut *conn).await?;
    }
    for source in &catalog.voices {
        let mut v = source.clone();
        super::voice_meta::fill(&mut v);
        // A manual entry remains manual even if discovery later returns the same key.
        sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,language,gender,description,kind,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(provider_id,model_key,voice_key) DO UPDATE SET display_name=CASE WHEN tts_voices.kind='manual' THEN tts_voices.display_name ELSE excluded.display_name END,language=excluded.language,gender=excluded.gender,description=excluded.description,present=1,updated_at_ms=excluded.updated_at_ms")
  .bind(uuid::Uuid::new_v4().to_string()).bind(provider).bind(&v.model_key).bind(&v.voice_key).bind(&v.display_name).bind(&v.language).bind(&v.gender).bind(&v.description).bind(json!(v.kind).as_str().unwrap()).bind(now).execute(&mut *conn).await?;
    }
    let missing =
        sqlx::query("SELECT count(*) AS n FROM tts_models WHERE provider_id=? AND present=0")
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?
            .get("n");
    sqlx::query("UPDATE tts_providers SET catalog_refreshed_at_ms=?,catalog_error=? WHERE id=?")
        .bind(now)
        .bind(catalog.warning)
        .bind(provider)
        .execute(&mut *conn)
        .await?;
    Ok(RefreshResult {
        models_total: catalog.models.len(),
        models_new: added,
        models_missing: missing,
        voices_total: catalog.voices.len(),
    })
}
