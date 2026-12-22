//! 独立命名的语音合成配置。替换默认值、排序和书籍回退等变更在同一写事务中完成。
use super::{routes::TtsState, schema};
use crate::{
    admin::users::require_admin_in,
    auth::Authenticated,
    http::{ApiError, RequestId, StrictJson, StrictQuery},
    library::{internal, invalid, missing},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{sqlite::SqliteRow, Row, SqliteConnection};

pub(crate) fn routes() -> Router<TtsState> {
    Router::new()
        .route("/api/v1/admin/tts/providers/{id}/presets", get(grouped))
        .route("/api/v1/admin/tts/presets", post(create))
        .route("/api/v1/admin/tts/presets/preview", post(preview))
        .route("/api/v1/admin/tts/presets/order", put(order))
        .route(
            "/api/v1/admin/tts/presets/{id}",
            axum::routing::patch(edit).delete(remove),
        )
        .route("/api/v1/admin/tts/presets/{id}/duplicate", post(duplicate))
        .route(
            "/api/v1/admin/tts/presets/{id}/site-default",
            put(site_default),
        )
        .route("/api/v1/tts/presets", get(list))
        .route("/api/v1/tts/presets/{id}/demo", get(demo))
}
#[cfg(test)]
mod tests;
const SELECT:&str="SELECT t.*,m.id AS model_id,m.display_name AS model_display_name,m.present AS model_present,m.capabilities_json,m.option_schema_json,p.label AS provider_label,p.kind AS provider_kind,p.health_status AS provider_health,p.enabled AS provider_enabled,coalesce((SELECT v.display_name FROM tts_voices v WHERE v.provider_id=t.provider_id AND v.voice_key=t.voice_key AND v.model_key IN ('',t.model_key) ORDER BY v.present DESC,v.model_key DESC LIMIT 1),t.voice_key) AS voice_display_name,(SELECT coalesce(v.language_override,v.language) FROM tts_voices v WHERE v.provider_id=t.provider_id AND v.voice_key=t.voice_key AND v.model_key IN ('',t.model_key) ORDER BY v.present DESC,v.model_key DESC LIMIT 1) AS voice_language,(SELECT coalesce(v.gender_override,v.gender) FROM tts_voices v WHERE v.provider_id=t.provider_id AND v.voice_key=t.voice_key AND v.model_key IN ('',t.model_key) ORDER BY v.present DESC,v.model_key DESC LIMIT 1) AS voice_gender,EXISTS(SELECT 1 FROM tts_voices v WHERE v.provider_id=t.provider_id AND v.voice_key=t.voice_key AND v.model_key IN ('',t.model_key) AND v.present=1) AS voice_present FROM tts_presets t JOIN tts_models m ON m.provider_id=t.provider_id AND m.model_key=t.model_key JOIN tts_providers p ON p.id=t.provider_id";
use super::adapters::voicestudio as vs;
fn saved(r: &SqliteRow) -> Result<Value, ApiError> {
    Ok(vs::stored(
        r.get("provider_kind"),
        r.get("model_key"),
        serde_json::from_str(r.get("options_json")).map_err(internal)?,
    ))
}
fn view(r: &SqliteRow) -> Result<Value, ApiError> {
    let raw = saved(r)?;
    let schema = schema::model(r)?;
    let normalized = schema::validate(&schema, &raw);
    let valid_options = normalized.is_ok();
    let options = normalized.map(Value::Object).unwrap_or(raw);
    let summary = schema
        .fields
        .iter()
        .filter(|f| {
            matches!(f.key.as_str(), "speed" | "emotion")
                || options
                    .get(&f.key)
                    .is_some_and(|v| !super::queue::identity::same_options(v, &f.default))
        })
        .filter_map(|f| {
            options.get(&f.key).map(|v| {
                let value = v
                    .as_str()
                    .map(|s| {
                        f.choices
                            .iter()
                            .find(|c| c.value == s)
                            .map_or(s, |c| c.label.as_str())
                            .to_owned()
                    })
                    .unwrap_or_else(|| v.to_string());
                format!("{} {}", f.label, value)
            })
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let mut capabilities: Value =
        serde_json::from_str(r.get("capabilities_json")).map_err(internal)?;
    if r.get::<&str, _>("provider_kind") == "voicestudio" {
        capabilities["languages"] = json!(super::adapters::voicestudio::languages(&schema));
    }
    if r.get::<&str, _>("provider_kind") == "voicestudio"
        && r.get::<&str, _>("model_key") == "indextts2"
    {
        capabilities["engine_switch_cost_ms"] = json!(60000);
    }
    let mut v = json!({"id":r.get::<&str,_>("id"),"provider_id":r.get::<&str,_>("provider_id"),"model_id":r.get::<&str,_>("model_id"),"model_key":r.get::<&str,_>("model_key"),"voice_key":r.get::<&str,_>("voice_key"),"options":options,"name":r.get::<&str,_>("name"),"note":r.get::<&str,_>("note"),"enabled":r.get::<bool,_>("enabled"),"is_site_default":r.get::<bool,_>("is_site_default"),"sort_order":r.get::<i64,_>("sort_order"),"version":r.get::<i64,_>("version"),"book_only":r.get::<Option<&str>,_>("migration_book_id").is_some(),"available":available(r)&&valid_options&&vs::voice_allowed(r.get("provider_kind"),r.get("model_key"),r.get("voice_key")),"provider_label":r.get::<&str,_>("provider_label"),"provider_kind":r.get::<&str,_>("provider_kind"),"provider_health":r.get::<&str,_>("provider_health"),"model_display_name":r.get::<&str,_>("model_display_name"),"voice_display_name":r.get::<&str,_>("voice_display_name"),"voice_language":r.get::<Option<&str>,_>("voice_language"),"voice_gender":r.get::<Option<&str>,_>("voice_gender"),"summary":summary,"capabilities":capabilities,"demo":null});
    vs::annotate(&mut v, r.get("provider_kind"), r.get("model_key"));
    Ok(v)
}
fn available(r: &SqliteRow) -> bool {
    r.get::<bool, _>("provider_enabled")
        && r.get::<bool, _>("model_present")
        && r.get::<bool, _>("voice_present")
}
pub(crate) async fn effective_default(
    c: &mut SqliteConnection,
) -> Result<Option<SqliteRow>, ApiError> {
    let ranked = sqlx::query(&format!("{SELECT} WHERE t.enabled=1 AND t.migration_book_id IS NULL AND p.enabled=1 AND m.present=1 AND EXISTS(SELECT 1 FROM tts_voices v WHERE v.provider_id=t.provider_id AND v.voice_key=t.voice_key AND v.present=1 AND v.model_key IN ('',t.model_key)) ORDER BY t.is_site_default DESC,p.created_at_ms,p.id,t.sort_order,t.id"))
        .fetch_all(c).await.map_err(internal)?;
    for candidate in ranked {
        if !vs::voice_allowed(
            candidate.get("provider_kind"),
            candidate.get("model_key"),
            candidate.get("voice_key"),
        ) {
            continue;
        }
        let options = saved(&candidate)?;
        if schema::validate(&schema::model(&candidate)?, &options).is_ok() {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}
pub(crate) async fn owned_default(
    c: &mut SqliteConnection,
    id: &str,
    book: &str,
) -> Result<Value, ApiError> {
    match resolve(c, id, Some(book)).await {
        Ok(_) => view(&row(c, id).await?),
        Err(e) if matches!(e.code(), "VALIDATION_FAILED" | "NOT_FOUND") => Ok(Value::Null),
        Err(e) => Err(e),
    }
}
async fn row(c: &mut SqliteConnection, id: &str) -> Result<SqliteRow, ApiError> {
    sqlx::query(&format!("{SELECT} WHERE t.id=?"))
        .bind(id)
        .fetch_optional(c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
async fn admin_row(c: &mut SqliteConnection, id: &str) -> Result<SqliteRow, ApiError> {
    let r = row(c, id).await?;
    if r.get::<Option<&str>, _>("migration_book_id").is_some() {
        return Err(missing());
    }
    Ok(r)
}
fn condition(h: &HeaderMap, r: &SqliteRow) -> Result<(), ApiError> {
    super::routes::condition(h, r.get("version"))
}
async fn admin<'a>(
    s: &'a TtsState,
    h: &HeaderMap,
) -> Result<(sqlx::Transaction<'a, sqlx::Sqlite>, String), ApiError> {
    let mut tx = s
        .auth
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let u = require_admin_in(&mut tx, h, RequestId, true).await?;
    Ok((tx, u.id))
}
async fn grouped(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    crate::admin::users::require_admin(&s.auth, &h, RequestId, false).await?;
    let mut tx = s.auth.pool.begin().await.map_err(internal)?;
    super::routes::provider(&mut tx, &id).await?;
    let models = sqlx::query(
        "SELECT * FROM tts_models WHERE provider_id=? ORDER BY sort_order,model_key,id",
    )
    .bind(&id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut groups = Vec::new();
    for m in models {
        let rows=sqlx::query(&format!("{SELECT} WHERE t.provider_id=? AND t.model_key=? AND t.migration_book_id IS NULL ORDER BY t.sort_order,t.created_at_ms,t.id")).bind(&id).bind(m.get::<&str,_>("model_key")).fetch_all(&mut *tx).await.map_err(internal)?;
        let presets = rows.iter().map(view).collect::<Result<Vec<_>, _>>()?;
        groups.push(json!({"model_key":m.get::<&str,_>("model_key"),"display_name":m.get::<&str,_>("display_name"),"present":m.get::<bool,_>("present"),"presets":presets}));
    }
    Ok(Json(json!({"items":groups})))
}
async fn list(State(s): State<TtsState>, _: Authenticated) -> Result<Json<Value>, ApiError> {
    let mut tx = s.auth.pool.begin().await.map_err(internal)?;
    let rows=sqlx::query(&format!("{SELECT} WHERE t.enabled=1 AND t.migration_book_id IS NULL AND p.enabled=1 AND m.present=1 ORDER BY p.created_at_ms,p.id,t.sort_order,t.id")).fetch_all(&mut *tx).await.map_err(internal)?;
    let mut items = Vec::new();
    for r in rows.iter().filter(|r| available(r)) {
        let mut v = view(r)?;
        if v["available"] != true {
            continue;
        }
        let options = saved(r)?;
        match super::demo::settings_demo(
            &mut tx,
            r.get("model_id"),
            r.get("voice_key"),
            &options,
            s.files.as_deref(),
        )
        .await
        {
            Ok(demo) => v["demo"] = demo,
            Err(e) if e.code() == "VALIDATION_FAILED" => {}
            Err(e) => return Err(e),
        }
        items.push(v);
    }
    Ok(Json(json!({"items":items})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    provider_id: String,
    model_key: String,
    voice_key: String,
    options: Value,
    #[serde(default)]
    name: String,
    #[serde(default)]
    note: String,
    #[serde(default = "yes")]
    enabled: bool,
}
fn yes() -> bool {
    true
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default, deserialize_with = "super::routes::non_null")]
    provider_id: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    model_key: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    voice_key: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    options: Option<Value>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    name: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    note: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    enabled: Option<bool>,
}
async fn validate(
    c: &mut SqliteConnection,
    input: &Input,
    exclude: Option<&str>,
    configuration: bool,
) -> Result<String, ApiError> {
    if !super::routes::name(&input.name, 40)
        || input.note.chars().count() > 60
        || input.note.chars().any(char::is_control)
    {
        return Err(invalid().with_field_errors(vec![schema::FieldError {
            key: "name".into(),
            message: "名称须为 1–40 字，说明最多 60 字。",
        }]));
    }
    let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_presets WHERE migration_book_id IS NULL AND lower(name)=lower(?) AND (? IS NULL OR id<>?))").bind(input.name.trim()).bind(exclude).bind(exclude).fetch_one(&mut *c).await.map_err(internal)?;
    if exists {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "PRESET_NAME_TAKEN",
            "这个预设名称已经存在",
            RequestId,
        )
        .with_field_errors(vec![schema::FieldError {
            key: "name".into(),
            message: "这个预设名称已经存在。",
        }]));
    }
    if !configuration {
        return Ok(input.options.to_string());
    }
    let m =
        sqlx::query("SELECT m.*,p.kind AS provider_kind FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id WHERE m.provider_id=? AND m.model_key=? AND m.present=1 AND p.kind!='factory'")
            .bind(&input.provider_id)
            .bind(&input.model_key)
            .fetch_optional(&mut *c)
            .await
            .map_err(internal)?
            .ok_or_else(invalid)?;
    let voice:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_voices WHERE provider_id=? AND model_key IN ('',?) AND voice_key=? AND present=1)").bind(&input.provider_id).bind(&input.model_key).bind(&input.voice_key).fetch_one(&mut *c).await.map_err(internal)?;
    if !voice || !vs::voice_allowed(m.get("provider_kind"), &input.model_key, &input.voice_key) {
        return Err(invalid().with_field_errors(vec![schema::FieldError {
            key: "voice_key".into(),
            message: "请选择这个模型可用的声音。",
        }]));
    }
    let schema = schema::model(&m)?;
    Ok(Value::Object(
        schema::validate(&schema, &input.options)
            .map_err(|e| schema::model_error(m.get("provider_kind"), e))?,
    )
    .to_string())
}
async fn insert(c: &mut SqliteConnection, input: &Input) -> Result<Value, ApiError> {
    let options = validate(c, input, None, true).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = crate::auth::now_ms();
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,note,enabled,sort_order,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,(SELECT coalesce(max(sort_order),0)+1 FROM tts_presets WHERE provider_id=? AND migration_book_id IS NULL),?,?)").bind(&id).bind(&input.provider_id).bind(&input.model_key).bind(&input.voice_key).bind(options).bind(input.name.trim()).bind(input.note.trim()).bind(input.enabled).bind(&input.provider_id).bind(now).bind(now).execute(&mut *c).await.map_err(internal)?;
    repair_default(c).await?;
    view(&row(c, &id).await?)
}
async fn create(
    State(s): State<TtsState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Input>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, _) = admin(&s, &h).await?;
    let v = insert(&mut tx, &input).await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(v)))
}
async fn edit(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Edit>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, _) = admin(&s, &h).await?;
    let old = admin_row(&mut tx, &id).await?;
    condition(&h, &old)?;
    if old.get::<Option<&str>, _>("migration_book_id").is_some() {
        return Err(invalid());
    }
    let configuration =
        input.model_key.is_some() || input.voice_key.is_some() || input.options.is_some();
    let switched = old.get::<&str, _>("provider_kind") == "voicestudio"
        && input
            .model_key
            .as_deref()
            .is_some_and(|k| k != old.get::<&str, _>("model_key"));
    let options = if switched {
        let defaults: String = sqlx::query_scalar(
            "SELECT default_options_json FROM tts_models WHERE provider_id=? AND model_key=?",
        )
        .bind(old.get::<&str, _>("provider_id"))
        .bind(&input.model_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(invalid)?;
        let mut target = vs::defaults(
            input.model_key.as_deref().ok_or_else(invalid)?,
            serde_json::from_str(&defaults).map_err(internal)?,
        );
        if let Some(supplied) = input.options {
            // A complete preset edit can clear even an administrator override.
            if input
                .model_key
                .as_deref()
                .is_some_and(|key| vs::engine(key) == vs::Engine::Omni)
            {
                for key in ["num_step", "seed"] {
                    target.as_object_mut().ok_or_else(invalid)?.remove(key);
                }
            }
            target
                .as_object_mut()
                .ok_or_else(invalid)?
                .extend(supplied.as_object().ok_or_else(invalid)?.clone());
        }
        target
    } else {
        input.options.unwrap_or(saved(&old)?)
    };
    let input = Input {
        provider_id: input.provider_id.unwrap_or_else(|| old.get("provider_id")),
        model_key: input.model_key.unwrap_or_else(|| old.get("model_key")),
        voice_key: input.voice_key.unwrap_or_else(|| old.get("voice_key")),
        options,
        name: input.name.unwrap_or_else(|| old.get("name")),
        note: input.note.unwrap_or_else(|| old.get("note")),
        enabled: input.enabled.unwrap_or(old.get("enabled")),
    };
    // A provider is the conditional-write/order boundary; moving across providers
    // would bypass its version and is deliberately rejected.
    if input.provider_id != old.get::<&str, _>("provider_id") {
        return Err(invalid());
    }
    let options = validate(&mut tx, &input, Some(&id), configuration).await?;
    let options = if configuration {
        options
    } else {
        old.get::<String, _>("options_json")
    };
    sqlx::query("UPDATE tts_presets SET model_key=?,voice_key=?,options_json=?,name=?,note=?,enabled=?,is_site_default=CASE WHEN ? THEN is_site_default ELSE 0 END,version=version+1,updated_at_ms=? WHERE id=?").bind(&input.model_key).bind(&input.voice_key).bind(options).bind(input.name.trim()).bind(input.note.trim()).bind(input.enabled).bind(input.enabled).bind(crate::auth::now_ms()).bind(&id).execute(&mut *tx).await.map_err(internal)?;
    repair_default(&mut tx).await?;
    let v = view(&row(&mut tx, &id).await?)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
pub(crate) async fn repair_default(c: &mut SqliteConnection) -> Result<(), ApiError> {
    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_presets WHERE is_site_default=1 AND enabled=1 AND migration_book_id IS NULL)").fetch_one(&mut *c).await.map_err(internal)?;
    if !valid {
        sqlx::query("UPDATE tts_presets SET is_site_default=1,version=version+1 WHERE id=(SELECT t.id FROM tts_presets t JOIN tts_providers p ON p.id=t.provider_id JOIN tts_models m ON m.provider_id=t.provider_id AND m.model_key=t.model_key WHERE t.enabled=1 AND t.migration_book_id IS NULL ORDER BY (p.enabled AND m.present AND EXISTS(SELECT 1 FROM tts_voices v WHERE v.provider_id=t.provider_id AND v.voice_key=t.voice_key AND v.present=1 AND v.model_key IN ('',t.model_key))) DESC,p.created_at_ms,p.id,t.sort_order,t.id LIMIT 1)").execute(c).await.map_err(internal)?;
    }
    Ok(())
}
async fn duplicate(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, _) = admin(&s, &h).await?;
    let r = admin_row(&mut tx, &id).await?;
    condition(&h, &r)?;
    let base = r.get::<&str, _>("name");
    let mut n = 1;
    let name = loop {
        let suffix = if n == 1 {
            "（副本）".to_owned()
        } else {
            format!("（副本 {n}）")
        };
        let name = format!(
            "{}{}",
            base.chars()
                .take(40 - suffix.chars().count())
                .collect::<String>(),
            suffix
        );
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_presets WHERE migration_book_id IS NULL AND lower(name)=lower(?))",
        )
        .bind(&name)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if !exists {
            break name;
        }
        n += 1;
    };
    let v = insert(
        &mut tx,
        &Input {
            provider_id: r.get("provider_id"),
            model_key: r.get("model_key"),
            voice_key: r.get("voice_key"),
            options: saved(&r)?,
            name,
            note: r.get("note"),
            enabled: false,
        },
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(v)))
}
async fn site_default(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, _) = admin(&s, &h).await?;
    let r = admin_row(&mut tx, &id).await?;
    condition(&h, &r)?;
    if !available(&r)
        || !r.get::<bool, _>("enabled")
        || r.get::<Option<&str>, _>("migration_book_id").is_some()
    {
        return Err(invalid());
    }
    if r.get::<&str, _>("provider_kind") == "voicestudio" {
        resolve(&mut tx, &id, None).await?;
    }
    sqlx::query("UPDATE tts_presets SET is_site_default=0,version=version+1 WHERE is_site_default=1 AND id<>?").bind(&id).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query("UPDATE tts_presets SET is_site_default=1,version=version+1 WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let v = view(&row(&mut tx, &id).await?)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    provider_id: String,
    preset_ids: Vec<String>,
    versions: std::collections::HashMap<String, i64>,
}
async fn order(
    State(s): State<TtsState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Order>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, _) = admin(&s, &h).await?;
    super::routes::provider(&mut tx, &input.provider_id).await?;
    let rows = sqlx::query(
        "SELECT id,version,sort_order FROM tts_presets WHERE provider_id=? AND migration_book_id IS NULL",
    )
    .bind(&input.provider_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let unique: std::collections::HashSet<_> = input.preset_ids.iter().collect();
    if unique.len() != rows.len()
        || input.preset_ids.len() != rows.len()
        || input.versions.len() != rows.len()
    {
        return Err(invalid());
    }
    let mut slots: Vec<i64> = rows.iter().map(|r| r.get("sort_order")).collect();
    slots.sort_unstable();
    if slots.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid());
    }
    for r in rows {
        let id = r.get::<String, _>("id");
        if !unique.contains(&id) {
            return Err(invalid());
        }
        if input.versions.get(&id) != Some(&r.get::<i64, _>("version")) {
            return Err(ApiError::new(
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
                "预设已更新，请刷新后重试。",
                RequestId,
            ));
        }
    }
    for (i, id) in input.preset_ids.iter().enumerate() {
        sqlx::query(
            "UPDATE tts_presets SET sort_order=?,version=version+1,updated_at_ms=? WHERE id=? AND sort_order<>?",
        )
        .bind(slots[i])
        .bind(crate::auth::now_ms())
        .bind(id)
        .bind(slots[i])
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Delete {
    #[serde(default)]
    pub(crate) confirm: bool,
    pub(crate) affected_books: Option<i64>,
}
async fn remove(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictQuery(input): StrictQuery<Delete>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, _) = admin(&s, &h).await?;
    let r = admin_row(&mut tx, &id).await?;
    condition(&h, &r)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM book_tts_defaults WHERE preset_id=?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    if (count > 0 && !input.confirm) || (input.confirm && input.affected_books != Some(count)) {
        return Ok(Json(json!({"deleted":false,"affected_books":count})));
    }
    let affected: Vec<String> =
        sqlx::query_scalar("SELECT book_id FROM book_tts_defaults WHERE preset_id=?")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
    sqlx::query("DELETE FROM tts_presets WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    repair_default(&mut tx).await?;
    sqlx::query("DELETE FROM book_tts_defaults WHERE book_id IN (SELECT value FROM json_each(?))")
        .bind(serde_json::to_string(&affected).map_err(internal)?)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"deleted":true,"affected_books":count})))
}
pub(crate) async fn resolve(
    c: &mut SqliteConnection,
    id: &str,
    book: Option<&str>,
) -> Result<(SqliteRow, String, String, String), ApiError> {
    resolve_version(c, id, book, None).await
}
pub(crate) async fn resolve_version(
    c: &mut SqliteConnection,
    id: &str,
    book: Option<&str>,
    expected_version: Option<i64>,
) -> Result<(SqliteRow, String, String, String), ApiError> {
    let r = authorized(c, id, book).await?;
    if expected_version.is_some_and(|v| v != r.get::<i64, _>("version")) {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "预设已更新，请确认当前设置后重试。",
            RequestId,
        ));
    }
    let voice = r.get::<String, _>("voice_key");
    let name = r.get("name");
    let options = saved(&r)?;
    let (m, options) =
        super::queue::resolve_present(c, r.get("model_id"), &voice, &options).await?;
    Ok((m, voice, options, name))
}
async fn preview(
    State(s): State<TtsState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Input>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, u) = admin(&s, &h).await?;
    // Preview deliberately does not require a unique or saved name.
    let m: String =
        sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? AND model_key=?")
            .bind(&input.provider_id)
            .bind(&input.model_key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(invalid)?;
    let (v, new) = super::demo::enqueue_present(
        &mut tx,
        &u,
        &m,
        &input.voice_key,
        &input.options,
        s.files.as_deref(),
        false,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok((
        if new {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(v),
    ))
}
async fn demo(
    State(s): State<TtsState>,
    Path(id): Path<String>,
    _: Authenticated,
) -> Result<Json<Value>, ApiError> {
    let mut tx = s.auth.pool.begin().await.map_err(internal)?;
    let (m, voice, options, _) = resolve(&mut tx, &id, None).await?;
    Ok(Json(
        super::demo::settings_demo(
            &mut tx,
            m.get("id"),
            &voice,
            &serde_json::from_str(&options).map_err(internal)?,
            s.files.as_deref(),
        )
        .await?,
    ))
}

async fn authorized(
    c: &mut SqliteConnection,
    id: &str,
    book: Option<&str>,
) -> Result<SqliteRow, ApiError> {
    let r = row(c, id).await?;
    let special = r.get::<Option<&str>, _>("migration_book_id");
    let book_default = if let (Some(bound), Some(book)) = (special, book) {
        bound == book
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM book_tts_defaults WHERE book_id=? AND preset_id=?)",
            )
            .bind(book)
            .bind(id)
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?
    } else {
        false
    };
    if special.is_some() && !book_default {
        return Err(missing());
    }
    if !available(&r) || (!r.get::<bool, _>("enabled") && !book_default) {
        return Err(invalid());
    }
    Ok(r)
}

// A frozen clone still needs a live preset grant. A schema upgrade alone
// must not revoke that grant, and no live parameters enter the old job.
pub(crate) async fn grant_model(
    c: &mut SqliteConnection,
    id: &str,
    book: Option<&str>,
    legacy: bool,
) -> Result<String, ApiError> {
    if legacy {
        let r = authorized(c, id, book).await?;
        if r.get::<&str, _>("provider_kind") == "voicestudio"
            && schema::validate(
                &vs::frozen_schema(r.get("model_key"), true),
                &serde_json::from_str(r.get("options_json")).map_err(internal)?,
            )
            .is_ok()
        {
            return Ok(r.get("model_id"));
        }
    }
    Ok(resolve(c, id, book).await?.0.get("id"))
}
