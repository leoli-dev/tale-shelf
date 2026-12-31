//! 按所有者限定生成与队列控制权限。
mod automatic_review;
pub(crate) mod batches;
pub(crate) mod cloning;
pub(crate) mod factory;
mod history;
pub(crate) mod identity;
pub(crate) mod local;
pub(in crate::tts) mod pending;
pub(crate) mod quality;
pub(crate) mod recovery;
#[cfg(test)]
mod tests;
pub(crate) mod views;
use super::reading_ai::automatic;
use super::{schema, Capabilities, ProviderKind, TtsAdapter};
use crate::{
    http::{ApiError, RequestId, StrictJson},
    library::{begin, internal, invalid, missing, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection};
/// `POST /sections/{id}/generate` 接受的 JSON 请求体上限，
/// 包含一份 16 MiB 的语音工厂配置和字段、结尾等开销。详见 OpenAPI。
pub(crate) const FACTORY_GENERATE_BODY_LIMIT: usize = 17 * 1024 * 1024;
/// `PUT /queue/order` 接受的 JSON 请求体上限，容纳整书大批量重排时的 `job_ids`。
pub(crate) const QUEUE_ORDER_BODY_LIMIT: usize = 1024 * 1024;
pub fn routes(state: LibraryState) -> Router {
    routes_with_exceptions(
        state,
        std::env::var("TALESHELF_TTS_ALLOW_HTTP_HOSTS").unwrap_or_default(),
    )
}
pub(crate) fn routes_with_exceptions(state: LibraryState, exceptions: String) -> Router {
    Router::new()
        .route(
            "/api/v1/books/{id}/generate-batch/preview",
            post(batches::preview),
        )
        .route("/api/v1/books/{id}/generate-batch", post(batches::submit))
        .route("/api/v1/batches/{id}/{action}", post(batches::control))
        .layer(axum::extract::DefaultBodyLimit::max(256 * 1024))
        // Factory configuration may be up to 16 MiB; keep the shared 64 KiB
        // JSON cap for every other route and give this route one explicit cap.
        .route(
            "/api/v1/sections/{id}/generate",
            post(generate).layer(axum::extract::DefaultBodyLimit::max(
                FACTORY_GENERATE_BODY_LIMIT,
            )),
        )
        .route("/api/v1/narration-reviews", get(pending::list))
        .route(
            "/api/v1/narration-reviews/{id}/listen",
            post(pending::listen),
        )
        .route(
            "/api/v1/narration-reviews/{id}/finish",
            post(pending::finish),
        )
        .route(
            "/api/v1/narration-reviews/{id}/originals",
            post(pending::originals),
        )
        .route(
            "/api/v1/narration-reviews/{id}/{part}",
            post(pending::decide),
        )
        .route(
            "/api/v1/narration-reviews/{id}/{part}/{attempt}/{digest}",
            get(pending::preview),
        )
        .route("/api/v1/tts/clone-models", get(cloning::list))
        .route(
            "/api/v1/jobs/{id}/narration",
            get(automatic_review::report).post(automatic_review::accept),
        )
        .route(
            "/api/v1/jobs/{id}/narration/resolve",
            post(pending::resolve),
        )
        .route(
            "/api/v1/jobs/{id}/narration/{digest}/preview",
            get(automatic_review::audio),
        )
        .route("/api/v1/jobs/{id}/quality/recovery", post(recovery::decide))
        .route("/api/v1/jobs/audio/{id}/check", post(local::start))
        .route("/api/v1/jobs/quality-policy", get(quality::policy))
        .route(
            "/api/v1/jobs/{id}/quality",
            get(quality::status).post(quality::decide),
        )
        .route(
            "/api/v1/jobs/{id}/quality/{digest}/preview",
            get(quality::audio),
        )
        .route("/api/v1/queue", get(queue))
        .route("/api/v1/jobs/history", get(history::history))
        .route("/api/v1/jobs/filters", get(history::filters))
        .route("/api/v1/jobs/{id}", get(job))
        .route("/api/v1/jobs/{id}/{action}", post(control))
        .route(
            "/api/v1/queue/order",
            put(order).layer(axum::extract::DefaultBodyLimit::max(QUEUE_ORDER_BODY_LIMIT)),
        )
        .route("/api/v1/queue/{action}", post(queue_control))
        .layer(axum::Extension(batches::AdmissionFlights::default()))
        .layer(axum::Extension(exceptions))
        .with_state(state)
}
#[derive(Deserialize)]
#[serde(try_from = "SelectionInput")]
pub struct Generate {
    pub(crate) expected_version: Option<i64>,
    pub(crate) preset_id: Option<String>,
    pub(crate) model_id: String,
    pub(crate) voice_key: String,
    pub(crate) options: Value,
    pub(crate) options_supplied: bool,
    pub(crate) reference_voice_id: Option<String>,
}
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct SelectionInput {
    #[serde(default, deserialize_with = "super::routes::non_null")]
    pub(crate) preset_id: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    pub(crate) model_id: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    pub(crate) voice_key: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    pub(crate) options: Option<Value>,
    // Field presence is significant for `PUT /books/{id}/tts-defaults`:
    // only a legacy mixed default preserves an omitted reference. Explicit null clears it.
    // Generation endpoints collapse both to "no reference voice", matching
    // the OpenAPI contract (type: ["string", "null"]).
    #[serde(default, deserialize_with = "super::routes::option_field")]
    pub(crate) reference_voice_id: Option<Option<String>>,
}
impl TryFrom<SelectionInput> for Generate {
    type Error = &'static str;
    fn try_from(v: SelectionInput) -> Result<Self, Self::Error> {
        let reference = v.reference_voice_id.flatten();
        match (v.preset_id, v.model_id, v.voice_key, v.options) {
            (Some(p), None, None, None) if !p.is_empty() => {
                // The contract declares minLength:1 for reference_voice_id, so
                // an empty string is a validation failure (422) — not a missing
                // reference that require_reference would later report as 404.
                // This single gate covers generate, generate-batch and
                // tts-defaults, because all three construct through here.
                if reference.as_deref() == Some("") {
                    return Err("参考声音 ID 不能为空字符串");
                }
                Ok(Self {
                    expected_version: None,
                    preset_id: Some(p),
                    model_id: String::new(),
                    voice_key: String::new(),
                    options: empty_options(),
                    options_supplied: false,
                    reference_voice_id: reference,
                })
            }
            (None, Some(model_id), None, options)
                if !model_id.is_empty() && reference.as_ref().is_some_and(|id| !id.is_empty()) =>
            {
                let supplied = options.is_some();
                let options = options.unwrap_or_else(empty_options);
                if !options.is_object() {
                    return Err("生成设置须为对象");
                }
                Ok(Self {
                    expected_version: None,
                    preset_id: None,
                    model_id,
                    voice_key: String::new(),
                    options,
                    options_supplied: supplied,
                    reference_voice_id: reference,
                })
            }
            _ => Err("请选择预设或个人参考声音和模型"),
        }
    }
}
pub(crate) fn preset_version(headers: &HeaderMap) -> Result<Option<i64>, ApiError> {
    version_header(headers, "x-preset-version")
}
pub(crate) fn selection_version(
    headers: &HeaderMap,
    preset: bool,
) -> Result<Option<i64>, ApiError> {
    let p = preset_version(headers)?;
    let r = version_header(headers, "x-reference-version")?;
    if preset && r.is_some() || !preset && p.is_some() {
        return Err(invalid());
    }
    Ok(if preset { p } else { r })
}
fn version_header(headers: &HeaderMap, key: &str) -> Result<Option<i64>, ApiError> {
    let mut values = headers.get_all(key).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid());
    }
    let value = value.to_str().map_err(|_| invalid())?;
    if value.is_empty() || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    value.parse::<i64>().map(Some).map_err(|_| invalid())
}
fn empty_options() -> Value {
    json!({})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SectionRequest {
    #[serde(flatten)]
    selection: Generate,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    #[serde(alias = "cosy_auto")]
    narration_auto: Option<automatic::Grant>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    cosy_readings: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    cosy_readings_revision_id: Option<String>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    cosy_seed: Option<i64>,
    #[serde(default, deserialize_with = "super::routes::non_null")]
    cosy_seed_phrases: Option<String>,
    /// 整节规则所依据的正文版本。按位置设置的读音和停顿必须绑定用户实际看到的版本。
    #[serde(default, deserialize_with = "super::routes::non_null")]
    revision_id: Option<String>,
    #[serde(default, deserialize_with = "non_null_vec")]
    readings: Option<Vec<crate::tts::factory::input::Reading>>,
    #[serde(default, deserialize_with = "non_null_vec")]
    breaks: Option<Vec<crate::tts::factory::input::Break>>,
}

// readings/breaks are optional arrays per OpenAPI: omission is distinct from an
// explicit null (which is rejected), and a present empty array still requires
// the observed revision.
fn non_null_vec<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Vec<T>>, D::Error> {
    Vec::<T>::deserialize(d).map(Some)
}

#[derive(Clone, Copy)]
pub(crate) struct PlanRequest<'a> {
    version: &'static str,
    readings: Option<&'a str>,
    seed: Option<i64>,
    seed_phrases: Option<&'a str>,
}

