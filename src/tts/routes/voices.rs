//! 浏览声音目录、手动添加条目和按用户限制声音访问。
use super::*;
use crate::http::StrictQuery;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VoiceQuery {
    model_key: Option<String>,
    q: Option<String>,
    language: Option<String>,
    gender: Option<String>,
    cursor: Option<String>,
}
pub(crate) fn voice_json(r: &SqliteRow, admin: bool) -> Value {
    let mut v = json!({"voice_key":r.get::<String,_>("voice_key"),"display_name":r.get::<String,_>("display_name"),"language":r.get::<Option<String>,_>("language"),"gender":r.get::<Option<String>,_>("gender"),"description":r.get::<Option<String>,_>("description"),"kind":r.get::<String,_>("kind")});
    if admin {
        v["language_override"] = json!(r.get::<Option<String>, _>("language_override"));
        v["gender_override"] = json!(r.get::<Option<String>, _>("gender_override"));
        for key in ["id", "provider_id", "model_key"] {
            v[key] = json!(r.get::<String, _>(key));
        }
        v["present"] = json!(r.get::<bool, _>("present"));
    }
    for key in ["language", "gender"] {
        let discovered = r.get::<Option<String>, _>(key);
        let override_value = r.get::<Option<String>, _>(format!("{key}_override").as_str());
        v[key] = json!(voice_meta::display_value(
            override_value.as_deref().or(discovered.as_deref())
        ));
    }
    v
}
// Admission and effective-row substitution precede every display filter. Both
// queries run in the caller's read transaction, so facets and rows agree.
const VOICE_SCOPE: &str = "WITH scoped AS (SELECT v.*,trim(coalesce(language_override,language),char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)) AS label_language,trim(coalesce(gender_override,gender),char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)) AS label_gender FROM tts_voices v WHERE v.provider_id=?1 AND (?2 OR v.present=1) AND (?3 IS NULL OR v.model_key='' OR v.model_key=?3) AND CASE ?6 WHEN 'fixed' THEN v.voice_key='default' WHEN 'reference' THEN lower(trim(v.voice_key)) NOT IN ('default','alloy','') ELSE 1 END AND (?2 OR v.model_key!='' OR NOT EXISTS(SELECT 1 FROM tts_voices specific WHERE specific.provider_id=v.provider_id AND specific.voice_key=v.voice_key AND specific.model_key=?3 AND specific.present=1))), normalized AS (SELECT scoped.*,CASE WHEN lower(label_language) IN ('','unknown') THEN NULL ELSE label_language END AS effective_language,CASE WHEN lower(label_gender) IN ('','unknown') THEN NULL ELSE label_gender END AS effective_gender FROM scoped), searched AS (SELECT * FROM normalized WHERE (?4 IS NULL OR instr(lower(display_name),lower(?4))>0 OR instr(lower(voice_key),lower(?4))>0 OR instr(lower(coalesce(description,'')),lower(?4))>0) AND (?5 IS NULL OR effective_gender=?5 OR (?5='unknown' AND effective_gender IS NULL))) ";
async fn voice_page(
    c: &mut SqliteConnection,
    provider: &str,
    query: VoiceQuery,
    admin: bool,
) -> Result<Value, ApiError> {
    if query
        .gender
        .as_ref()
        .is_some_and(|g| !["male", "female", "unknown"].contains(&g.as_str()))
        || query.q.as_ref().is_some_and(|q| q.chars().count() > 200)
        || query
            .language
            .as_ref()
            .is_some_and(|q| q.chars().count() > 80)
    {
        return Err(invalid());
    }
    // Resolve the effective row before search/language filters and the cursor.
    // Admin inventory deliberately retains both physical rows.
    let mut scope_value = json!([provider, admin, query.model_key, query.q, query.language]);
    // Keep v1 cursors without the newly introduced gender filter compatible.
    if query.gender.is_some() {
        scope_value
            .as_array_mut()
            .unwrap()
            .push(json!(query.gender));
    }
    let scope = scope_value.to_string();
    let boundary = match query.cursor.as_deref() {
        None => None,
        Some(cursor) if uuid::Uuid::parse_str(cursor).is_ok() => {
            // Compatibility with previously issued UUID cursors. A deleted anchor
            // has no recoverable name; never turn that into a successful empty page.
            let row =
                sqlx::query("SELECT display_name,id FROM tts_voices WHERE id=? AND provider_id=?")
                    .bind(cursor)
                    .bind(provider)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(internal)?
                    .ok_or_else(|| {
                        ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "VALIDATION_FAILED",
                            "声音列表游标已过期，请重新加载声音列表（不带游标）",
                            RequestId,
                        )
                    })?;
            Some((
                row.get::<String, _>("display_name"),
                row.get::<String, _>("id"),
            ))
        }
        Some(cursor) => {
            if cursor.len() > 4096 {
                return Err(invalid());
            }
            let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| invalid())?;
            let (version, saved_scope, name, id): (u8, String, String, String) =
                serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            if version != 1
                || saved_scope != scope
                || name.chars().count() > 200
                || uuid::Uuid::parse_str(&id).is_err()
            {
                return Err(invalid());
            }
            Some((name, id))
        }
    };
    let (name, id) = boundary
        .as_ref()
        .map(|(name, id)| (name.as_str(), id.as_str()))
        .unwrap_or_default();
    // xAI voice language describes the voice, never its synthesis eligibility.
    let kind: String = sqlx::query_scalar("SELECT kind FROM tts_providers WHERE id=?")
        .bind(provider)
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
    let voice_mode = if kind == "voicestudio" {
        adapters::voicestudio::engine(query.model_key.as_deref().unwrap_or_default()).voice_mode()
    } else {
        "any"
    };
    let language = if kind == "xai" {
        None
    } else {
        query.language.as_deref()
    };
    let facet_sql = format!("{VOICE_SCOPE} SELECT effective_language AS code,count(*) AS count FROM searched GROUP BY effective_language ORDER BY count DESC,code");
    let facets = sqlx::query(&facet_sql)
        .bind(provider)
        .bind(admin)
        .bind(&query.model_key)
        .bind(&query.q)
        .bind(&query.gender)
        .bind(voice_mode)
        .fetch_all(&mut *c)
        .await
        .map_err(internal)?;
    let mut languages = Vec::new();
    let mut unknown = 0i64;
    for facet in facets {
        if let Some(code) = facet.get::<Option<String>, _>("code") {
            languages.push(json!({"code":code,"count":facet.get::<i64,_>("count")}));
        } else {
            unknown = facet.get("count");
        }
    }
    let row_sql = format!("{VOICE_SCOPE} SELECT * FROM searched WHERE (?7 IS NULL OR effective_language=?7 OR (?7='unknown' AND effective_language IS NULL)) AND (?8 OR (display_name,id)>(?9,?10)) ORDER BY display_name,id LIMIT 51");
    let rows = sqlx::query(&row_sql)
        .bind(provider)
        .bind(admin)
        .bind(&query.model_key)
        .bind(&query.q)
        .bind(&query.gender)
        .bind(voice_mode)
        .bind(language)
        .bind(boundary.is_none())
        .bind(name)
        .bind(id)
        .fetch_all(c)
        .await
        .map_err(internal)?;
    let more = rows.len() > 50;
    let items = rows
        .iter()
        .take(50)
        .map(|r| voice_json(r, admin))
        .collect::<Vec<_>>();
    let cursor = if more {
        Some(
            URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&(
                    1u8,
                    scope,
                    rows[49].get::<String, _>("display_name"),
                    rows[49].get::<String, _>("id"),
                ))
                .unwrap(),
            ),
        )
    } else {
        None
    };
    Ok(
        json!({"items":items,"next_cursor":cursor,"facets":{"languages":languages,"unknown":unknown}}),
    )
}
pub(super) async fn edit_metadata(
    State(s): State<TtsState>,
    Path((id, voice_id)): Path<(String, String)>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Value>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    // Retain the distinction between omitted (unchanged), null (clear), and
    // 'unknown' (explicit unknown). A typed Option alone loses explicit null.
    let fields = input.as_object().ok_or_else(invalid)?;
    if fields.is_empty()
        || fields
            .keys()
            .any(|key| !["language_override", "gender_override"].contains(&key.as_str()))
    {
        return Err(invalid());
    }
    for (key, value) in fields {
        if value.is_null() {
            continue;
        }
        let value = value.as_str().ok_or_else(invalid)?;
        if key == "language_override" {
            if value != "unknown" && !voice_meta::LANGUAGES.iter().any(|(_, code)| *code == value) {
                return Err(invalid());
            }
        } else if !["male", "female", "unknown"].contains(&value) {
            return Err(invalid());
        }
    }
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    let version: i64 = provider(&mut tx, &id).await?.get("version");
    condition(&h, version)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_voices WHERE id=? AND provider_id=?)")
            .bind(&voice_id)
            .bind(&id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !exists {
        return Err(missing());
    }
    for key in ["language_override", "gender_override"] {
        if let Some(value) = fields.get(key) {
            sqlx::query(&format!(
                "UPDATE tts_voices SET {key}=?,updated_at_ms=? WHERE id=? AND provider_id=?"
            ))
            .bind(value.as_str())
            .bind(crate::auth::now_ms())
            .bind(&voice_id)
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }
    sqlx::query("UPDATE tts_providers SET version=version+1,updated_at_ms=? WHERE id=?")
        .bind(crate::auth::now_ms())
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let row = sqlx::query("SELECT * FROM tts_voices WHERE id=? AND provider_id=?")
        .bind(&voice_id)
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let value = voice_json(&row, true);
    commit_provider(&s, tx, &id, version + 1, None).await?;
    Ok(Json(value))
}
pub(super) async fn list(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictQuery(q): StrictQuery<VoiceQuery>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    let mut c = s.auth.pool.begin().await.map_err(internal)?;
    provider(&mut c, &id).await?;
    Ok(Json(voice_page(&mut c, &id, q, true).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VoiceCreate {
    voice_key: String,
    display_name: String,
    #[serde(default, deserialize_with = "non_null")]
    model_key: Option<String>,
}
pub(super) async fn create(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<VoiceCreate>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    if !name(&input.voice_key, 200) || !name(&input.display_name, 200) {
        return Err(invalid());
    }
    let model = input.model_key.unwrap_or_default();
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    let source = provider(&mut tx, &id).await?;
    let kind = source.get::<&str, _>("kind");
    if kind == "factory"
        || kind == "voicestudio"
            && catalog::private_voice(&mut tx, &id, &input.voice_key)
                .await
                .map_err(internal)?
    {
        return Err(invalid());
    }
    if !model.is_empty() {
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_models WHERE provider_id=? AND model_key=? AND present=1)").bind(&id).bind(&model).fetch_one(&mut *tx).await.map_err(internal)?;
        if !exists {
            return Err(invalid());
        }
    }
    let duplicate:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_voices WHERE provider_id=? AND model_key=? AND voice_key=?)").bind(&id).bind(&model).bind(&input.voice_key).fetch_one(&mut *tx).await.map_err(internal)?;
    if duplicate {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "VOICE_EXISTS",
            "声音已经存在",
            RequestId,
        ));
    }
    let r=sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,updated_at_ms) VALUES(?,?,?,?,?,'manual',?) RETURNING *").bind(uuid::Uuid::new_v4().to_string()).bind(id).bind(model).bind(input.voice_key).bind(input.display_name.trim()).bind(crate::auth::now_ms()).fetch_one(&mut *tx).await.map_err(internal)?;
    let v = voice_json(&r, true);
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(v)))
}
pub(super) async fn remove(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<StatusCode, ApiError> {
    require_admin(&s.auth, &h, RequestId, true).await?;
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    crate::admin::users::require_admin_in(&mut tx, &h, RequestId, true).await?;
    let row = sqlx::query("SELECT * FROM tts_voices WHERE id=?")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    if row.get::<&str, _>("kind") != "manual" {
        return Err(invalid());
    }
    sqlx::query("DELETE FROM tts_voices WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query("UPDATE tts_models AS m SET default_voice_key=NULL WHERE provider_id=? AND default_voice_key=? AND (?='' OR model_key=?) AND NOT EXISTS(SELECT 1 FROM tts_voices v WHERE v.provider_id=m.provider_id AND v.voice_key=m.default_voice_key AND v.present=1 AND (v.model_key='' OR v.model_key=m.model_key))").bind(row.get::<&str,_>("provider_id")).bind(row.get::<&str,_>("voice_key")).bind(row.get::<&str,_>("model_key")).bind(row.get::<&str,_>("model_key")).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn preset_list(
    State(s): State<TtsState>,
    h: HeaderMap,
    Path(id): Path<String>,
    StrictQuery(mut q): StrictQuery<VoiceQuery>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&s.auth, &h, RequestId, false).await?;
    if q.model_key.is_some() {
        return Err(invalid());
    }
    let mut c = s.auth.pool.begin().await.map_err(internal)?;
    let r = sqlx::query("SELECT * FROM tts_models WHERE id=? AND present=1")
        .bind(&id)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    q.model_key = Some(r.get("model_key"));
    let mut page = voice_page(&mut c, r.get("provider_id"), q, false).await?;
    for voice in page["items"].as_array_mut().unwrap() {
        voice["demo"] = crate::tts::demo::voice_demo(
            &mut c,
            r.get("id"),
            voice["voice_key"].as_str().unwrap(),
            s.files.as_deref(),
        )
        .await?;
    }
    Ok(Json(page))
}
#[cfg(test)]
mod snapshot_tests {
    use super::*;
    #[tokio::test]
    async fn xai_common_voice_language_is_display_only_for_admin_and_user() {
        let (_dir, s) = super::super::lifecycle_tests::state().await;
        let id = uuid::Uuid::new_v4().to_string();
        let mut tx = s.auth.pool.begin().await.unwrap();
        super::super::lifecycle_tests::insert(&mut tx, &id).await;
        catalog::upsert(&mut tx, &id, adapters::fake::catalog())
            .await
            .unwrap();
        sqlx::query("UPDATE tts_providers SET kind='xai' WHERE id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_voices SET language='en' WHERE provider_id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .unwrap();
        for admin in [true, false] {
            let page = voice_page(
                &mut tx,
                &id,
                VoiceQuery {
                    language: Some("zh".into()),
                    ..Default::default()
                },
                admin,
            )
            .await
            .unwrap();
            assert_eq!(page["items"].as_array().unwrap().len(), 2);
            assert_eq!(page["items"][0]["language"], "en");
        }
        sqlx::query("UPDATE tts_providers SET kind='minimax' WHERE id=?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .unwrap();
        let page = voice_page(
            &mut tx,
            &id,
            VoiceQuery {
                language: Some("zh".into()),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
        assert!(page["items"].as_array().unwrap().is_empty());
    }
    #[tokio::test]
    async fn user_voice_eligibility_and_page_share_one_read_snapshot() {
        let (_dir, s) = super::super::lifecycle_tests::state().await;
        let id = uuid::Uuid::new_v4().to_string();
        let mut c = s.auth.pool.acquire().await.unwrap();
        super::super::lifecycle_tests::insert(&mut c, &id).await;
        drop(c);
        let mut tx = s.auth.pool.begin().await.unwrap();
        catalog::upsert(&mut tx, &id, adapters::fake::catalog())
            .await
            .unwrap();
        sqlx::query("UPDATE tts_models SET enabled=1")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut snapshot = s.auth.pool.begin().await.unwrap();
        let model: String=sqlx::query_scalar("SELECT model_key FROM tts_models WHERE provider_id=? AND enabled=1 ORDER BY model_key LIMIT 1").bind(&id).fetch_one(&mut *snapshot).await.unwrap();
        sqlx::query("DELETE FROM tts_providers WHERE id=?")
            .bind(&id)
            .execute(&s.auth.pool)
            .await
            .unwrap();
        let page = voice_page(
            &mut snapshot,
            &id,
            VoiceQuery {
                model_key: Some(model),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
    }
}

#[cfg(test)]
#[path = "voice_meta_tests.rs"]
mod metadata_tests;
