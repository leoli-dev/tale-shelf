//! 内部整节任务准入。调用方持有 `BEGIN IMMEDIATE` 事务，
//! 提交前可写入常规的 `batch_id` 和 `batch_ordinal`。
use super::{cloning, internal, invalid, missing, ApiError, ControlSource, RequestId, StatusCode};
use crate::{
    auth::now_ms,
    files::Files,
    tts::factory::{
        diagnostic_error, diagnostic_message,
        input::{Break, Config, InputError, Reading, Section},
        provider::{self, Binding, Fault, Recording, Target},
        Error,
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{sqlite::SqliteRow, Row, SqliteConnection};
use uuid::Uuid;

pub(crate) struct Selection<'a> {
    pub revision_id: &'a str,
    pub model_id: &'a str,
    pub reference_id: &'a str,
    pub reference_version: i64,
    pub readings: Vec<Reading>,
    pub breaks: Vec<Break>,
    /// 请求级参数覆盖。为空时采用模型保存的默认值。
    pub options: Value,
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn reference_ineligible() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "REFERENCE_VOICE_INELIGIBLE",
        "参考声音不符合所选整节来源的要求：需要中文、3 至 30 秒并填写逐字稿。",
        RequestId,
    )
}

/// 单节准入、批量准入和重试共用的规范生成标识。排除每次尝试的远端任务标识和重试父任务。
/// 规则保留顺序，显式传入与省略默认参数在效果相同时得到同一标识。
#[derive(Clone, Debug)]
pub(crate) struct GenerationInputs {
    pub revision_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub model_key: String,
    pub reference_id: String,
    pub reference_version: i64,
    pub reference_hash: String,
    pub options: String,
    pub readings: String,
    pub breaks: String,
}

impl GenerationInputs {
    pub(crate) fn prepared(
        prepared: &Prepared,
        revision_id: &str,
        readings: &[Reading],
        breaks: &[Break],
    ) -> Result<Self, ApiError> {
        Ok(Self {
            revision_id: revision_id.to_owned(),
            provider_id: prepared.provider_id.clone(),
            model_id: prepared.model_id.clone(),
            model_key: prepared.model_key.clone(),
            reference_id: prepared.reference_id.clone(),
            reference_version: prepared.reference_version,
            reference_hash: prepared.binding.reference_hash.clone(),
            options: prepared.options_json.clone(),
            readings: serde_json::to_string(readings).map_err(internal)?,
            breaks: serde_json::to_string(breaks).map_err(internal)?,
        })
    }

    pub(crate) fn row(row: &sqlx::sqlite::SqliteRow) -> Result<Self, ApiError> {
        Ok(Self {
            revision_id: row.try_get("revision_id").map_err(internal)?,
            provider_id: row.try_get("provider_id").map_err(internal)?,
            model_id: row.try_get("model_id").map_err(internal)?,
            model_key: row.try_get("model_key").map_err(internal)?,
            reference_id: row.try_get("reference_id").map_err(internal)?,
            reference_version: row.try_get("reference_version").map_err(internal)?,
            reference_hash: row.try_get("reference_hash").map_err(internal)?,
            options: row.try_get("options").map_err(internal)?,
            readings: row.try_get("readings").map_err(internal)?,
            breaks: row.try_get("breaks").map_err(internal)?,
        })
    }

    fn rules(value: &str, key: &str) -> Result<String, ApiError> {
        let value: Value = serde_json::from_str(value).map_err(internal)?;
        let mut items = value.as_array().cloned().ok_or_else(invalid)?;
        items.sort_by_key(|item| item.get(key).and_then(Value::as_i64));
        Ok(super::identity::canonical_options(&Value::Array(items)))
    }

    pub(crate) fn digest(&self) -> Result<String, ApiError> {
        let options: Value = serde_json::from_str(&self.options).map_err(internal)?;
        let canonical = json!([
            self.revision_id,
            self.provider_id,
            self.model_id,
            self.model_key,
            self.reference_id,
            self.reference_version,
            self.reference_hash,
            super::identity::canonical_options(&options),
            Self::rules(&self.readings, "start_char")?,
            Self::rules(&self.breaks, "end_char")?,
        ]);
        Ok(digest(&canonical.to_string()))
    }
}