fn requested<'a>(
    h: &HeaderMap,
    readings: Option<&'a str>,
    seed: Option<i64>,
    seed_phrases: Option<&'a str>,
) -> Result<Option<PlanRequest<'a>>, ApiError> {
    use super::planner::{cosy, script, COSY_NARRATION, NARRATION, VERSION};
    let mut values = h.get_all("x-tts-planner").iter();
    let version = match values.next() {
        None if readings.is_none() && seed.is_none() && seed_phrases.is_none() => return Ok(None),
        Some(v) if values.next().is_none() => [VERSION, COSY_NARRATION, NARRATION]
            .into_iter()
            .find(|&version| v == version)
            .ok_or_else(invalid)?,
        _ => return Err(invalid()),
    };
    if let Some(raw) = readings {
        if version != COSY_NARRATION || !script::valid(raw) {
            return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY,"VALIDATION_FAILED",
            "请在有声书 v2 中使用注音，每行一个词，每字对应一个带声调数字的拼音或短横线。请检查重复词、长度和声韵母。",RequestId));
        }
    }
    if seed.is_some_and(|n| version != COSY_NARRATION || !cosy::valid_seed(n)) {
        return Err(invalid());
    }
    if seed_phrases.is_some_and(|raw| version != COSY_NARRATION || raw.chars().count() > 2048) {
        return Err(invalid());
    }
    Ok(Some(PlanRequest {
        version,
        readings,
        seed,
        seed_phrases,
    }))
}

async fn freeze(
    c: &mut SqliteConnection,
    plan: Option<PlanRequest<'_>>,
    m: &sqlx::sqlite::SqliteRow,
    options: &str,
    text: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let Some(plan) = plan else {
        return Ok(None);
    };
    let options: Value = serde_json::from_str(options).map_err(internal)?;
    if m.get::<&str, _>("provider_kind") != "voicestudio" || options["language"] != "zh" {
        return Err(invalid());
    }
    let caps: Capabilities = serde_json::from_str(m.get("capabilities_json")).map_err(internal)?;
    let chunk: i64 = sqlx::query_scalar("SELECT chunk_chars FROM tts_providers WHERE id=?")
        .bind(m.get::<&str, _>("provider_id"))
        .fetch_one(c)
        .await
        .map_err(internal)?;
    let qwen_narration =
        plan.version == super::planner::NARRATION && m.get::<&str, _>("model_key") == "qwen3-tts";
    let policy = super::planner::Policy {
        version: plan.version.into(),
        qwen_simplify: qwen_narration,
        qwen_clock: qwen_narration,
        cosy_readings: plan.readings.map(str::to_owned),
        phrasing: None,
        cosy_seed: plan.seed,
        cosy_seed_ranges: match plan.seed_phrases {
            Some(raw) => super::planner::cosy::seed_ranges(text.ok_or_else(invalid)?, raw)
                .ok_or_else(|| ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "VALIDATION_FAILED",
                    "请逐行填写种子和本节唯一的原文片段，用空格分开。最多 32 行，每个种子须为 0 至 2147483647 之间的整数。",
                    RequestId,
                ))?,
            None => vec![],
        },
        model: m.get("model_key"),
        chunk_chars: chunk.try_into().map_err(|_| invalid())?,
        max_input_chars: caps.max_input_chars as usize,
        rule: caps.count_rule,
    };
    if !policy.supports(m.get("model_key")) {
        return Err(invalid());
    }
    Ok(Some(serde_json::to_string(&policy).map_err(internal)?))
}

struct GenerationIdentity<'a> {
    planner: Option<&'a str>,
    revision: Option<&'a str>,
    provider: &'a str,
    model: &'a str,
    voice: &'a str,
    options: &'a str,
    /// 可选的私有参考声音。同一预设使用不同参考声音属于不同生成任务，用 `IS ?` 正确比较空值。
    reference: Option<&'a str>,
}
async fn ensure_admissible(
    c: &mut SqliteConnection,
    owner: &str,
    identity: GenerationIdentity<'_>,
    exclude: Option<&str>,
) -> Result<(), ApiError> {
    let candidates=sqlx::query("SELECT id,options_json FROM tts_jobs WHERE owner_id=? AND section_revision_id=? AND check_source IS NULL AND provider_id=? AND model_key=? AND voice_key=? AND reference_voice_id IS ? AND planner_json IS ? AND status IN ('queued','running','paused','retry_wait') AND (? IS NULL OR id<>?)").bind(owner).bind(identity.revision).bind(identity.provider).bind(identity.model).bind(identity.voice).bind(identity.reference).bind(identity.planner).bind(exclude).bind(exclude).fetch_all(c).await.map_err(internal)?;
    let options: Value = serde_json::from_str(identity.options).map_err(internal)?;
    for row in candidates {
        let stored: Value = serde_json::from_str(row.get("options_json")).map_err(internal)?;
        if identity::same_options(&stored, &options) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "JOB_EXISTS",
                "同一正文的生成任务已经存在",
                RequestId,
            )
            .with_job_id(row.get::<String, _>("id")));
        }
    }
    Ok(())
}
/// 检查参考声音归属和目标来源的克隆策略，返回保存的声音名称供任务快照使用。
pub(crate) async fn require_reference_for_provider(
    c: &mut SqliteConnection,
    owner: &str,
    provider_id: &str,
    model: &str,
    reference_voice_id: &str,
) -> Result<String, ApiError> {
    let (name, duration_ms) =
        crate::reference_voices::require_reference(c, owner, reference_voice_id).await?;
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM tts_providers WHERE id=?")
        .bind(provider_id)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?;
    if kind.as_deref() == Some("factory") {
        let eligible = sqlx::query(
            "SELECT m.present,m.clone_enabled,p.enabled,p.secret_envelope IS NOT NULL AS has_secret
             FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
             WHERE m.provider_id=? AND m.model_key=? AND p.kind='factory' AND p.enabled=1
               AND p.secret_envelope IS NOT NULL",
        )
        .bind(provider_id)
        .bind(model)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?;
        let model = super::factory::provider::model(model).ok_or_else(cloning::unavailable)?;
        if !eligible.is_some_and(|row| {
            row.get::<bool, _>("present")
                && row.get::<bool, _>("enabled")
                && row.get::<Option<bool>, _>("clone_enabled") == Some(true)
                && row.get::<bool, _>("has_secret")
        }) {
            return Err(cloning::unavailable());
        }
        let row = sqlx::query(
            "SELECT language,transcript,duration_ms FROM reference_voices
             WHERE id=? AND owner_id=?",
        )
        .bind(reference_voice_id)
        .bind(owner)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(crate::reference_voices::reference_missing)?;
        let language: &str = row.get("language");
        let transcript: &str = row.get("transcript");
        let duration: i64 = row.get("duration_ms");
        if language != "zh"
            || !(3000..=30000).contains(&duration)
            || model.transcript_error(transcript).is_some()
        {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "REFERENCE_VOICE_INELIGIBLE",
                "参考声音不符合所选生成来源的克隆要求",
                RequestId,
            ));
        }
        return Ok(name);
    }
    if kind.as_deref() == Some("voicestudio") {
        let r=sqlx::query("SELECT file_sha256,language,transcript FROM reference_voices WHERE id=? AND owner_id=?")
            .bind(reference_voice_id).bind(owner).fetch_one(&mut *c).await.map_err(internal)?;
        let transcript = r.get("transcript");
        let hash = super::worker::reference::content_hash(
            r.get("file_sha256"),
            r.get("language"),
            transcript,
        );
        let engines:Option<String>=sqlx::query_scalar("SELECT engines_json FROM reference_voice_bindings WHERE reference_voice_id=? AND provider_id=? AND content_hash=?")
            .bind(reference_voice_id).bind(provider_id).bind(hash).fetch_optional(&mut *c).await.map_err(internal)?.flatten();
        let engines: Option<Vec<String>> = engines
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(internal)?;
        super::adapters::voicestudio::validate_reference(model, transcript, engines.as_deref())
            .map_err(|message| {
                ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "REFERENCE_VOICE_INELIGIBLE",
                    message,
                    RequestId,
                )
            })?;
    }
    if let Some(kind) = kind
        .as_deref()
        .and_then(|k| serde_json::from_value::<ProviderKind>(json!(k)).ok())
    {
        if let Some(a) = super::registry::adapter(kind) {
            match a.info().reference_voice_policy.duration_window() {
                None => {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "REFERENCE_VOICE_UNSUPPORTED",
                        "所选生成来源不支持参考声音",
                        RequestId,
                    ))
                }
                Some((min_duration_ms, max_duration_ms)) => {
                    let duration = duration_ms.max(0) as u64;
                    if duration < min_duration_ms || duration > max_duration_ms {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "REFERENCE_VOICE_INELIGIBLE",
                            "参考声音时长不满足所选生成来源的克隆要求",
                            RequestId,
                        ));
                    }
                }
            }
        }
    }
    if !kind
        .as_deref()
        .is_some_and(|kind| cloning::supported(kind, model))
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_VOICE_UNSUPPORTED",
            "该模型不支持参考声音，请更换模型。",
            RequestId,
        ));
    }
    let denied:bool=sqlx::query_scalar(
 "SELECT EXISTS(SELECT 1 FROM tts_models WHERE provider_id=? AND model_key=? AND clone_enabled=0)"
 ).bind(provider_id).bind(model).fetch_one(c).await.map_err(internal)?;
    if denied {
        return Err(cloning::unavailable());
    }
    Ok(name)
}
pub(crate) async fn admit(
    c: &mut SqliteConnection,
    user: &str,
    section: &str,
    input: Generate,
) -> Result<String, ApiError> {
    admit_with_policy(c, user, section, input, None).await
}
// The read phase owns no writer reservation. Re-resolve under BEGIN
// IMMEDIATE, including authorization and duplicate checks, before inserting.
struct Admission {
    section: sqlx::sqlite::SqliteRow,
    model: sqlx::sqlite::SqliteRow,
    voice: String,
    options: String,
    preset_name: Option<String>,
    reference: Option<(String, String)>,
    planner: Option<String>,
}

async fn preflight(snapshot: &str, text: String) -> Result<(), ApiError> {
    let policy: super::planner::Policy = serde_json::from_str(snapshot).map_err(internal)?;
    let permit = super::planner::SLOTS.acquire().await.map_err(internal)?;
    let valid = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        policy.plan(&text).map(|_| ())
    })
    .await
    .map_err(internal)?;
    if let Err(code) = valid {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            if code == "COSY_SEED_RANGE" {
                "每个定位片段须位于一个合成块内，每块只可指定一次。请缩短跨块片段或删除重复的种子。"
            } else {
                "无法在当前模型的输入限制内完成分句"
            },
            RequestId,
        ));
    }
    Ok(())
}

async fn check_vox(
    c: &mut SqliteConnection,
    m: &sqlx::sqlite::SqliteRow,
    texts: &[String],
) -> Result<(), ApiError> {
    use super::adapters::voicestudio as vs;
    if m.get::<&str, _>("provider_kind") != "voicestudio"
        || vs::engine(m.get("model_key")) != vs::Engine::Vox
    {
        return Ok(());
    }
    let limit: i64 = sqlx::query_scalar("SELECT chunk_chars FROM tts_providers WHERE id=?")
        .bind(m.get::<&str, _>("provider_id"))
        .fetch_one(c)
        .await
        .map_err(internal)?;
    let caps: super::Capabilities =
        serde_json::from_str(m.get("capabilities_json")).map_err(internal)?;
    for text in texts {
        let spans = super::chunker::chunk(
            text,
            (limit as usize).min(caps.max_input_chars as usize),
            &caps.count_rule,
        )
        .map_err(|_| invalid())?;
        if vs::unsafe_ranges(text, spans) {
            return Err(crate::library::fail(
                StatusCode::UNPROCESSABLE_ENTITY,
                "VALIDATION_FAILED",
                vs::VOX_ERROR,
            ));
        }
    }
    Ok(())
}

async fn prepare_admission(
    c: &mut SqliteConnection,
    user: &str,
    section: &str,
    input: &Generate,
    plan: Option<PlanRequest<'_>>,
) -> Result<Admission, ApiError> {
    let s=sqlx::query("SELECT s.current_revision_id,c.book_id,r.text FROM sections s JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id JOIN section_revisions r ON r.id=s.current_revision_id WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL").bind(section).bind(user).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(missing)?;
    if let Some(id) = &input.reference_voice_id {
        crate::reference_voices::require_reference(c, user, id).await?;
    }
    let (m, voice, options, preset_name) = input.resolve(c, Some(s.get("book_id"))).await?;
    // A reference voice must belong to the requesting account; anything else
    // is indistinguishable from a missing section (404). The provider's
    // declared clone policy is enforced here as well, so an ineligible
    // combination (xAI, or MiniMax below 10 s) never reaches the queue.
    let reference = match &input.reference_voice_id {
        Some(id) => {
            let name = require_reference_for_provider(
                c,
                user,
                m.get("provider_id"),
                m.get("model_key"),
                id,
            )
            .await?;
            input.check_reference_version(c, user).await?;
            Some((id.clone(), name))
        }
        None => None,
    };
    if m.get::<&str, _>("model_key") == "voxcpm2" {
        check_vox(c, &m, &[s.get("text")]).await?;
    }
    let planner = freeze(c, plan, &m, &options, Some(s.get("text"))).await?;

    ensure_admissible(
        c,
        user,
        GenerationIdentity {
            planner: planner.as_deref(),
            revision: Some(s.get("current_revision_id")),
            provider: m.get("provider_id"),
            model: m.get("model_key"),
            voice: &voice,
            options: &options,
            reference: reference.as_ref().map(|(id, _)| id.as_str()),
        },
        None,
    )
    .await?;
    Ok(Admission {
        section: s,
        model: m,
        voice,
        options,
        preset_name,
        reference,
        planner,
    })
}