/// 拒绝与活动中语音工厂任务的完整生成标识相同的请求。调用方持有 `BEGIN IMMEDIATE` 事务，
/// 避免准入与其他写操作竞争。
pub(crate) async fn ensure_generation_admissible(
    c: &mut SqliteConnection,
    owner: &str,
    inputs: &GenerationInputs,
    exclude: Option<&str>,
) -> Result<(), ApiError> {
    let wanted = inputs.digest()?;
    let candidates = sqlx::query(
        "SELECT j.id,f.revision_id,f.provider_id,f.model_id,f.model_key,f.reference_id,
                f.reference_version,f.reference_hash,f.options,f.readings,f.breaks
         FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
         WHERE j.owner_id=? AND j.section_revision_id=? AND j.check_source IS NULL
           AND f.provider_id=? AND f.model_key=? AND j.reference_voice_id IS ?
           AND j.status IN ('queued','running','paused','retry_wait')
           AND (? IS NULL OR j.id<>?)",
    )
    .bind(owner)
    .bind(&inputs.revision_id)
    .bind(&inputs.provider_id)
    .bind(&inputs.model_key)
    .bind(&inputs.reference_id)
    .bind(exclude)
    .bind(exclude)
    .fetch_all(c)
    .await
    .map_err(internal)?;
    for row in candidates {
        if GenerationInputs::row(&row)?.digest()? == wanted {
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

fn config_too_large() -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "FACTORY_CONFIG_TOO_LARGE",
        "整节生成配置超过 16 MiB 上限。",
        RequestId,
    )
}

pub(crate) struct Prepared {
    pub binding: Binding,
    pub model: crate::tts::factory::input::Model,
    pub model_key: String,
    pub model_id: String,
    pub provider_id: String,
    pub provider_version: i64,
    pub provider_label: String,
    pub model_display_name: String,
    pub reference_id: String,
    pub reference_version: i64,
    pub reference_name: String,
    pub transcript: String,
    pub speed: f64,
    pub max_failed_char_percent: Option<f64>,
    pub options_json: String,
    pub origin: String,
    pub ca_sha256: String,
}

/// 只读复核个人声音授权、具体模型权限、选项和已冻结的来源地址。还须确认原始 WAV 字节完好时，
/// 调用方提供 `files`。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare_factory(
    c: &mut SqliteConnection,
    files: Option<&Files>,
    exceptions: &str,
    owner: &str,
    model_id: &str,
    reference_id: &str,
    expected_version: Option<i64>,
    request_options: &Value,
) -> Result<Prepared, ApiError> {
    let (reference_name, _) =
        crate::reference_voices::require_reference(c, owner, reference_id).await?;
    let model = sqlx::query(
        "SELECT m.id AS model_id,m.model_key,m.present,m.clone_enabled,m.display_name,m.default_options_json,
                p.id AS provider_id,p.kind,p.label,p.enabled,p.version,p.secret_envelope,p.base_url,p.settings_json
         FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id WHERE m.id=?",
    )
    .bind(model_id)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(cloning::unavailable)?;
    let kind: &str = model.get("kind");
    let model_key: &str = model.get("model_key");
    if kind != "factory"
        || !model.get::<bool, _>("enabled")
        || !model.get::<bool, _>("present")
        || model.get::<Option<bool>, _>("clone_enabled") != Some(true)
        || model.get::<Option<Vec<u8>>, _>("secret_envelope").is_none()
    {
        return Err(cloning::unavailable());
    }
    let factory_model = provider::model(model_key).ok_or_else(cloning::unavailable)?;
    let reference = sqlx::query(
        "SELECT version,language,file_sha256,transcript,duration_ms
         FROM reference_voices WHERE id=? AND owner_id=?",
    )
    .bind(reference_id)
    .bind(owner)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    let language: &str = reference.get("language");
    let transcript: String = reference.get("transcript");
    let duration: i64 = reference.get("duration_ms");
    if language != "zh" || !(3000..=30000).contains(&duration) {
        return Err(reference_ineligible());
    }
    if let Some(diagnostic) = factory_model.transcript_error(&transcript) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "REFERENCE_VOICE_INELIGIBLE",
            diagnostic_message(&diagnostic),
            RequestId,
        )
        .with_diagnostic(diagnostic.json(None, None)));
    }
    let reference_version: i64 = reference.get("version");
    if expected_version.is_some_and(|version| version != reference_version) {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "参考声音已更新，请重新选择。",
            RequestId,
        ));
    }
    let binding = Binding {
        owner_id: owner.into(),
        provider_id: model.get("provider_id"),
        provider_version: model.get("version"),
        model_id: model.get("model_id"),
        model_key: model_key.into(),
        reference_id: reference_id.into(),
        reference_version,
        reference_hash: crate::tts::worker::reference::content_hash(
            reference.get("file_sha256"),
            language,
            &transcript,
        ),
    };
    let data = provider::inspect(
        c,
        owner,
        model_id,
        reference_id,
        reference_version,
        Some(&binding),
    )
    .await?;
    let Some(request) = request_options.as_object() else {
        return Err(invalid());
    };
    let mut merged = serde_json::Map::new();
    merged.insert("speed".into(), json!(data.speed));
    if let Some(n) = data.max_failed_char_percent {
        merged.insert("max_failed_char_percent".into(), json!(n));
    }
    for (key, value) in request {
        merged.insert(key.clone(), value.clone());
    }
    let values = crate::tts::schema::validate(
        &crate::tts::factory::provider::options(),
        &Value::Object(merged),
    )
    .map_err(|_| invalid())?;
    let speed = values
        .get("speed")
        .and_then(Value::as_f64)
        .ok_or_else(invalid)?;
    let max_failed_char_percent = values
        .get("max_failed_char_percent")
        .and_then(Value::as_f64);
    let options_json = Value::Object(values).to_string();
    let settings: Value = serde_json::from_str(model.get("settings_json")).map_err(internal)?;
    let target = Target::read(model.get("base_url"), exceptions, &settings)
        .await
        .map_err(|_| invalid())?;
    if let Some(files) = files {
        data.wav.load(files).await.map_err(|fault| match fault {
            Fault::Missing => internal("reference recording unavailable"),
            Fault::Damaged => invalid(),
        })?;
    }
    let ca_sha256 = target.fingerprint();
    Ok(Prepared {
        binding,
        model: data.model,
        model_key: model_key.into(),
        model_id: model_id.into(),
        provider_id: model.get("provider_id"),
        provider_version: model.get("version"),
        provider_label: model.get("label"),
        model_display_name: model.get("display_name"),
        reference_id: reference_id.into(),
        reference_version,
        reference_name,
        transcript,
        speed,
        max_failed_char_percent,
        options_json,
        origin: target.origin,
        ca_sha256,
    })
}