pub(crate) async fn next_queue_rank(c: &mut SqliteConnection) -> Result<i64, ApiError> {
    sqlx::query_scalar(
        "SELECT max(
            coalesce((SELECT max(queue_rank) FROM tts_jobs), 0),
            coalesce((SELECT max(reserved_rank_end) FROM tts_batches WHERE admission_state='admitting'), 0)
        ) + 1",
    )
    .fetch_one(c)
    .await
    .map_err(internal)
}

async fn admit_with_policy(
    c: &mut SqliteConnection,
    user: &str,
    section: &str,
    input: Generate,
    plan: Option<PlanRequest<'_>>,
) -> Result<String, ApiError> {
    admit_with_policy_at(c, user, section, input, plan, None, "queued").await
}

async fn admit_with_policy_at(
    c: &mut SqliteConnection,
    user: &str,
    section: &str,
    input: Generate,
    plan: Option<PlanRequest<'_>>,
    rank: Option<i64>,
    initial_status: &str,
) -> Result<String, ApiError> {
    let admission = prepare_admission(c, user, section, &input, plan).await?;
    insert_admission_with(c, user, section, input, admission, rank, initial_status).await
}

async fn insert_admission(
    c: &mut SqliteConnection,
    user: &str,
    section: &str,
    input: Generate,
    admission: Admission,
) -> Result<String, ApiError> {
    insert_admission_with(c, user, section, input, admission, None, "queued").await
}

async fn insert_admission_with(
    c: &mut SqliteConnection,
    user: &str,
    section: &str,
    input: Generate,
    admission: Admission,
    rank: Option<i64>,
    initial_status: &str,
) -> Result<String, ApiError> {
    let Admission {
        section: s,
        model: m,
        voice,
        options,
        preset_name,
        reference,
        planner,
    } = admission;
    let enabled = planner.is_some();
    let rank = match rank {
        Some(rank) => rank,
        None => next_queue_rank(c).await?,
    };
    let id = uuid::Uuid::new_v4().to_string();
    let now = crate::auth::now_ms();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms) VALUES(?,?,'section',?,?,?,?,?,?,?,?,?,?,?)").bind(&id).bind(user).bind(s.get::<&str,_>("book_id")).bind(section).bind(s.get::<&str,_>("current_revision_id")).bind(m.get::<&str,_>("provider_id")).bind(m.get::<&str,_>("model_key")).bind(&voice).bind(options).bind(initial_status).bind(rank).bind(now).bind(now).execute(&mut *c).await.map_err(internal)?;
    sqlx::query("UPDATE tts_jobs SET voice_key=?,preset_id=?,preset_name=?,reference_voice_id=?,reference_voice_name=?,reference_version=(SELECT version FROM reference_voices WHERE id=?) WHERE id=?")
        .bind(&voice)
        .bind(&input.preset_id)
        .bind(preset_name)
        .bind(reference.as_ref().map(|(id, _)| id.as_str()))
        .bind(reference.as_ref().map(|(_, name)| name.as_str()))
        .bind(&input.reference_voice_id)
        .bind(&id)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    let caps: Capabilities = serde_json::from_str(m.get("capabilities_json")).map_err(internal)?;
    sqlx::query("UPDATE tts_jobs SET planner_json=?,chars_total=? WHERE id=?")
        .bind(planner)
        .bind(if enabled {
            s.get::<&str, _>("text").chars().count()
        } else {
            super::chunker::count(s.get("text"), &caps.count_rule)
        } as i64)
        .bind(&id)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    Ok(id)
}
pub(crate) async fn resolve_parameters(
    c: &mut SqliteConnection,
    model_id: &str,
    voice_key: &str,
    supplied: &Value,
) -> Result<(sqlx::sqlite::SqliteRow, String), ApiError> {
    resolve_mode(c, model_id, voice_key, supplied, true).await
}
pub(crate) async fn resolve_present(
    c: &mut SqliteConnection,
    model_id: &str,
    voice_key: &str,
    supplied: &Value,
) -> Result<(sqlx::sqlite::SqliteRow, String), ApiError> {
    resolve_mode(c, model_id, voice_key, supplied, false).await
}
async fn resolve_mode(
    c: &mut SqliteConnection,
    model_id: &str,
    voice_key: &str,
    supplied: &Value,
    legacy: bool,
) -> Result<(sqlx::sqlite::SqliteRow, String), ApiError> {
    let m=sqlx::query("SELECT m.*,p.kind AS provider_kind FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id WHERE m.id=? AND m.present=1 AND p.enabled=1 AND p.kind!='factory'").bind(model_id).fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(invalid)?;
    // Only present rows are eligible; a present model-specific row wins over a global row.
    let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_voices WHERE provider_id=? AND voice_key=? AND present=1 AND (model_key='' OR model_key=?))").bind(m.get::<&str,_>("provider_id")).bind(voice_key).bind(m.get::<&str,_>("model_key")).fetch_one(&mut *c).await.map_err(internal)?;
    if !exists
        || !super::adapters::voicestudio::voice_allowed(
            m.get("provider_kind"),
            m.get("model_key"),
            voice_key,
        )
    {
        return Err(invalid());
    }
    let schema = schema::model(&m)?;
    let mut options: Value = if legacy {
        super::adapters::voicestudio::stored(
            m.get("provider_kind"),
            m.get("model_key"),
            serde_json::from_str(m.get("default_options_json")).map_err(internal)?,
        )
    } else {
        json!({})
    };
    let supplied = supplied.as_object().ok_or_else(invalid)?;
    options
        .as_object_mut()
        .ok_or_else(invalid)?
        .extend(supplied.clone());
    let options = Value::Object(
        schema::validate(&schema, &options)
            .map_err(|e| schema::model_error(m.get("provider_kind"), e))?,
    )
    .to_string();
    Ok((m, options))
}
impl Generate {
    pub(crate) async fn check_reference_version(
        &self,
        c: &mut SqliteConnection,
        u: &str,
    ) -> Result<(), ApiError> {
        if self.preset_id.is_none() {
            cloning::check_version(
                c,
                u,
                self.reference_voice_id.as_deref().ok_or_else(invalid)?,
                self.expected_version,
            )
            .await?
        }
        Ok(())
    }
    pub(crate) async fn resolve(
        &self,
        c: &mut SqliteConnection,
        book: Option<&str>,
    ) -> Result<(sqlx::sqlite::SqliteRow, String, String, Option<String>), ApiError> {
        if let Some(id) = &self.preset_id {
            if !self.model_id.is_empty() || !self.voice_key.is_empty() || self.options != json!({})
            {
                return Err(invalid());
            }
            let (m, v, o, n) = super::presets::resolve_version(c, id, book, self.expected_version)
                .await
                .map_err(|e| {
                    if self.reference_voice_id.is_some() && e.code() == "VALIDATION_FAILED" {
                        cloning::unavailable()
                    } else {
                        e
                    }
                })?;
            Ok((m, v, o, Some(n)))
        } else if self.reference_voice_id.is_some()
            && self.voice_key.is_empty()
            && !self.options_supplied
        {
            let (m, options) = cloning::resolve(c, &self.model_id).await?;
            Ok((m, String::new(), options, None))
        } else {
            Err(invalid())
        }
    }
}
async fn replay_generation(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user: &str,
    key: &str,
    bytes: &str,
) -> Result<Option<Response>, ApiError> {
    if let Some((status, body)) =
        crate::http::replay(tx, user, key, bytes.as_bytes(), RequestId).await?
    {
        return Ok(Some(
            (
                StatusCode::from_u16(status).map_err(internal)?,
                [("content-type", "application/json")],
                body,
            )
                .into_response(),
        ));
    }
    Ok(None)
}

// Include the resolved selection even when the client omitted version headers.
async fn selection_stamp(
    c: &mut SqliteConnection,
    m: &sqlx::sqlite::SqliteRow,
    voice: &str,
    options: &str,
    reference: Option<&str>,
    preset: Option<&str>,
    planner: &str,
) -> Result<Value, ApiError> {
    let versions:(i64,Option<i64>,Option<i64>)=sqlx::query_as("SELECT p.version,r.version,t.version FROM tts_providers p LEFT JOIN reference_voices r ON r.id=? LEFT JOIN tts_presets t ON t.id=? WHERE p.id=?")
        .bind(reference).bind(preset).bind(m.get::<&str,_>("provider_id")).fetch_one(c).await.map_err(internal)?;
    Ok(json!([
        m.get::<&str, _>("provider_id"),
        m.get::<&str, _>("id"),
        voice,
        options,
        planner,
        versions
    ]))
}

async fn generate(
    State(s): State<LibraryState>,
    Path(section): Path<String>,
    h: HeaderMap,
    axum::Extension(exceptions): axum::Extension<String>,
    StrictJson(SectionRequest {
        selection: mut input,
        narration_auto,
        cosy_readings,
        cosy_readings_revision_id,
        cosy_seed,
        cosy_seed_phrases,
        revision_id,
        readings,
        breaks,
    }): StrictJson<SectionRequest>,
) -> Result<Response, ApiError> {
    let (mut tx, user) =
        crate::library::begin_checked(&s, &h, !h.contains_key("x-tts-planner"), true).await?;
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?;
    let consent = quality::consent(&h)?;
    let factory_request = input.preset_id.is_none()
        && !input.model_id.is_empty()
        && input.voice_key.is_empty()
        && input.reference_voice_id.is_some()
        && factory::factory_model_row(&mut tx, &input.model_id)
            .await?
            .is_some();
    if factory_request {
        if consent.is_some()
            || h.contains_key("x-tts-planner")
            || narration_auto.is_some()
            || cosy_readings.is_some()
            || cosy_readings_revision_id.is_some()
            || cosy_seed.is_some()
            || cosy_seed_phrases.is_some()
            || revision_id
                .as_deref()
                .is_some_and(|id| id.is_empty() || id.len() > 128)
        {
            return Err(invalid());
        }
        // Positional pronunciation and pauses cannot be applied to another
        // revision: require the observed revision whenever rules are supplied.
        if (readings.is_some() || breaks.is_some()) && revision_id.is_none() {
            return Err(invalid());
        }
        let readings = readings.unwrap_or_default();
        let breaks = breaks.unwrap_or_default();
        let mut bytes = json!({
            "section": section,
            "reference_voice_id": input.reference_voice_id,
            "model_id": input.model_id,
            "voice_key": input.voice_key,
            "options": input.options,
        });
        if let Some(id) = &revision_id {
            bytes["revision_id"] = json!(id);
        }
        if !readings.is_empty() {
            bytes["readings"] = json!(readings);
        }
        if !breaks.is_empty() {
            bytes["breaks"] = json!(breaks);
        }
        let bytes = bytes.to_string();
        if let Some(response) = replay_generation(&mut tx, &user, key, &bytes).await? {
            return Ok(response);
        }
        input.expected_version = selection_version(&h, false)?;
        let current: Option<String> = sqlx::query_scalar(
            "SELECT s.current_revision_id FROM sections s JOIN chapters c ON c.id=s.chapter_id
             JOIN books b ON b.id=c.book_id WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL",
        )
        .bind(&section)
        .bind(&user)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some(current) = current else {
            return Err(missing());
        };
        if let Some(observed) = revision_id.as_deref() {
            if observed != current {
                return Err(ApiError::new(
                    StatusCode::PRECONDITION_FAILED,
                    "VERSION_MISMATCH",
                    "正文已变化，请重新读取",
                    RequestId,
                ));
            }
        }
        let reference_id = input.reference_voice_id.as_deref().ok_or_else(invalid)?;
        let prepared = factory::prepare_factory(
            &mut tx,
            Some(&s.files),
            &exceptions,
            &user,
            &input.model_id,
            reference_id,
            input.expected_version,
            &input.options,
        )
        .await?;
        let id = factory::admit_prepared(
            &mut tx,
            &prepared,
            &user,
            &section,
            revision_id.as_deref(),
            readings,
            breaks,
        )
        .await?;
        let v = views::job(&mut tx, &user, &id).await?;
        use sha2::{Digest, Sha256};
        sqlx::query("INSERT INTO idempotency_keys(user_id,key,request_sha256,response_status,response_body,created_at_ms) VALUES(?,?,?,201,?,?)")
            .bind(&user)
            .bind(key)
            .bind(format!("{:x}", Sha256::digest(bytes.as_bytes())))
            .bind(v.to_string())
            .bind(crate::auth::now_ms())
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        return Ok((StatusCode::CREATED, Json(v)).into_response());
    }
    if readings.is_some() || breaks.is_some() || revision_id.is_some() {
        return Err(invalid());
    }
    let mut bytes = if let Some(id) = &input.preset_id {
        json!({"section":section,"preset_id":id,"model_id":input.model_id,"voice_key":input.voice_key,"options":input.options,"reference_voice_id":input.reference_voice_id}).to_string()
    } else {
        json!({"section":section,"reference_voice_id":input.reference_voice_id,"model_id":input.model_id,"voice_key":input.voice_key,"options":input.options}).to_string()
    };
    if let Some(v) = consent {
        bytes.push_str(&format!(":quality:{v}"));
    }
    let plan = requested(
        &h,
        cosy_readings.as_deref(),
        cosy_seed,
        cosy_seed_phrases.as_deref(),
    )?;
    if let Some(grant) = &narration_auto {
        if consent.is_some() || plan.is_none_or(|p| !super::planner::narration_version(p.version)) {
            return Err(invalid());
        }
        bytes.push_str(":auto:");
        bytes.push_str(&serde_json::to_string(grant).map_err(internal)?);
    }
    if let Some(id) = &cosy_readings_revision_id {
        if cosy_readings.is_none() || id.is_empty() || id.len() > 128 {
            return Err(invalid());
        }
        bytes.push_str(":reading_revision:");
        bytes.push_str(&serde_json::to_string(id).map_err(internal)?);
    }
    if let Some(chosen) = plan {
        bytes.push_str(&format!(":planner:{}", chosen.version));
        if let Some(raw) = chosen.readings {
            bytes.push_str(&serde_json::to_string(raw).map_err(internal)?);
        }
        if let Some(seed) = chosen.seed {
            bytes.push_str(&format!(":cosy_seed:{seed}"));
        }
        if let Some(raw) = chosen.seed_phrases {
            bytes.push_str(":cosy_seed_phrases:");
            bytes.push_str(&serde_json::to_string(raw).map_err(internal)?);
        }
    }
    if let Some(response) = replay_generation(&mut tx, &user, key, &bytes).await? {
        return Ok(response);
    }
    input.expected_version = selection_version(&h, input.preset_id.is_some())?;
    let mut admission = prepare_admission(&mut tx, &user, &section, &input, plan).await?;
    if cosy_readings_revision_id
        .as_deref()
        .is_some_and(|rev| rev != admission.section.get::<&str, _>("current_revision_id"))
    {
        return Err(super::reading_ai::stale());
    }
    if let Some(policy) = &admission.planner {
        let stamp = selection_stamp(
            &mut tx,
            &admission.model,
            &admission.voice,
            &admission.options,
            input.reference_voice_id.as_deref(),
            input.preset_id.as_deref(),
            policy,
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        preflight(policy, admission.section.get("text")).await?;
        let (write, owner) = begin(&s, &h, true).await?;
        tx = write;
        if user != owner {
            return Err(missing());
        }
        if let Some(response) = replay_generation(&mut tx, &user, key, &bytes).await? {
            return Ok(response);
        }
        let live = prepare_admission(&mut tx, &user, &section, &input, plan).await?;
        if live.section.get::<&str, _>("current_revision_id")
            != admission.section.get::<&str, _>("current_revision_id")
            || live.section.get::<&str, _>("book_id") != admission.section.get::<&str, _>("book_id")
            || selection_stamp(
                &mut tx,
                &live.model,
                &live.voice,
                &live.options,
                input.reference_voice_id.as_deref(),
                input.preset_id.as_deref(),
                live.planner.as_deref().ok_or_else(invalid)?,
            )
            .await?
                != stamp
        {
            return Err(invalid());
        }
        admission = live;
    }
    let revision: String = admission.section.get("current_revision_id");
    let id = insert_admission(&mut tx, &user, &section, input, admission).await?;
    if let Some(grant) = &narration_auto {
        automatic::enroll(&mut tx, &id, grant, &revision).await?;
    } else {
        crate::tts::reading_ai::workflow::check_required(&mut tx, &id).await?;
    }
    quality::enroll(&mut tx, &id, consent).await?;
    let v = views::job(&mut tx, &user, &id).await?;
    use sha2::{Digest, Sha256};
    sqlx::query("INSERT INTO idempotency_keys(user_id,key,request_sha256,response_status,response_body,created_at_ms) VALUES(?,?,?,201,?,?)").bind(user).bind(key).bind(format!("{:x}",Sha256::digest(bytes.as_bytes()))).bind(v.to_string()).bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}
async fn queue(
    State(s): State<LibraryState>,
    h: HeaderMap,
    query: Result<axum::extract::Query<history::Scope>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    let axum::extract::Query(scope) = query.map_err(|_| history::invalid_query())?;
    let mut view = views::queue(&mut tx, &u).await?;
    history::filter_queue(&mut view, &scope);
    Ok(Json(view))
}
async fn job(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, false).await?;
    Ok(Json(views::job(&mut tx, &u, &id).await?))
}
pub(crate) async fn apply_control(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
    action: &str,
) -> Result<(), ApiError> {
    control_job_inner(c, u, id, action, ControlSource::Indirect, None, None).await
}
#[derive(PartialEq)]
pub(crate) enum ControlSource {
    OwnerJob,
    // Internal owner control, bound to the round the caller actually saw.
    FactoryAttempt(i64),
    Admin,
    Indirect,
}