pub(crate) async fn verify_prepared_live(
    c: &mut SqliteConnection,
    files: Option<&Files>,
    exceptions: &str,
    owner: &str,
    prepared: &Prepared,
) -> Result<(), ApiError> {
    let model = sqlx::query(
        "SELECT m.present,m.clone_enabled,p.kind,p.enabled,p.version,p.secret_envelope,p.base_url,p.settings_json
         FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
         WHERE m.id=? AND p.id=? AND m.model_key=?",
    )
    .bind(&prepared.model_id)
    .bind(&prepared.provider_id)
    .bind(&prepared.model_key)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(cloning::unavailable)?;
    if model.get::<&str, _>("kind") != "factory"
        || !model.get::<bool, _>("enabled")
        || !model.get::<bool, _>("present")
        || model.get::<Option<bool>, _>("clone_enabled") != Some(true)
        || model.get::<Option<Vec<u8>>, _>("secret_envelope").is_none()
        || model.get::<i64, _>("version") != prepared.provider_version
    {
        return Err(cloning::unavailable());
    }
    let settings: Value = serde_json::from_str(model.get("settings_json")).map_err(internal)?;
    let target = Target::read(model.get("base_url"), exceptions, &settings)
        .await
        .map_err(|_| invalid())?;
    if target.origin != prepared.origin || target.fingerprint() != prepared.ca_sha256 {
        return Err(cloning::unavailable());
    }
    let reference = sqlx::query(
        "SELECT version,language,file_sha256,transcript,duration_ms
         FROM reference_voices WHERE id=? AND owner_id=?",
    )
    .bind(&prepared.reference_id)
    .bind(owner)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(crate::reference_voices::reference_missing)?;
    let reference_version: i64 = reference.get("version");
    if reference_version != prepared.reference_version {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "参考声音已更新，请重新选择。",
            RequestId,
        ));
    }
    let language: &str = reference.get("language");
    let transcript: &str = reference.get("transcript");
    let duration: i64 = reference.get("duration_ms");
    if language != "zh" || !(3000..=30000).contains(&duration) {
        return Err(reference_ineligible());
    }
    let hash = crate::tts::worker::reference::content_hash(
        reference.get("file_sha256"),
        language,
        transcript,
    );
    if hash != prepared.binding.reference_hash || transcript != prepared.transcript {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "参考声音已更新，请重新选择。",
            RequestId,
        ));
    }
    let data = provider::inspect(
        c,
        owner,
        &prepared.model_id,
        &prepared.reference_id,
        prepared.reference_version,
        Some(&prepared.binding),
    )
    .await?;
    if let Some(files) = files {
        data.wav.load(files).await.map_err(|fault| match fault {
            Fault::Missing => internal("reference recording unavailable"),
            Fault::Damaged => invalid(),
        })?;
    }
    Ok(())
}