// Keep administrative and bulk controls aligned with the owner's fee warning.
pub(crate) fn owner_confirmation_required(code: Option<&str>) -> bool {
    code.is_some_and(|code| {
        code == "TTS_UNCERTAIN" || code.starts_with("AUTO_") && code != "AUTO_CONNECT"
    })
}

pub(crate) async fn control_job(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
    action: &str,
    source: ControlSource,
) -> Result<(), ApiError> {
    control_job_inner(c, u, id, action, source, None, None).await
}
pub(crate) async fn control_job_request(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
    action: &str,
    attempt_no: Option<i64>,
    files: &crate::files::Files,
) -> Result<(), ApiError> {
    control_job_inner(
        c,
        u,
        id,
        action,
        ControlSource::OwnerJob,
        attempt_no,
        Some(files),
    )
    .await
}
async fn control_job_inner(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
    action: &str,
    source: ControlSource,
    attempt_no: Option<i64>,
    files: Option<&crate::files::Files>,
) -> Result<(), ApiError> {
    let row = sqlx::query("SELECT tts_jobs.*,(SELECT kind FROM tts_providers WHERE id=tts_jobs.provider_id) AS provider_kind FROM tts_jobs WHERE id=? AND owner_id=? AND (kind='section' OR ?)")
        .bind(id)
        .bind(u)
        .bind(source == ControlSource::Admin)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    if row.get::<Option<&str>, _>("provider_kind") == Some("factory") {
        let source = if action == "retry" {
            match source {
                ControlSource::FactoryAttempt(n) => ControlSource::FactoryAttempt(n),
                ControlSource::OwnerJob => {
                    ControlSource::FactoryAttempt(attempt_no.ok_or_else(invalid)?)
                }
                _ => return Err(invalid()),
            }
        } else {
            source
        };
        return factory::control(c, &row, action, source, files).await;
    }
    if matches!(source, ControlSource::FactoryAttempt(_)) {
        return Err(invalid());
    }
    let status: &str = row.get("status");
    // Accepted cancellation is final intent; a late pause is an unchanged 200 response.
    if action == "pause"
        && status == "running"
        && row.get::<Option<&str>, _>("control") == Some("cancel")
    {
        return Ok(());
    }
    let (next, control) = match (action, status) {
        ("pause", "running") => ("running", Some("pause")),
        ("cancel", "running") => ("running", Some("cancel")),
        ("pause", "queued" | "retry_wait") => ("paused", None),
        ("resume", "paused") | ("retry", "failed" | "canceled") => ("queued", None),
        ("cancel", "queued" | "retry_wait" | "paused" | "failed") => ("canceled", None),
        _ => return Err(invalid()),
    };
    if next == "queued"
        && source != ControlSource::OwnerJob
        && owner_confirmation_required(row.get("error_code"))
    {
        return Err(invalid());
    }
    if next == "queued" && quality::blocked(c, id, status).await? {
        return Err(invalid());
    }
    if action == "resume" && row.get::<Option<&str>, _>("error_code") == Some("TTS_UNCERTAIN") {
        sqlx::query("UPDATE tts_job_chunks SET sending=0 WHERE job_id=? AND sending=1")
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
        sqlx::query("UPDATE tts_jobs SET error_code=NULL,error_message=NULL WHERE id=?")
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
    }
    if action == "resume"
        && row.get::<Option<&str>, _>("error_code").is_some_and(|s| {
            matches!(
                s,
                "AUTO_UNCERTAIN"
                    | "AUTO_SYNTHESIS"
                    | "AUTO_MODEL"
                    | "AUTO_OFFLINE"
                    | "AUTO_QUOTA"
                    | "AUTO_CONNECT"
            )
        })
    {
        // Never refund or re-send an ambiguous synthesis. Count that take as
        // consumed and let the owner keep the existing versions for review.
        sqlx::query(
            "UPDATE tts_auto_calls SET result=json_quote('unconfirmed_synthesis')
            WHERE job_id=? AND result IS NULL AND kind IN ('synthesis','second')
            AND EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=? AND profile_id='site-workflow')",
        )
        .bind(id)
        .bind(id)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
        // Only a deliberate single-job resume may resend a model request
        // with unknown outcome. Preserve every completed result.
        sqlx::query("DELETE FROM tts_auto_calls WHERE job_id=? AND result IS NULL AND kind NOT IN ('synthesis','second')
            AND EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=? AND profile_id='site-workflow')")
            .bind(id).bind(id).execute(&mut *c).await.map_err(internal)?;
    }
    let detection = row.get::<Option<&str>, _>("check_source").is_some()
        && sqlx::query_scalar::<_, bool>("SELECT generation=0 FROM tts_quality WHERE job_id=?")
            .bind(id)
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?;
    if detection && action == "retry" {
        return Err(invalid());
    }
    if next == "queued" && !detection {
        cloning::job_allowed(c, &row, None).await?;
    }
    if next == "queued" && !detection && row.get::<&str, _>("provider_kind") == "voicestudio" {
        let options = serde_json::from_str(row.get("options_json")).map_err(internal)?;
        schema::validate(
            &super::adapters::voicestudio::frozen_schema(
                row.get("model_key"),
                row.get::<i64, _>("studio_policy") == 0,
            ),
            &options,
        )
        .map_err(|e| schema::model_error("voicestudio", e))?;
        if row.get::<Option<&str>, _>("reference_voice_id").is_none()
            && super::catalog::private_voice(c, row.get("provider_id"), row.get("voice_key"))
                .await
                .map_err(internal)?
        {
            return Err(invalid());
        }
    }
    if action == "retry" {
        ensure_admissible(
            c,
            u,
            GenerationIdentity {
                planner: row.get("planner_json"),
                revision: row.get("section_revision_id"),
                provider: row.get("provider_id"),
                model: row.get("model_key"),
                voice: row.get("voice_key"),
                options: row.get("options_json"),
                reference: row.get("reference_voice_id"),
            },
            Some(id),
        )
        .await?;
    }
    let now = crate::auth::now_ms();
    sqlx::query("UPDATE tts_jobs SET status=?,control=?,updated_at_ms=?,finished_at_ms=CASE WHEN ?='canceled' THEN ? ELSE NULL END,next_attempt_at_ms=CASE WHEN ? IN ('pause','resume') THEN next_attempt_at_ms ELSE NULL END,error_code=CASE WHEN ?='retry' THEN NULL ELSE error_code END,error_message=CASE WHEN ?='retry' THEN NULL ELSE error_message END,attempts=CASE WHEN ?='retry' THEN 0 ELSE attempts END WHERE id=?").bind(next).bind(control).bind(now).bind(next).bind(now).bind(action).bind(action).bind(action).bind(action).bind(id).execute(&mut *c).await.map_err(internal)?;
    if next == "canceled" {
        sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?")
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
        sqlx::query("UPDATE tts_jobs SET chunks_total=0,chunks_done=0,chars_total=0,chars_done=0 WHERE id=?").bind(id).execute(&mut *c).await.map_err(internal)?;
    }
    if action == "retry" {
        sqlx::query(
            "UPDATE tts_job_chunks SET attempts=0,planner_sends=0,sending=0 WHERE job_id=?",
        )
        .bind(id)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    }
    Ok(())
}
async fn control(
    State(s): State<LibraryState>,
    Path((id, action)): Path<(String, String)>,
    h: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let attempt = if action == "retry" {
        retry_attempt(&body)?
    } else {
        None
    };
    let (mut tx, u) = begin(&s, &h, true).await?;
    control_job_request(&mut tx, &u, &id, &action, attempt, &s.files).await?;
    let v = views::job(&mut tx, &u, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct RetryBody {
    attempt_no: i64,
}
impl<'de> Deserialize<'de> for RetryBody {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = RetryBody;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a RetryBody object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<RetryBody, A::Error> {
                RetryBody::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }
        d.deserialize_map(Object)
    }
}
fn retry_attempt(body: &[u8]) -> Result<Option<i64>, ApiError> {
    let text = std::str::from_utf8(body).map_err(|_| invalid())?;
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match serde_json::from_str::<Option<RetryBody>>(text).map_err(|_| invalid())? {
        None => Ok(None),
        Some(RetryBody { attempt_no }) if attempt_no >= 1 => Ok(Some(attempt_no)),
        Some(_) => Err(invalid()),
    }
}
// Legacy ordering rewrites every owner rank. Unit moves can insert another
// job between a committed prefix and the reserved ranks of its suffix.
// Normalizing tied ranks renumbers *all* owners, including other reservations.
async fn check_rank_reservations(
    c: &mut SqliteConnection,
    owner: Option<&str>,
) -> Result<(), ApiError> {
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM tts_batches WHERE admission_state='admitting'
                       AND (?1 IS NULL OR owner_id=?1))",
    )
    .bind(owner)
    .fetch_one(c)
    .await
    .map_err(internal)?
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BATCH_ORDER_BUSY",
            "批量任务正在加入队列，请稍后再调整顺序。",
            RequestId,
        ));
    }
    Ok(())
}

pub(crate) async fn set_order(
    c: &mut SqliteConnection,
    u: &str,
    ids: &[String],
) -> Result<(), ApiError> {
    check_rank_reservations(c, Some(u)).await?;
    let expected: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM tts_jobs WHERE owner_id=? AND kind='section' AND status IN ('queued','retry_wait','paused')",
    )
    .bind(u)
    .fetch_all(&mut *c)
    .await
    .map_err(internal)?;
    let mut sorted = ids.to_vec();
    sorted.sort();
    let mut want = expected;
    want.sort();
    if sorted != want {
        return Err(invalid());
    }
    for (i, id) in ids.iter().enumerate() {
        sqlx::query("UPDATE tts_jobs SET queue_rank=?,updated_at_ms=? WHERE id=?")
            .bind(i as i64)
            .bind(crate::auth::now_ms())
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OrderScope {
    Standalone,
    Units,
}

// The caller holds the writer transaction through validation, updates and projection.
// Rank slots include every job that can become eligible again, across owners and
// kinds. Completed jobs and terminal demos cannot return. Preserve this global
// rank/created/id order except for the caller's eligible standalone permutation
// within a priority.
async fn set_standalone_order(
    c: &mut SqliteConnection,
    u: &str,
    ids: &[String],
) -> Result<(), ApiError> {
    set_slotted_order(c, u, ids, false).await
}
async fn set_slotted_order(
    c: &mut SqliteConnection,
    u: &str,
    ids: &[String],
    units: bool,
) -> Result<(), ApiError> {
    let rows = sqlx::query("SELECT id,owner_id,kind,batch_id,batch_ordinal,control,status,priority,queue_rank FROM tts_jobs WHERE status IN ('queued','retry_wait','paused','running') OR (kind='section' AND status IN ('failed','canceled')) ORDER BY queue_rank,created_at_ms,id")
        .fetch_all(&mut *c).await.map_err(internal)?;
    let active_rows: Vec<_> = rows
        .iter()
        .filter(|r| {
            r.get::<&str, _>("owner_id") == u
                && r.get::<&str, _>("kind") == "section"
                && matches!(
                    r.get::<&str, _>("status"),
                    "queued" | "retry_wait" | "paused" | "running"
                )
        })
        .collect();
    let mut blocked = std::collections::HashSet::<String>::new();
    let mut batch_priorities = std::collections::HashMap::<String, i64>::new();
    let mut previous = std::collections::HashMap::<String, (i64, usize, i64)>::new();
    let mut positions = std::collections::HashMap::<i64, usize>::new();
    for row in &active_rows {
        let priority = row.get::<i64, _>("priority");
        let position = positions.entry(priority).or_default();
        if let Some(batch) = row.get::<Option<String>, _>("batch_id") {
            let ordinal = row.get::<Option<i64>, _>("batch_ordinal").unwrap_or(0);
            if !matches!(row.get::<&str, _>("status"), "queued" | "retry_wait")
                || row.get::<Option<String>, _>("control").is_some()
            {
                blocked.insert(batch.clone());
            }
            if previous
                .insert(batch.clone(), (priority, *position, ordinal))
                .is_some_and(|(old_priority, old_position, old_ordinal)| {
                    old_priority != priority
                        || old_position + 1 != *position
                        || old_ordinal >= ordinal
                })
            {
                blocked.insert(batch.clone());
            }
            batch_priorities.entry(batch).or_insert(priority);
        }
        *position += 1;
    }
    let own = |r: &&sqlx::sqlite::SqliteRow| {
        r.get::<&str, _>("owner_id") == u
            && r.get::<&str, _>("kind") == "section"
            && if units {
                matches!(r.get::<&str, _>("status"), "queued" | "retry_wait")
                    && r.get::<Option<String>, _>("control").is_none()
                    && r.get::<Option<String>, _>("batch_id")
                        .is_none_or(|batch| !blocked.contains(&batch))
            } else {
                r.get::<Option<String>, _>("batch_id").is_none()
                    && matches!(
                        r.get::<&str, _>("status"),
                        "queued" | "retry_wait" | "paused"
                    )
            }
    };
    let standalone: Vec<_> = rows.iter().filter(own).collect();
    let mut expected: Vec<_> = standalone
        .iter()
        .map(|r| r.get::<String, _>("id"))
        .collect();
    let mut supplied = ids.to_vec();
    expected.sort();
    supplied.sort();
    if supplied != expected {
        return Err(invalid());
    }

    if units {
        let by_id: std::collections::HashMap<&str, &&sqlx::sqlite::SqliteRow> = standalone
            .iter()
            .map(|row| (row.get::<&str, _>("id"), row))
            .collect();
        let mut previous_batch: Option<String> = None;
        let mut previous_ordinal = -1;
        let mut closed = std::collections::HashSet::new();
        for id in ids {
            let row = by_id[id.as_str()];
            let batch = row.get::<Option<String>, _>("batch_id");
            if batch != previous_batch {
                if let Some(old) = previous_batch.take() {
                    closed.insert(old);
                }
                previous_ordinal = -1;
            }
            if let Some(batch) = &batch {
                let ordinal = row.get::<Option<i64>, _>("batch_ordinal").unwrap_or(0);
                if closed.contains(batch) || ordinal <= previous_ordinal {
                    return Err(invalid());
                }
                previous_ordinal = ordinal;
            }
            previous_batch = batch;
        }
    }
    let priorities: std::collections::HashMap<_, _> = standalone
        .iter()
        .map(|row| (row.get::<String, _>("id"), row.get::<i64, _>("priority")))
        .collect();
    let mut replacement = std::collections::HashMap::<_, Vec<_>>::new();
    for id in ids {
        replacement.entry(priorities[id]).or_default().push(id);
    }
    let mut cursors = std::collections::HashMap::new();
    let mut targets = std::collections::HashMap::new();
    for slot in &standalone {
        let priority = slot.get::<i64, _>("priority");
        let cursor = cursors.entry(priority).or_insert(0);
        targets.insert(slot.get::<String, _>("id"), replacement[&priority][*cursor]);
        *cursor += 1;
    }
    if units {
        let by_id: std::collections::HashMap<&str, &sqlx::sqlite::SqliteRow> = rows
            .iter()
            .map(|row| (row.get::<&str, _>("id"), row))
            .collect();
        let mut positions = std::collections::HashMap::<String, (usize, usize, usize)>::new();
        let mut cursors = std::collections::HashMap::<i64, usize>::new();
        for slot in &active_rows {
            let slot_id = slot.get::<&str, _>("id");
            let target_id = targets.get(slot_id).map_or(slot_id, |id| id.as_str());
            let target = by_id[target_id];
            let at = cursors.entry(slot.get::<i64, _>("priority")).or_default();
            if let Some(batch) = target.get::<Option<String>, _>("batch_id") {
                if !blocked.contains(&batch) {
                    let entry = positions.entry(batch).or_insert((*at, *at, 0));
                    entry.1 = *at;
                    entry.2 += 1;
                }
            }
            *at += 1;
        }
        if positions
            .values()
            .any(|(first, last, count)| last - first + 1 != *count)
        {
            return Err(invalid());
        }
    }
    if targets.iter().all(|(slot, id)| slot == *id) {
        return Ok(());
    }

    // Distinct, possibly sparse ranks can be reused verbatim. A moved slot sharing
    // a rank needs unique ranks: created_at/id would otherwise defeat the swap or
    // move a batch/foreign job across it. Normalize the snapshot's rank order once.
    let normalize = rows.windows(2).any(|pair| {
        pair[0].get::<i64, _>("queue_rank") == pair[1].get::<i64, _>("queue_rank")
            && pair.iter().any(|r| {
                let id = r.get::<String, _>("id");
                targets.get(&id).is_some_and(|target| id != **target)
            })
    });
    if normalize {
        check_rank_reservations(c, None).await?;
    } else if units {
        check_rank_reservations(c, Some(u)).await?;
    }
    for (index, row) in rows.iter().enumerate() {
        let slot = row.get::<String, _>("id");
        let id = targets.get(&slot).map_or(slot.as_str(), |id| id.as_str());
        if normalize || slot != id {
            let rank = if normalize {
                index as i64
            } else {
                row.get("queue_rank")
            };
            // Normalization is internal bookkeeping, not an update to another
            // job's metadata. Avoid even a rank write when its value is unchanged.
            sqlx::query("UPDATE tts_jobs SET queue_rank=? WHERE id=? AND queue_rank<>?")
                .bind(rank)
                .bind(id)
                .bind(rank)
                .execute(&mut *c)
                .await
                .map_err(internal)?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    expected_order: Option<String>,
    job_ids: Vec<String>,
    #[serde(default, deserialize_with = "present_order_scope")]
    scope: Option<OrderScope>,
}
fn present_order_scope<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<OrderScope>, D::Error> {
    Option::<OrderScope>::deserialize(deserializer)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("scope must not be null"))
}
async fn order(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Order>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    match input.scope {
        Some(OrderScope::Standalone) => set_standalone_order(&mut tx, &u, &input.job_ids).await?,
        Some(OrderScope::Units) => {
            let expected = input.expected_order.as_deref().ok_or_else(invalid)?;
            if expected != views::order_version(&mut tx, &u).await? {
                return Err(ApiError::new(
                    StatusCode::PRECONDITION_FAILED,
                    "VERSION_MISMATCH",
                    "队列顺序已更新，请重新调整。",
                    RequestId,
                ));
            }
            set_slotted_order(&mut tx, &u, &input.job_ids, true).await?;
        }
        None => set_order(&mut tx, &u, &input.job_ids).await?,
    }
    let v = views::queue(&mut tx, &u).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
async fn queue_control(
    State(s): State<LibraryState>,
    Path(action): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !["pause", "resume"].contains(&action.as_str()) {
        return Err(missing());
    }
    let (mut tx, u) = begin(&s, &h, true).await?;
    sqlx::query("INSERT INTO user_queue_state(user_id,paused,updated_at_ms) VALUES(?,?,?) ON CONFLICT(user_id) DO UPDATE SET paused=excluded.paused,updated_at_ms=excluded.updated_at_ms").bind(&u).bind(action=="pause").bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    let v = views::queue(&mut tx, &u).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}