pub(crate) async fn factory_model_row(
    c: &mut SqliteConnection,
    model_id: &str,
) -> Result<Option<sqlx::sqlite::SqliteRow>, ApiError> {
    sqlx::query(
        "SELECT m.*,p.kind AS provider_kind,p.label AS provider_label,p.health_status
         FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
         WHERE m.id=? AND p.kind='factory'",
    )
    .bind(model_id)
    .fetch_optional(c)
    .await
    .map_err(internal)
}

pub(crate) fn validate_section(
    prepared: &Prepared,
    section_id: &str,
    revision_id: &str,
    text: &str,
) -> Result<(), ApiError> {
    Section::new_detailed(
        Config {
            revision_id: revision_id.into(),
            model: prepared.model,
            speed: prepared.speed,
            reference_text: prepared.transcript.clone(),
            readings: vec![],
            breaks: vec![],
            max_failed_char_percent: prepared.max_failed_char_percent,
            retry_of: None,
        },
        text.into(),
    )
    .map(|_| ())
    .map_err(|error| match error {
        InputError::TooLarge => config_too_large(),
        InputError::Invalid(diagnostic) => {
            diagnostic_error(&diagnostic, Some(section_id), Some(revision_id))
        }
    })
}

/// 使用事先准备好的绑定写入一条已获准的整节任务。`revision_id` 冻结调用方看到的版本。
/// 传 `None` 时在调用方的写事务中选择当前版本。
pub(crate) async fn admit_prepared(
    c: &mut SqliteConnection,
    prepared: &Prepared,
    owner: &str,
    section_id: &str,
    revision_id: Option<&str>,
    readings: Vec<Reading>,
    breaks: Vec<Break>,
) -> Result<String, ApiError> {
    admit_prepared_at(
        c,
        prepared,
        owner,
        section_id,
        revision_id,
        readings,
        breaks,
        None,
        "queued",
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn admit_prepared_at(
    c: &mut SqliteConnection,
    prepared: &Prepared,
    owner: &str,
    section_id: &str,
    revision_id: Option<&str>,
    readings: Vec<Reading>,
    breaks: Vec<Break>,
    rank: Option<i64>,
    initial_status: &str,
) -> Result<String, ApiError> {
    admit_prepared_inner(
        c,
        prepared,
        owner,
        section_id,
        revision_id,
        true,
        readings,
        breaks,
        rank,
        initial_status,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn admit_prepared_frozen_at(
    c: &mut SqliteConnection,
    prepared: &Prepared,
    owner: &str,
    section_id: &str,
    revision_id: &str,
    rank: Option<i64>,
    initial_status: &str,
) -> Result<String, ApiError> {
    admit_prepared_inner(
        c,
        prepared,
        owner,
        section_id,
        Some(revision_id),
        false,
        vec![],
        vec![],
        rank,
        initial_status,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn admit_prepared_inner(
    c: &mut SqliteConnection,
    prepared: &Prepared,
    owner: &str,
    section_id: &str,
    revision_id: Option<&str>,
    require_current: bool,
    readings: Vec<Reading>,
    breaks: Vec<Break>,
    rank: Option<i64>,
    initial_status: &str,
) -> Result<String, ApiError> {
    let s = if require_current {
        sqlx::query(
            "SELECT b.id AS book_id,r.text,r.id AS revision_id FROM sections s
            JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id
            JOIN section_revisions r ON r.id=s.current_revision_id AND r.section_id=s.id
            WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL AND (? IS NULL OR r.id=?)",
        )
        .bind(section_id)
        .bind(owner)
        .bind(revision_id)
        .bind(revision_id)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?
    } else {
        let rev = revision_id.ok_or_else(invalid)?;
        sqlx::query(
            "SELECT b.id AS book_id,r.text,r.id AS revision_id FROM sections s
            JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id
            JOIN section_revisions r ON r.id=? AND r.section_id=s.id
            WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL",
        )
        .bind(rev)
        .bind(section_id)
        .bind(owner)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?
    };
    let text: String = s.get("text");
    let revision: String = s.get("revision_id");
    let readings_json = serde_json::to_string(&readings).map_err(internal)?;
    let breaks_json = serde_json::to_string(&breaks).map_err(internal)?;
    let identity = GenerationInputs::prepared(prepared, &revision, &readings, &breaks)?;
    let input = Section::new_detailed(
        Config {
            revision_id: revision.clone(),
            model: prepared.model,
            speed: prepared.speed,
            reference_text: prepared.transcript.clone(),
            readings,
            breaks,
            max_failed_char_percent: prepared.max_failed_char_percent,
            retry_of: None,
        },
        text.clone(),
    )
    .map_err(|error| match error {
        InputError::TooLarge => config_too_large(),
        InputError::Invalid(diagnostic) => {
            diagnostic_error(&diagnostic, Some(section_id), Some(&revision))
        }
    })?;
    let config_sha = input.config_hash();
    ensure_generation_admissible(c, owner, &identity, None).await?;
    let rank = match rank {
        Some(rank) => rank,
        None => super::next_queue_rank(c).await?,
    };
    let id = Uuid::new_v4().to_string();
    let now = now_ms();
    sqlx::query(
        "INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,
        provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,
        reference_voice_id,reference_voice_name,reference_version,chars_total)
        VALUES(?,?,'section',?,?,?,?,?,'',?,?,?,?,?,?,?,?,?)",
    )
    .bind(&id)
    .bind(owner)
    .bind(s.get::<&str, _>("book_id"))
    .bind(section_id)
    .bind(&revision)
    .bind(&prepared.provider_id)
    .bind(&prepared.model_key)
    .bind(&prepared.options_json)
    .bind(initial_status)
    .bind(rank)
    .bind(now)
    .bind(now)
    .bind(&prepared.reference_id)
    .bind(&prepared.reference_name)
    .bind(prepared.reference_version)
    .bind(input.source_chars() as i64)
    .execute(&mut *c)
    .await
    .map_err(internal)?;
    sqlx::query("INSERT INTO tts_factory_jobs(job_id,owner_id,revision_id,provider_id,provider_version,
        model_id,model_key,reference_id,reference_version,reference_hash,origin,ca_sha256,
        text_sha256,config_sha256,options,readings,breaks) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&id).bind(owner).bind(&revision).bind(&prepared.provider_id).bind(prepared.provider_version)
        .bind(&prepared.model_id).bind(&prepared.model_key).bind(&prepared.reference_id)
        .bind(prepared.reference_version).bind(&prepared.binding.reference_hash)
        .bind(&prepared.origin).bind(&prepared.ca_sha256)
        .bind(digest(&text)).bind(&config_sha)
        .bind(&prepared.options_json).bind(&readings_json).bind(&breaks_json)
        .execute(&mut *c).await.map_err(internal)?;
    new_attempt(c, &id, None).await?;
    Ok(id)
}

pub(crate) async fn admit(
    c: &mut SqliteConnection,
    files: &Files,
    exceptions: &str,
    owner: &str,
    section_id: &str,
    selection: Selection<'_>,
) -> Result<String, ApiError> {
    let prepared = prepare_factory(
        c,
        Some(files),
        exceptions,
        owner,
        selection.model_id,
        selection.reference_id,
        Some(selection.reference_version),
        &selection.options,
    )
    .await?;
    admit_prepared(
        c,
        &prepared,
        owner,
        section_id,
        Some(selection.revision_id),
        selection.readings,
        selection.breaks,
    )
    .await
}

async fn new_attempt(
    c: &mut SqliteConnection,
    id: &str,
    parent: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO tts_factory_attempts(task_id,job_id,retry_of,attempt_no)
        SELECT ?1,?2,?3,coalesce(max(attempt_no),0)+1 FROM tts_factory_attempts WHERE job_id=?2",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(id)
    .bind(parent)
    .execute(c)
    .await
    .map_err(internal)?;
    Ok(())
}

/// 状态查询仅需已冻结的正文和授权摘要。上传和发布还要求 `reference.load(files)` 成功。
/// 发生存储故障时应保留远端结果，以便修复后恢复。
pub(crate) struct Rebuilt {
    pub section: Section,
    pub reference: Recording,
}

pub(crate) async fn rebuild(c: &mut SqliteConnection, f: &SqliteRow) -> Result<Rebuilt, ApiError> {
    let b = Binding {
        owner_id: f.get("owner_id"),
        provider_id: f.get("provider_id"),
        provider_version: f.get("provider_version"),
        model_id: f.get("model_id"),
        model_key: f.get("model_key"),
        reference_id: f.get("reference_id"),
        reference_version: f.get("reference_version"),
        reference_hash: f.get("reference_hash"),
    };
    let text:String=sqlx::query_scalar("SELECT r.text FROM tts_factory_authorized a JOIN section_revisions r ON r.id=? WHERE a.job_id=?")
        .bind(f.get::<&str,_>("revision_id")).bind(f.get::<&str,_>("job_id"))
        .fetch_optional(&mut *c).await.map_err(internal)?.ok_or_else(invalid)?;
    if digest(&text) != f.get::<&str, _>("text_sha256") {
        return Err(invalid());
    }
    let data = provider::inspect(
        c,
        &b.owner_id,
        &b.model_id,
        &b.reference_id,
        b.reference_version,
        Some(&b),
    )
    .await?;
    let options: Value = serde_json::from_str(f.get("options")).map_err(internal)?;
    let section = Section::new_detailed(
        Config {
            revision_id: f.get("revision_id"),
            model: data.model,
            speed: options["speed"].as_f64().ok_or_else(invalid)?,
            reference_text: data.transcript,
            readings: serde_json::from_str(f.get("readings")).map_err(internal)?,
            breaks: serde_json::from_str(f.get("breaks")).map_err(internal)?,
            max_failed_char_percent: options["max_failed_char_percent"].as_f64(),
            retry_of: None,
        },
        text,
    )
    .map_err(|error| match error {
        InputError::TooLarge => config_too_large(),
        InputError::Invalid(diagnostic) => {
            diagnostic_error(&diagnostic, None, Some(f.get("revision_id")))
        }
    })?;
    if section.config_hash() != f.get::<&str, _>("config_sha256") {
        return Err(invalid());
    }
    Ok(Rebuilt {
        section: section.with_retry(f.get("retry_of")).map_err(|e| match e {
            Error::TooLarge => ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "FACTORY_CONFIG_TOO_LARGE",
                "重试配置超过 16 MiB 上限。",
                RequestId,
            ),
            _ => invalid(),
        })?,
        reference: data.wav,
    })
}

pub(super) type WavVerificationCache =
    std::collections::HashMap<(String, String), Result<(), Fault>>;

async fn verify_recording(
    recording: &Recording,
    files: Option<&Files>,
    cache: Option<&mut WavVerificationCache>,
) -> Result<(), ApiError> {
    let Some(files) = files else {
        return Ok(());
    };
    let outcome = if let Some(cache) = cache {
        let key = recording.cache_key();
        if let Some(cached) = cache.get(&key) {
            *cached
        } else {
            let loaded = recording.load(files).await.map(|_| ());
            cache.insert(key, loaded);
            loaded
        }
    } else {
        recording.load(files).await.map(|_| ())
    };
    outcome.map_err(|fault| match fault {
        Fault::Missing => internal("reference recording unavailable"),
        Fault::Damaged => invalid(),
    })
}

pub(super) async fn retry_for_batch(
    c: &mut SqliteConnection,
    row: &SqliteRow,
    files: &Files,
    wav_cache: &mut WavVerificationCache,
) -> Result<bool, ApiError> {
    let id: &str = row.get("id");
    let attempt = sqlx::query(
        "SELECT a.attempt_no, a.phase, a.task_id, a.retry_of, a.reuse_until_ms
         FROM tts_factory_attempts a
         JOIN tts_factory_authorized f USING(job_id)
         WHERE a.job_id=? AND a.current=1",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?;
    let Some(attempt) = attempt else {
        return Ok(false);
    };
    let phase: &str = attempt.get("phase");
    if phase == "ready" {
        return Ok(false);
    }
    let attempt_no: i64 = attempt.get("attempt_no");
    let now = now_ms();
    let can_reuse = match phase {
        "reusable" => attempt
            .get::<Option<i64>, _>("reuse_until_ms")
            .is_some_and(|t| t > now),
        "rejected" => {
            if let Some(parent) = attempt.get::<Option<&str>, _>("retry_of") {
                sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM tts_factory_attempts
                     WHERE job_id=? AND task_id=? AND phase='reusable' AND reuse_until_ms>?)",
                )
                .bind(id)
                .bind(parent)
                .bind(now)
                .fetch_one(&mut *c)
                .await
                .map_err(internal)?
            } else {
                false
            }
        }
        _ => false,
    };
    if can_reuse {
        match control_inner(
            c,
            row,
            "retry",
            ControlSource::FactoryAttempt(attempt_no),
            Some(files),
            Some(wav_cache),
        )
        .await
        {
            Ok(()) => return Ok(true),
            Err(err) if err.code() == "JOB_EXISTS" => return Ok(false),
            Err(err) if err.status().is_server_error() => return Err(err),
            Err(_) => {}
        }
    }
    if matches!(
        phase,
        "retired" | "conflict" | "rejected" | "reusable" | "restored"
    ) {
        match control_inner(
            c,
            row,
            "retry_full",
            ControlSource::OwnerJob,
            Some(files),
            Some(wav_cache),
        )
        .await
        {
            Ok(()) => return Ok(true),
            Err(err) if err.status().is_server_error() => return Err(err),
            Err(_) => return Ok(false),
        }
    }
    Ok(false)
}

pub(super) async fn control(
    c: &mut SqliteConnection,
    row: &SqliteRow,
    action: &str,
    source: ControlSource,
    files: Option<&Files>,
) -> Result<(), ApiError> {
    control_inner(c, row, action, source, files, None).await
}

async fn control_inner(
    c: &mut SqliteConnection,
    row: &SqliteRow,
    action: &str,
    source: ControlSource,
    files: Option<&Files>,
    wav_cache: Option<&mut WavVerificationCache>,
) -> Result<(), ApiError> {
    let id: &str = row.get("id");
    if let ControlSource::FactoryAttempt(number) = source {
        let current: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_factory_attempts
            WHERE job_id=? AND current=1 AND attempt_no=?)",
        )
        .bind(id)
        .bind(number)
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
        if !current {
            return Err(invalid());
        }
    }
    let now = now_ms();
    let status: &str = row.get("status");
    let control: Option<&str> = row.get("control");
    // A read-only lookup can settle a failure while the job is paused. The
    // owner's resume only exposes that already-settled local outcome as
    // failed, preserving every diagnostic. It creates no remote operation,
    // so it must not depend on the authorization that gates new work: a
    // same-origin credential rotation advances the provider version of live
    // attempts only, leaving an already retired failure unauthorized. New
    // work, retries and continuing execution still require that authorization.
    if action == "resume"
        && status == "paused"
        && row.get::<Option<&str>, _>("error_code").is_some()
    {
        let settled = sqlx::query(
            "SELECT phase,failure_code FROM tts_factory_attempts WHERE job_id=? AND current=1",
        )
        .bind(id)
        .fetch_optional(&mut *c)
        .await
        .map_err(internal)?;
        if settled.is_some_and(|attempt| {
            let phase: &str = attempt.get("phase");
            matches!(phase, "reusable" | "rejected" | "retired" | "conflict")
                || (phase == "ready" && attempt.get::<Option<&str>, _>("failure_code").is_some())
        }) {
            sqlx::query(
                "UPDATE tts_jobs SET status='failed',updated_at_ms=?,finished_at_ms=? WHERE id=?",
            )
            .bind(now)
            .bind(now)
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
            return Ok(());
        }
    }
    let (next, intent) = match (action, status) {
        ("pause", "running") if control == Some("cancel") => return Ok(()),
        ("pause", "running") => ("running", Some("pause")),
        ("resume", "running") if control == Some("pause") => ("running", None),
        ("pause", "queued" | "retry_wait") => ("paused", None),
        ("cancel", "queued" | "retry_wait" | "paused" | "failed" | "running") => ("canceled", None),
        ("retry_full", "failed") => {
            if !matches!(source, ControlSource::OwnerJob) {
                return Err(invalid());
            }
            let attempt = sqlx::query(
                "SELECT a.* FROM tts_factory_attempts a JOIN tts_factory_authorized f USING(job_id)
                 WHERE a.job_id=? AND a.current=1",
            )
            .bind(id)
            .fetch_optional(&mut *c)
            .await
            .map_err(internal)?
            .ok_or_else(invalid)?;
            let phase: &str = attempt.get("phase");
            if !matches!(
                phase,
                "retired" | "conflict" | "rejected" | "reusable" | "restored"
            ) {
                // A retained remote result (ready) needs explicit cleanup, and
                // active rounds need normal cancellation, not a second POST.
                return Err(invalid());
            }
            let candidate = sqlx::query(
                "SELECT f.*, NULL AS retry_of FROM tts_factory_jobs f WHERE f.job_id=?",
            )
            .bind(id)
            .fetch_optional(&mut *c)
            .await
            .map_err(internal)?
            .ok_or_else(invalid)?;
            let rebuilt = rebuild(c, &candidate).await?;
            verify_recording(&rebuilt.reference, files, wav_cache).await?;
            let own = sqlx::query(
                "SELECT j.id,f.revision_id,f.provider_id,f.model_id,f.model_key,f.reference_id,
                        f.reference_version,f.reference_hash,f.options,f.readings,f.breaks
                 FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
                 WHERE j.id=?",
            )
            .bind(id)
            .fetch_optional(&mut *c)
            .await
            .map_err(internal)?
            .ok_or_else(invalid)?;
            let own = GenerationInputs::row(&own)?;
            ensure_generation_admissible(c, row.get("owner_id"), &own, Some(id)).await?;
            // A reusable failure still owns a remote retained task. Retire it
            // before replacing the round so the cleanup outbox eventually
            // deletes it; no retry_of link is created for a full retry.
            sqlx::query(
                "UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=? AND phase='reusable'",
            )
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
            sqlx::query("UPDATE tts_factory_attempts SET current=0 WHERE job_id=? AND current=1")
                .bind(id)
                .execute(&mut *c)
                .await
                .map_err(internal)?;
            new_attempt(c, id, None).await?;
            sqlx::query(
                "UPDATE tts_jobs SET chars_done=0,attempts=0,next_attempt_at_ms=NULL,error_code=NULL,error_message=NULL,started_at_ms=NULL WHERE id=?",
            )
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
            ("queued", None)
        }
        ("resume", "paused") | ("retry", "failed") => {
            let attempt = sqlx::query(
                "SELECT a.* FROM tts_factory_attempts a JOIN tts_factory_authorized f USING(job_id)
                WHERE a.job_id=? AND a.current=1",
            )
            .bind(id)
            .fetch_optional(&mut *c)
            .await
            .map_err(internal)?
            .ok_or_else(invalid)?;
            let phase: &str = attempt.get("phase");
            if action == "retry" {
                if !matches!(source, ControlSource::FactoryAttempt(_)) {
                    return Err(invalid());
                }
                // A definitively refused upload has no remote task to reuse.
                // Keep it as history and retry the same still-valid parent.
                let parent: &str = match phase {
                    "reusable" => attempt.get("task_id"),
                    "rejected" => attempt
                        .get::<Option<&str>, _>("retry_of")
                        .ok_or_else(invalid)?,
                    _ => return Err(invalid()),
                };
                let candidate = sqlx::query(
                    "SELECT f.*,a.task_id AS retry_of,a.reuse_until_ms
                     FROM tts_factory_jobs f JOIN tts_factory_attempts a USING(job_id)
                     WHERE f.job_id=? AND a.task_id=? AND a.phase='reusable' AND a.reuse_until_ms>?",
                )
                .bind(id)
                .bind(parent)
                .bind(now)
                .fetch_optional(&mut *c)
                .await
                .map_err(internal)?
                .ok_or_else(invalid)?;
                // Validate the proposed upload before moving the current
                // attempt. Adding retry_of can exceed the config part limit.
                let rebuilt = rebuild(c, &candidate).await?;
                verify_recording(&rebuilt.reference, files, wav_cache).await?;
                if candidate.get::<i64, _>("reuse_until_ms") <= now_ms() {
                    return Err(invalid());
                }
                let own = sqlx::query(
                    "SELECT j.id,f.revision_id,f.provider_id,f.model_id,f.model_key,f.reference_id,
                            f.reference_version,f.reference_hash,f.options,f.readings,f.breaks
                     FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
                     WHERE j.id=?",
                )
                .bind(id)
                .fetch_optional(&mut *c)
                .await
                .map_err(internal)?
                .ok_or_else(invalid)?;
                let own = GenerationInputs::row(&own)?;
                ensure_generation_admissible(c, row.get("owner_id"), &own, Some(id)).await?;
                sqlx::query(
                    "UPDATE tts_factory_attempts SET current=0 WHERE job_id=? AND current=1",
                )
                .bind(id)
                .execute(&mut *c)
                .await
                .map_err(internal)?;
                new_attempt(c, id, Some(parent)).await?;
                sqlx::query("UPDATE tts_jobs SET chars_done=0,attempts=0,next_attempt_at_ms=NULL,error_code=NULL,error_message=NULL WHERE id=?")
                    .bind(id).execute(&mut *c).await.map_err(internal)?;
            } else if !matches!(phase, "pending" | "uncertain" | "resend" | "poll" | "ready") {
                return Err(invalid());
            }
            (
                if phase == "ready" {
                    "retry_wait"
                } else {
                    "queued"
                },
                None,
            )
        }
        _ => return Err(invalid()),
    };
    sqlx::query(
        "UPDATE tts_jobs SET status=?,control=?,updated_at_ms=?,finished_at_ms=?,
        lease_owner=CASE WHEN ?='running' THEN lease_owner END,
        lease_expires_at_ms=CASE WHEN ?='running' THEN lease_expires_at_ms END,
        next_attempt_at_ms=CASE WHEN ?!='canceled' THEN next_attempt_at_ms END WHERE id=?",
    )
    .bind(next)
    .bind(intent)
    .bind(now)
    .bind((next == "canceled").then_some(now))
    .bind(next)
    .bind(next)
    .bind(next)
    .bind(id)
    .execute(c)
    .await
    .map_err(internal)?;
    Ok(())
}
