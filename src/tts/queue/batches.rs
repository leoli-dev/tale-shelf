//! 批量准入沿用单节任务的身份判定、校验和后台任务控制。
use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, watch};

/// 每个写事务最多新增或批量控制的生成任务数。
pub(crate) const MAX_BATCH_TX_JOBS: usize = 2000;

type FlightOutcome = (StatusCode, String);

struct FlightEntry {
    request_sha256: String,
    rx: watch::Receiver<Option<FlightOutcome>>,
}

/// 进程内按 `(owner_id, idempotency_key)` 合并同一批次写入的单飞表，
/// 与单次 HTTP 连接生命周期解耦，避免客户端断线中断跨事务续写。
#[derive(Clone, Default)]
pub(crate) struct AdmissionFlights(Arc<Mutex<HashMap<(String, String), FlightEntry>>>);

struct FlightGuard {
    flights: AdmissionFlights,
    key: (String, String),
    tx: watch::Sender<Option<FlightOutcome>>,
    sent: bool,
}

impl FlightGuard {
    fn finish(mut self, outcome: FlightOutcome) {
        let _ = self.tx.send(Some(outcome));
        self.sent = true;
    }
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        if !self.sent {
            let _ = self
                .tx
                .send(Some(ApiError::internal(RequestId).into_status_body()));
        }
        if let Ok(mut guard) = self.flights.0.lock() {
            guard.remove(&self.key);
        }
    }
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::collections::HashMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, LazyLock, Mutex};

    #[derive(Clone, Debug)]
    pub(crate) struct ChunkEvent {
        pub batch_id: String,
        pub chunk_index: usize,
        pub inserted_in_tx: usize,
        pub total_inserted: usize,
        pub has_more: bool,
    }

    #[derive(Clone, Debug)]
    pub(crate) struct ControlChunkEvent {
        pub batch_id: String,
        pub action: String,
        pub epoch: i64,
        pub chunk_index: usize,
        pub processed_in_tx: usize,
        pub has_more: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum HookAction {
        Continue,
        AbortCrash,
    }

    pub(crate) type HookFn =
        Arc<dyn Fn(ChunkEvent) -> Pin<Box<dyn Future<Output = HookAction> + Send>> + Send + Sync>;

    pub(crate) type ControlHookFn = Arc<
        dyn Fn(ControlChunkEvent) -> Pin<Box<dyn Future<Output = HookAction> + Send>> + Send + Sync,
    >;

    static HOOKS: LazyLock<Mutex<HashMap<String, HookFn>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    static CONTROL_HOOKS: LazyLock<Mutex<HashMap<String, ControlHookFn>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) struct HookGuard(String);

    impl Drop for HookGuard {
        fn drop(&mut self) {
            if let Ok(mut map) = HOOKS.lock() {
                map.remove(&self.0);
            }
        }
    }

    pub(crate) struct ControlHookGuard(String);

    impl Drop for ControlHookGuard {
        fn drop(&mut self) {
            if let Ok(mut map) = CONTROL_HOOKS.lock() {
                map.remove(&self.0);
            }
        }
    }

    pub(crate) fn install(key: &str, f: HookFn) -> HookGuard {
        HOOKS.lock().unwrap().insert(key.to_owned(), f);
        HookGuard(key.to_owned())
    }

    pub(crate) async fn after_chunk(key: &str, event: ChunkEvent) -> HookAction {
        let hook = HOOKS.lock().unwrap().get(key).cloned();
        match hook {
            Some(f) => f(event).await,
            None => HookAction::Continue,
        }
    }

    pub(crate) fn install_control(
        batch_id: &str,
        action: &str,
        f: ControlHookFn,
    ) -> ControlHookGuard {
        let key = format!("{batch_id}:{action}");
        CONTROL_HOOKS.lock().unwrap().insert(key.clone(), f);
        ControlHookGuard(key)
    }

    pub(crate) async fn after_control_chunk(
        batch_id: &str,
        action: &str,
        event: ControlChunkEvent,
    ) -> HookAction {
        let key = format!("{batch_id}:{action}");
        let hook = CONTROL_HOOKS.lock().unwrap().get(&key).cloned();
        match hook {
            Some(f) => f(event).await,
            None => HookAction::Continue,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Scope {
    Book,
    Chapter { chapter_id: String },
    Sections { section_ids: Vec<String> },
}

#[derive(Deserialize)]
#[serde(try_from = "BatchWire")]
pub(crate) struct Input {
    expected_version: Option<i64>,
    narration_auto: Option<automatic::Grant>,
    scope: Scope,
    preset_id: Option<String>,
    model_id: String,
    voice_key: String,
    options: Value,
    options_supplied: bool,
    skip_existing: bool,
    reference_voice_id: Option<String>,
    cosy_readings: Option<String>,
    cosy_seed: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchWire {
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    #[serde(alias = "cosy_auto")]
    narration_auto: Option<automatic::Grant>,
    scope: Scope,
    skip_existing: bool,
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    preset_id: Option<String>,
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    model_id: Option<String>,
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    voice_key: Option<String>,
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    options: Option<Value>,
    // Explicit null is accepted and means "no reference voice", matching the
    // OpenAPI contract (type: ["string", "null"]).
    #[serde(default)]
    reference_voice_id: Option<String>,
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    cosy_readings: Option<String>,
    #[serde(default, deserialize_with = "super::super::routes::non_null")]
    cosy_seed: Option<i64>,
}

impl TryFrom<BatchWire> for Input {
    type Error = &'static str;
    fn try_from(v: BatchWire) -> Result<Self, Self::Error> {
        let input = Generate::try_from(SelectionInput {
            preset_id: v.preset_id,
            model_id: v.model_id,
            voice_key: v.voice_key,
            options: v.options,
            // Batch inputs have no stored default to preserve: an explicit
            // null and an omitted field both mean "no reference voice".
            reference_voice_id: v.reference_voice_id.map(Some),
        })?;
        Ok(Self {
            expected_version: None,
            scope: v.scope,
            narration_auto: v.narration_auto,
            skip_existing: v.skip_existing,
            preset_id: input.preset_id,
            model_id: input.model_id,
            voice_key: input.voice_key,
            options: input.options,
            options_supplied: input.options_supplied,
            reference_voice_id: input.reference_voice_id,
            cosy_readings: v.cosy_readings,
            cosy_seed: v.cosy_seed,
        })
    }
}

pub(crate) struct Selection {
    ids: Vec<String>,
    stamp: [u8; 32],
    planner: Option<String>,
    eligible: usize,
    skipped: usize,
    already_queued: usize,
    chars: i64,
    eta: Option<i64>,
    label: String,
    base_label: String,
    factory: Option<super::factory::Prepared>,
    validated_revisions: HashSet<String>,
}

impl Selection {
    fn preview(&self) -> Value {
        json!({
            "will_queue": self.eligible,
            "skipped": self.skipped,
            "already_queued": self.already_queued,
            "total_chars": self.chars,
            "eta_seconds": self.eta
        })
    }
}

pub(crate) struct FactoryContext<'a> {
    pub files: &'a crate::files::Files,
    pub exceptions: &'a str,
}

struct ResolvedBatchSelection {
    model: sqlx::sqlite::SqliteRow,
    voice: String,
    options: String,
    preset_name: Option<String>,
    reference_voice_name: Option<String>,
    reference_version: Option<i64>,
    planner: Option<String>,
    canonical: Value,
    factory: Option<super::factory::Prepared>,
}

type SectionCursor = (i64, String, i64, String);

#[derive(Serialize, Deserialize, Clone)]
struct FrozenBatchPlan {
    is_sections: bool,
    skip_existing: bool,
    base_label: String,
    consent: Option<i64>,
    config: FrozenConfig,
    /// Fixed ordered list of `[section_id, revision_id]` captured in tx1.
    items: Vec<[String; 2]>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FrozenConfig {
    Standard {
        provider_id: String,
        provider_kind: String,
        model_id: String,
        model_key: String,
        capabilities_json: String,
        voice_key: String,
        options_json: String,
        preset_id: Option<String>,
        preset_name: Option<String>,
        reference_voice_id: Option<String>,
        reference_voice_name: Option<String>,
        reference_version: Option<i64>,
    },
    Factory {
        provider_id: String,
        provider_version: i64,
        provider_label: String,
        model_id: String,
        model_key: String,
        model_display_name: String,
        reference_id: String,
        reference_version: i64,
        reference_name: String,
        reference_hash: String,
        transcript: String,
        speed: f64,
        max_failed_char_percent: Option<f64>,
        options_json: String,
        origin: String,
        ca_sha256: String,
    },
}

impl FrozenConfig {
    fn from_resolved(input: &Input, resolved: &ResolvedBatchSelection) -> Self {
        if let Some(prepared) = &resolved.factory {
            Self::Factory {
                provider_id: prepared.provider_id.clone(),
                provider_version: prepared.provider_version,
                provider_label: prepared.provider_label.clone(),
                model_id: prepared.model_id.clone(),
                model_key: prepared.model_key.clone(),
                model_display_name: prepared.model_display_name.clone(),
                reference_id: prepared.reference_id.clone(),
                reference_version: prepared.reference_version,
                reference_name: prepared.reference_name.clone(),
                reference_hash: prepared.binding.reference_hash.clone(),
                transcript: prepared.transcript.clone(),
                speed: prepared.speed,
                max_failed_char_percent: prepared.max_failed_char_percent,
                options_json: prepared.options_json.clone(),
                origin: prepared.origin.clone(),
                ca_sha256: prepared.ca_sha256.clone(),
            }
        } else {
            Self::Standard {
                provider_id: resolved.model.get("provider_id"),
                provider_kind: resolved.model.get("provider_kind"),
                model_id: resolved.model.get("id"),
                model_key: resolved.model.get("model_key"),
                capabilities_json: resolved.model.get("capabilities_json"),
                voice_key: resolved.voice.clone(),
                options_json: resolved.options.clone(),
                preset_id: input.preset_id.clone(),
                preset_name: resolved.preset_name.clone(),
                reference_voice_id: input.reference_voice_id.clone(),
                reference_voice_name: resolved.reference_voice_name.clone(),
                reference_version: resolved.reference_version,
            }
        }
    }

    fn to_prepared(&self, owner: &str) -> Result<Option<super::factory::Prepared>, ApiError> {
        let Self::Factory {
            provider_id,
            provider_version,
            provider_label,
            model_id,
            model_key,
            model_display_name,
            reference_id,
            reference_version,
            reference_name,
            reference_hash,
            transcript,
            speed,
            max_failed_char_percent,
            options_json,
            origin,
            ca_sha256,
        } = self
        else {
            return Ok(None);
        };
        let model =
            crate::tts::factory::provider::model(model_key).ok_or_else(cloning::unavailable)?;
        Ok(Some(super::factory::Prepared {
            binding: crate::tts::factory::provider::Binding {
                owner_id: owner.to_owned(),
                provider_id: provider_id.clone(),
                provider_version: *provider_version,
                model_id: model_id.clone(),
                model_key: model_key.clone(),
                reference_id: reference_id.clone(),
                reference_version: *reference_version,
                reference_hash: reference_hash.clone(),
            },
            model,
            model_key: model_key.clone(),
            model_id: model_id.clone(),
            provider_id: provider_id.clone(),
            provider_version: *provider_version,
            provider_label: provider_label.clone(),
            model_display_name: model_display_name.clone(),
            reference_id: reference_id.clone(),
            reference_version: *reference_version,
            reference_name: reference_name.clone(),
            transcript: transcript.clone(),
            speed: *speed,
            max_failed_char_percent: *max_failed_char_percent,
            options_json: options_json.clone(),
            origin: origin.clone(),
            ca_sha256: ca_sha256.clone(),
        }))
    }
}

fn format_batch_label(base_label: &str, is_sections: bool, count: usize) -> String {
    if is_sections {
        format!("{base_label} {count} 节")
    } else {
        format!("{base_label} · {count} 节")
    }
}

fn build_scoped_query<'a>(
    prefix: &str,
    book: &'a str,
    scope: &'a Scope,
    scope_json: &'a str,
) -> sqlx::QueryBuilder<'a, sqlx::Sqlite> {
    let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(prefix.to_owned());
    if matches!(scope, Scope::Sections { .. }) {
        // Anchor the plan at the explicit IDs: directory ordering must not
        // persuade SQLite to walk the entire book for a tiny selection.
        query
            .push(" FROM json_each(")
            .push_bind(scope_json)
            .push(") selected CROSS JOIN sections s ON s.id=selected.value JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=")
            .push_bind(book);
    } else {
        query
            .push(" FROM sections s JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=")
            .push_bind(book);
    }
    if let Scope::Chapter { chapter_id } = scope {
        query.push(" AND c.id=").push_bind(chapter_id);
    }
    query
}

async fn validate_scope_and_base_label(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    input: &Input,
) -> Result<(String, String), ApiError> {
    let title: String = sqlx::query_scalar(
        "SELECT title FROM books WHERE id=? AND owner_id=? AND trashed_at_ms IS NULL",
    )
    .bind(book)
    .bind(owner)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    // Preview and submit both reject a reference voice from another account.
    if let Some(id) = &input.reference_voice_id {
        crate::reference_voices::require_reference(c, owner, id).await?;
    }
    let suffix = match &input.scope {
        Scope::Book => "全书".to_owned(),
        Scope::Chapter { chapter_id } => {
            sqlx::query_scalar("SELECT title FROM chapters WHERE id=? AND book_id=?")
                .bind(chapter_id)
                .bind(book)
                .fetch_optional(&mut *c)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?
        }
        Scope::Sections { section_ids } => {
            let unique: std::collections::HashSet<_> = section_ids.iter().collect();
            if section_ids.is_empty() || unique.len() != section_ids.len() {
                return Err(invalid());
            }
            "选中的".to_owned()
        }
    };
    let scope_json = match &input.scope {
        Scope::Sections { section_ids } => serde_json::to_string(section_ids).map_err(internal)?,
        _ => "[]".to_owned(),
    };
    if let Scope::Sections { section_ids } = &input.scope {
        let count: i64 = build_scoped_query("SELECT count(*)", book, &input.scope, &scope_json)
            .build_query_scalar()
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?;
        if count as usize != section_ids.len() {
            return Err(missing());
        }
    }
    let base_label = if matches!(input.scope, Scope::Sections { .. }) {
        format!("《{title}》选中的")
    } else {
        format!("《{title}》{suffix}")
    };
    Ok((base_label, scope_json))
}

#[allow(clippy::too_many_arguments)]
async fn resolve_batch_selection(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    input: &Input,
    verify_files: bool,
    plan: Option<PlanRequest<'_>>,
    context: Option<FactoryContext<'_>>,
) -> Result<ResolvedBatchSelection, ApiError> {
    let enabled = plan.is_some();
    let factory_row = if input.preset_id.is_none()
        && input.voice_key.is_empty()
        && !input.model_id.is_empty()
        && input.reference_voice_id.is_some()
    {
        super::factory::factory_model_row(c, &input.model_id).await?
    } else {
        None
    };
    if let Some(row) = factory_row {
        let ctx = context.ok_or_else(|| internal("factory context missing"))?;
        if enabled
            || input.narration_auto.is_some()
            || input.cosy_readings.is_some()
            || input.cosy_seed.is_some()
            || !input.options.is_object()
        {
            return Err(invalid());
        }
        let reference = input.reference_voice_id.as_deref().ok_or_else(invalid)?;
        let prepared = super::factory::prepare_factory(
            c,
            if verify_files { Some(ctx.files) } else { None },
            ctx.exceptions,
            owner,
            &input.model_id,
            reference,
            input.expected_version,
            &input.options,
        )
        .await?;
        let options = prepared.options_json.clone();
        let canonical: Value = serde_json::from_str(&options).map_err(internal)?;
        Ok(ResolvedBatchSelection {
            model: row,
            voice: String::new(),
            options,
            preset_name: None,
            reference_voice_name: Some(prepared.reference_name.clone()),
            reference_version: Some(prepared.reference_version),
            planner: None,
            canonical,
            factory: Some(prepared),
        })
    } else {
        let (m, voice, options, preset_name) = Generate {
            expected_version: input.expected_version,
            preset_id: input.preset_id.clone(),
            model_id: input.model_id.clone(),
            voice_key: input.voice_key.clone(),
            options: input.options.clone(),
            options_supplied: input.options_supplied,
            reference_voice_id: input.reference_voice_id.clone(),
        }
        .resolve(c, Some(book))
        .await?;
        // Preview and submit both enforce the target provider's clone policy, not
        // just ownership, so an incompatible combination fails at preview time
        // instead of at submit.
        let (reference_voice_name, reference_version) = if let Some(id) = &input.reference_voice_id
        {
            let name = super::require_reference_for_provider(
                c,
                owner,
                m.get("provider_id"),
                m.get("model_key"),
                id,
            )
            .await?;
            if input.preset_id.is_none() {
                cloning::check_version(c, owner, id, input.expected_version).await?
            }
            let version: Option<i64> = sqlx::query_scalar(
                "SELECT version FROM reference_voices WHERE id=? AND owner_id=?",
            )
            .bind(id)
            .bind(owner)
            .fetch_optional(&mut *c)
            .await
            .map_err(internal)?;
            (Some(name), version)
        } else {
            (None, None)
        };
        let planner = freeze(c, plan, &m, &options, None).await?;
        let canonical: Value = serde_json::from_str(&options).map_err(internal)?;
        Ok(ResolvedBatchSelection {
            model: m,
            voice,
            options,
            preset_name,
            reference_voice_name,
            reference_version,
            planner,
            canonical,
            factory: None,
        })
    }
}

async fn active_duplicates_for_revisions(
    c: &mut SqliteConnection,
    owner: &str,
    input: &Input,
    resolved: &ResolvedBatchSelection,
    revisions: &[&str],
) -> Result<std::collections::HashSet<String>, ApiError> {
    let mut duplicates = std::collections::HashSet::new();
    if revisions.is_empty() {
        return Ok(duplicates);
    }
    let revisions_json = serde_json::to_string(revisions).map_err(internal)?;
    let (mut after_revision, mut after) = (String::new(), String::new());
    let empty_readings: [crate::tts::factory::input::Reading; 0] = [];
    let empty_breaks: [crate::tts::factory::input::Break; 0] = [];
    loop {
        // One bounded candidate stream per scope page, indexed by exact
        // revision/provider/model/voice. Preserve decimal/object semantics.
        let next = if let Some(prepared) = resolved.factory.as_ref() {
            // Whole-section identity: options plus empty rules, model and
            // frozen reference binding all participate, matching single
            // admission and retry.
            let candidates = sqlx::query(
                "SELECT j.id,j.section_revision_id AS revision_id,
                    f.provider_id,f.model_id,f.model_key,f.reference_id,f.reference_version,
                    f.reference_hash,f.options,f.readings,f.breaks
                 FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
                 WHERE j.owner_id=? AND j.section_revision_id IN (SELECT value FROM json_each(?))
                   AND j.check_source IS NULL AND j.provider_id=? AND j.model_key=?
                   AND j.voice_key=? AND j.reference_voice_id IS ? AND j.planner_json IS ?
                   AND f.revision_id=j.section_revision_id AND f.provider_id=j.provider_id
                   AND j.status IN ('queued','running','paused','retry_wait')
                   AND (j.section_revision_id,j.id)>(?,?) ORDER BY j.section_revision_id,j.id LIMIT 128",
            )
            .bind(owner)
            .bind(&revisions_json)
            .bind(resolved.model.get::<&str, _>("provider_id"))
            .bind(resolved.model.get::<&str, _>("model_key"))
            .bind(&resolved.voice)
            .bind(&input.reference_voice_id)
            .bind(&resolved.planner)
            .bind(&after_revision)
            .bind(&after)
            .fetch_all(&mut *c)
            .await
            .map_err(internal)?;
            let next = candidates.last().map(|last| {
                (
                    last.get::<String, _>("revision_id"),
                    last.get::<String, _>("id"),
                )
            });
            for candidate in candidates {
                let inputs = super::factory::GenerationInputs::row(&candidate)?;
                let expected = super::factory::GenerationInputs::prepared(
                    prepared,
                    &inputs.revision_id,
                    &empty_readings,
                    &empty_breaks,
                )?;
                if inputs.digest()? == expected.digest()? {
                    duplicates.insert(inputs.revision_id);
                }
            }
            next
        } else {
            let candidates = sqlx::query(
                "SELECT id,section_revision_id,options_json
                 FROM tts_jobs
                 WHERE owner_id=? AND section_revision_id IN (SELECT value FROM json_each(?))
                   AND check_source IS NULL AND provider_id=? AND model_key=?
                   AND voice_key=? AND reference_voice_id IS ? AND planner_json IS ?
                   AND status IN ('queued','running','paused','retry_wait')
                   AND (section_revision_id,id)>(?,?) ORDER BY section_revision_id,id LIMIT 128",
            )
            .bind(owner)
            .bind(&revisions_json)
            .bind(resolved.model.get::<&str, _>("provider_id"))
            .bind(resolved.model.get::<&str, _>("model_key"))
            .bind(&resolved.voice)
            .bind(&input.reference_voice_id)
            .bind(&resolved.planner)
            .bind(&after_revision)
            .bind(&after)
            .fetch_all(&mut *c)
            .await
            .map_err(internal)?;
            let next = candidates.last().map(|last| {
                (
                    last.get::<String, _>("section_revision_id"),
                    last.get::<String, _>("id"),
                )
            });
            for candidate in candidates {
                let stored: Value =
                    serde_json::from_str(candidate.get("options_json")).map_err(internal)?;
                if identity::same_options(&stored, &resolved.canonical) {
                    duplicates.insert(candidate.get::<String, _>("section_revision_id"));
                }
            }
            next
        };
        let Some((next_revision, next_id)) = next else {
            break;
        };
        after_revision = next_revision;
        after = next_id;
    }
    Ok(duplicates)
}

pub(crate) async fn select(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    input: &Input,
    submitting: bool,
    plan: Option<PlanRequest<'_>>,
    context: Option<FactoryContext<'_>>,
) -> Result<Selection, ApiError> {
    select_inner(c, owner, book, input, submitting, submitting, plan, context).await
}

#[allow(clippy::too_many_arguments)]
async fn select_inner(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    input: &Input,
    submitting: bool,
    verify_files: bool,
    plan: Option<PlanRequest<'_>>,
    context: Option<FactoryContext<'_>>,
) -> Result<Selection, ApiError> {
    let (base_label, scope_json) = validate_scope_and_base_label(c, owner, book, input).await?;
    let enabled = plan.is_some();
    let resolved =
        resolve_batch_selection(c, owner, book, input, verify_files, plan, context).await?;
    let caps: Capabilities =
        serde_json::from_str(resolved.model.get("capabilities_json")).map_err(internal)?;
    let mut stamp = Sha256::new();
    if let Some(policy) = &resolved.planner {
        stamp.update(
            selection_stamp(
                c,
                &resolved.model,
                &resolved.voice,
                &resolved.options,
                input.reference_voice_id.as_deref(),
                input.preset_id.as_deref(),
                policy,
            )
            .await?
            .to_string(),
        );
    }
    let mut result = Selection {
        stamp: [0; 32],
        planner: resolved.planner.clone(),
        ids: Vec::new(),
        eligible: 0,
        skipped: 0,
        already_queued: 0,
        chars: 0,
        eta: None,
        label: String::new(),
        base_label: base_label.clone(),
        factory: None,
        validated_revisions: HashSet::new(),
    };
    let mut cursor: SectionCursor = (-1, String::new(), -1, String::new());
    loop {
        // Keyset pages bound row memory even for an entire very large book.
        // Do not even query audio when skipping is disabled.
        let audio = if input.skip_existing {
            "EXISTS(SELECT 1 FROM eligible_recordings a WHERE a.section_id=s.id AND a.section_revision_id=s.current_revision_id)"
        } else {
            "0"
        };
        let mut query = build_scoped_query(
            &format!("SELECT s.id,s.current_revision_id,c.position AS cp,c.id AS cid,s.position AS sp,{audio} AS has_audio"),
            book,
            &input.scope,
            &scope_json,
        );
        let rows = query
            .push(" AND (c.position,c.id,s.position,s.id)>(")
            .push_bind(cursor.0)
            .push(",")
            .push_bind(cursor.1.clone())
            .push(",")
            .push_bind(cursor.2)
            .push(",")
            .push_bind(cursor.3.clone())
            .push(") ORDER BY c.position,c.id,s.position,s.id LIMIT 128")
            .build()
            .fetch_all(&mut *c)
            .await
            .map_err(internal)?;
        let Some(last) = rows.last() else { break };
        cursor = (
            last.get("cp"),
            last.get("cid"),
            last.get("sp"),
            last.get("id"),
        );
        let revisions: Vec<&str> = rows
            .iter()
            .filter(|r| !r.get::<bool, _>("has_audio"))
            .map(|r| r.get("current_revision_id"))
            .collect();
        let duplicates =
            active_duplicates_for_revisions(c, owner, input, &resolved, &revisions).await?;
        let mut eligible_revisions = Vec::new();
        for row in rows {
            // Stream the ordered scope into a fixed-size digest. This also
            // detects swapped skips with unchanged eligible/skipped counts.
            if enabled {
                let rev = row.get::<&str, _>("current_revision_id");
                stamp.update(
                    json!([
                        row.get::<&str, _>("id"),
                        rev,
                        row.get::<bool, _>("has_audio"),
                        duplicates.contains(rev)
                    ])
                    .to_string(),
                );
            }
            if row.get::<bool, _>("has_audio") {
                result.skipped += 1;
                continue;
            }
            if duplicates.contains(row.get::<&str, _>("current_revision_id")) {
                result.already_queued += 1;
                continue;
            }
            result.eligible += 1;
            if enabled && result.eligible > 32 {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "BATCH_LIMIT_EXCEEDED",
                    "中文实验分句一次最多 32 节",
                    RequestId,
                ));
            }
            if submitting {
                result.ids.push(row.get("id"));
            } else {
                eligible_revisions.push(row.get::<String, _>("current_revision_id"));
            }
        }
        // Planner preflight retains only immutable revision IDs across reads.
        for page in eligible_revisions.chunks(if enabled { 1 } else { 8 }) {
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT id,section_id,text FROM section_revisions WHERE id IN (SELECT value FROM json_each(?))",
            )
            .bind(serde_json::to_string(page).map_err(internal)?)
            .fetch_all(&mut *c)
            .await
            .map_err(internal)?;
            let texts: Vec<String> = rows.iter().map(|(_, _, text)| text.clone()).collect();
            if let Some(prepared) = resolved.factory.as_ref() {
                for revision in page {
                    let Some((_, section_id, text)) = rows.iter().find(|(id, _, _)| id == revision)
                    else {
                        return Err(invalid());
                    };
                    super::factory::validate_section(prepared, section_id, revision, text)?;
                }
            }
            check_vox(c, &resolved.model, &texts).await?;
            for revision in page {
                result.validated_revisions.insert(revision.clone());
            }

            if enabled && texts.len() != page.len() {
                return Err(invalid());
            }
            result.chars += texts
                .iter()
                .map(|text| {
                    (if enabled {
                        text.chars().count()
                    } else {
                        super::super::chunker::count(text, &caps.count_rule)
                    }) as i64
                })
                .sum::<i64>();
            if enabled {
                result.ids.extend_from_slice(page)
            }
        }
    }
    let speed: Option<f64> = sqlx::query_scalar(
        "SELECT chars_per_sec FROM tts_model_speed WHERE provider_id=? AND model_key=?",
    )
    .bind(resolved.model.get::<&str, _>("provider_id"))
    .bind(resolved.model.get::<&str, _>("model_key"))
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?;
    if let Some(speed) = speed {
        let ahead: i64 = sqlx::query_scalar(
            r#"
            SELECT coalesce(sum(max(chars_total-chars_done,0)),0) FROM tts_jobs WHERE provider_id=? AND status IN
            ('running','queued','retry_wait')
            "#,
        )
        .bind(resolved.model.get::<&str, _>("provider_id"))
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
        let concurrency: i64 =
            sqlx::query_scalar("SELECT max_concurrency FROM tts_providers WHERE id=?")
                .bind(resolved.model.get::<&str, _>("provider_id"))
                .fetch_one(&mut *c)
                .await
                .map_err(internal)?;
        result.eta =
            Some(((ahead + result.chars) as f64 / speed / concurrency as f64).ceil() as i64);
    }
    result.label = format_batch_label(
        &base_label,
        matches!(input.scope, Scope::Sections { .. }),
        result.eligible,
    );
    result.stamp = stamp.finalize().into();
    result.factory = resolved.factory;
    Ok(result)
}

struct InitialPlan {
    items: Vec<[String; 2]>,
    skipped: usize,
    already_queued: usize,
}

#[allow(clippy::too_many_arguments)]
async fn collect_initial_plan(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    input: &Input,
    scope_json: &str,
    resolved: &ResolvedBatchSelection,
    validated_revisions: &HashSet<String>,
) -> Result<InitialPlan, ApiError> {
    let mut items = Vec::new();
    let mut skipped = 0usize;
    let mut already_queued = 0usize;
    let mut cursor: SectionCursor = (-1, String::new(), -1, String::new());
    loop {
        let audio = if input.skip_existing {
            "EXISTS(SELECT 1 FROM eligible_recordings a WHERE a.section_id=s.id AND a.section_revision_id=s.current_revision_id)"
        } else {
            "0"
        };
        let mut query = build_scoped_query(
            &format!(
                "SELECT s.id,s.current_revision_id,c.position AS cp,c.id AS cid,s.position AS sp,{audio} AS has_audio"
            ),
            book,
            &input.scope,
            scope_json,
        );
        let rows = query
            .push(" AND (c.position,c.id,s.position,s.id)>(")
            .push_bind(cursor.0)
            .push(",")
            .push_bind(cursor.1.clone())
            .push(",")
            .push_bind(cursor.2)
            .push(",")
            .push_bind(cursor.3.clone())
            .push(") ORDER BY c.position,c.id,s.position,s.id LIMIT 128")
            .build()
            .fetch_all(&mut *c)
            .await
            .map_err(internal)?;
        let Some(last) = rows.last() else {
            break;
        };
        cursor = (
            last.get("cp"),
            last.get("cid"),
            last.get("sp"),
            last.get("id"),
        );
        let revisions: Vec<&str> = rows
            .iter()
            .filter(|r| !r.get::<bool, _>("has_audio"))
            .map(|r| r.get("current_revision_id"))
            .collect();
        let duplicates =
            active_duplicates_for_revisions(c, owner, input, resolved, &revisions).await?;
        let mut unvalidated = Vec::new();
        for row in rows {
            if row.get::<bool, _>("has_audio") {
                skipped += 1;
                continue;
            }
            let rev: String = row.get("current_revision_id");
            if duplicates.contains(rev.as_str()) {
                already_queued += 1;
                continue;
            }
            let sid: String = row.get("id");
            if !validated_revisions.contains(&rev) {
                unvalidated.push(rev.clone());
            }
            items.push([sid, rev]);
        }
        // Validate any section revision that changed between preflight and tx1
        // so deterministic 4xx errors still fail with zero dirty rows.
        for page in unvalidated.chunks(8) {
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT id,section_id,text FROM section_revisions WHERE id IN (SELECT value FROM json_each(?))",
            )
            .bind(serde_json::to_string(page).map_err(internal)?)
            .fetch_all(&mut *c)
            .await
            .map_err(internal)?;
            let texts: Vec<String> = rows.iter().map(|(_, _, text)| text.clone()).collect();
            if let Some(prepared) = resolved.factory.as_ref() {
                for revision in page {
                    let Some((_, section_id, text)) = rows.iter().find(|(id, _, _)| id == revision)
                    else {
                        return Err(invalid());
                    };
                    super::factory::validate_section(prepared, section_id, revision, text)?;
                }
            }
            check_vox(c, &resolved.model, &texts).await?;
        }
    }
    Ok(InitialPlan {
        items,
        skipped,
        already_queued,
    })
}

async fn active_duplicates_for_frozen(
    c: &mut SqliteConnection,
    owner: &str,
    config: &FrozenConfig,
    prepared: Option<&super::factory::Prepared>,
    revisions: &[&str],
) -> Result<HashSet<String>, ApiError> {
    let mut duplicates = HashSet::new();
    if revisions.is_empty() {
        return Ok(duplicates);
    }
    let revisions_json = serde_json::to_string(revisions).map_err(internal)?;
    let (mut after_revision, mut after) = (String::new(), String::new());
    let empty_readings: [crate::tts::factory::input::Reading; 0] = [];
    let empty_breaks: [crate::tts::factory::input::Break; 0] = [];
    match config {
        FrozenConfig::Factory { .. } => {
            let prepared = prepared.ok_or_else(|| internal("missing prepared factory config"))?;
            loop {
                let candidates = sqlx::query(
                    "SELECT j.id,j.section_revision_id AS revision_id,
                        f.provider_id,f.model_id,f.model_key,f.reference_id,f.reference_version,
                        f.reference_hash,f.options,f.readings,f.breaks
                     FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
                     WHERE j.owner_id=? AND j.section_revision_id IN (SELECT value FROM json_each(?))
                       AND j.check_source IS NULL AND j.provider_id=? AND j.model_key=?
                       AND j.voice_key='' AND j.reference_voice_id IS ? AND j.planner_json IS NULL
                       AND f.revision_id=j.section_revision_id AND f.provider_id=j.provider_id
                       AND j.status IN ('queued','running','paused','retry_wait')
                       AND (j.section_revision_id,j.id)>(?,?) ORDER BY j.section_revision_id,j.id LIMIT 128",
                )
                .bind(owner)
                .bind(&revisions_json)
                .bind(&prepared.provider_id)
                .bind(&prepared.model_key)
                .bind(&prepared.reference_id)
                .bind(&after_revision)
                .bind(&after)
                .fetch_all(&mut *c)
                .await
                .map_err(internal)?;
                let next = candidates.last().map(|last| {
                    (
                        last.get::<String, _>("revision_id"),
                        last.get::<String, _>("id"),
                    )
                });
                for candidate in candidates {
                    let inputs = super::factory::GenerationInputs::row(&candidate)?;
                    let expected = super::factory::GenerationInputs::prepared(
                        prepared,
                        &inputs.revision_id,
                        &empty_readings,
                        &empty_breaks,
                    )?;
                    if inputs.digest()? == expected.digest()? {
                        duplicates.insert(inputs.revision_id);
                    }
                }
                let Some((next_revision, next_id)) = next else {
                    break;
                };
                after_revision = next_revision;
                after = next_id;
            }
        }
        FrozenConfig::Standard {
            provider_id,
            model_key,
            voice_key,
            options_json,
            reference_voice_id,
            ..
        } => {
            let canonical: Value = serde_json::from_str(options_json).map_err(internal)?;
            loop {
                let candidates = sqlx::query(
                    "SELECT id,section_revision_id,options_json
                     FROM tts_jobs
                     WHERE owner_id=? AND section_revision_id IN (SELECT value FROM json_each(?))
                       AND check_source IS NULL AND provider_id=? AND model_key=?
                       AND voice_key=? AND reference_voice_id IS ? AND planner_json IS NULL
                       AND status IN ('queued','running','paused','retry_wait')
                       AND (section_revision_id,id)>(?,?) ORDER BY section_revision_id,id LIMIT 128",
                )
                .bind(owner)
                .bind(&revisions_json)
                .bind(provider_id)
                .bind(model_key)
                .bind(voice_key)
                .bind(reference_voice_id)
                .bind(&after_revision)
                .bind(&after)
                .fetch_all(&mut *c)
                .await
                .map_err(internal)?;
                let next = candidates.last().map(|last| {
                    (
                        last.get::<String, _>("section_revision_id"),
                        last.get::<String, _>("id"),
                    )
                });
                for candidate in candidates {
                    let stored: Value =
                        serde_json::from_str(candidate.get("options_json")).map_err(internal)?;
                    if identity::same_options(&stored, &canonical) {
                        duplicates.insert(candidate.get::<String, _>("section_revision_id"));
                    }
                }
                let Some((next_revision, next_id)) = next else {
                    break;
                };
                after_revision = next_revision;
                after = next_id;
            }
        }
    }
    Ok(duplicates)
}

async fn verify_book_live(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
) -> Result<(), ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM books WHERE id=? AND owner_id=? AND trashed_at_ms IS NULL)",
    )
    .bind(book)
    .bind(owner)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    if !exists {
        return Err(missing());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn verify_frozen_config_live(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    config: &FrozenConfig,
    prepared: Option<&super::factory::Prepared>,
    consent: Option<i64>,
    verify_files: bool,
    context: &FactoryContext<'_>,
) -> Result<(), ApiError> {
    verify_book_live(c, owner, book).await?;
    if let Some(v) = consent {
        quality::grant(c, v).await?;
    }
    match config {
        FrozenConfig::Factory { .. } => {
            let prepared = prepared.ok_or_else(|| internal("missing prepared factory config"))?;
            super::factory::verify_prepared_live(
                c,
                if verify_files {
                    Some(context.files)
                } else {
                    None
                },
                context.exceptions,
                owner,
                prepared,
            )
            .await?;
        }
        FrozenConfig::Standard {
            provider_id,
            model_id,
            model_key,
            voice_key,
            preset_id,
            reference_voice_id,
            reference_version,
            ..
        } => {
            let model_ok: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
                    WHERE m.id=? AND p.id=? AND m.model_key=? AND m.present=1
                      AND p.enabled=1 AND p.kind!='factory'
                )",
            )
            .bind(model_id)
            .bind(provider_id)
            .bind(model_key)
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?;
            if !model_ok {
                return Err(if reference_voice_id.is_some() {
                    cloning::unavailable()
                } else {
                    invalid()
                });
            }
            if let Some(pid) = preset_id {
                let preset_ok: bool =
                    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_presets WHERE id=?)")
                        .bind(pid)
                        .fetch_one(&mut *c)
                        .await
                        .map_err(internal)?;
                if !preset_ok {
                    return Err(missing());
                }
            }
            if let Some(ref_id) = reference_voice_id {
                super::require_reference_for_provider(c, owner, provider_id, model_key, ref_id)
                    .await?;
                cloning::check_version(c, owner, ref_id, *reference_version).await?;
            } else {
                let voice_ok: bool = sqlx::query_scalar(
                    "SELECT EXISTS(
                        SELECT 1 FROM tts_voices
                        WHERE provider_id=? AND voice_key=? AND present=1
                          AND (model_key='' OR model_key=?)
                    )",
                )
                .bind(provider_id)
                .bind(voice_key)
                .bind(model_key)
                .fetch_one(&mut *c)
                .await
                .map_err(internal)?;
                if !voice_ok {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn admit_frozen_standard_at(
    c: &mut SqliteConnection,
    owner: &str,
    section_id: &str,
    revision_id: &str,
    config: &FrozenConfig,
    consent: Option<i64>,
    rank: i64,
    initial_status: &str,
) -> Result<String, ApiError> {
    let FrozenConfig::Standard {
        provider_id,
        provider_kind,
        model_key,
        capabilities_json,
        voice_key,
        options_json,
        preset_id,
        preset_name,
        reference_voice_id,
        reference_voice_name,
        reference_version,
        ..
    } = config
    else {
        return Err(internal("expected standard frozen config"));
    };
    let s = sqlx::query(
        "SELECT b.id AS book_id, r.text
         FROM sections s
         JOIN chapters c ON c.id=s.chapter_id
         JOIN books b ON b.id=c.book_id
         JOIN section_revisions r ON r.id=? AND r.section_id=s.id
         WHERE s.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL",
    )
    .bind(revision_id)
    .bind(section_id)
    .bind(owner)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let text: String = s.get("text");
    let caps: Capabilities = serde_json::from_str(capabilities_json).map_err(internal)?;
    if provider_kind == "voicestudio"
        && super::super::adapters::voicestudio::engine(model_key)
            == super::super::adapters::voicestudio::Engine::Vox
    {
        let limit: i64 = sqlx::query_scalar("SELECT chunk_chars FROM tts_providers WHERE id=?")
            .bind(provider_id)
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?;
        let spans = super::super::chunker::chunk(
            &text,
            (limit as usize).min(caps.max_input_chars as usize),
            &caps.count_rule,
        )
        .map_err(|_| invalid())?;
        if super::super::adapters::voicestudio::unsafe_ranges(&text, spans) {
            return Err(crate::library::fail(
                StatusCode::UNPROCESSABLE_ENTITY,
                "VALIDATION_FAILED",
                super::super::adapters::voicestudio::VOX_ERROR,
            ));
        }
    }
    ensure_admissible(
        c,
        owner,
        GenerationIdentity {
            planner: None,
            revision: Some(revision_id),
            provider: provider_id,
            model: model_key,
            voice: voice_key,
            options: options_json,
            reference: reference_voice_id.as_deref(),
        },
        None,
    )
    .await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = crate::auth::now_ms();
    let chars_total = super::super::chunker::count(&text, &caps.count_rule) as i64;
    sqlx::query(
        "INSERT INTO tts_jobs(
            id,owner_id,kind,book_id,section_id,section_revision_id,
            provider_id,model_key,voice_key,options_json,status,queue_rank,
            created_at_ms,updated_at_ms,preset_id,preset_name,
            reference_voice_id,reference_voice_name,reference_version,chars_total
         ) VALUES(?,?,'section',?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(&id)
    .bind(owner)
    .bind(s.get::<&str, _>("book_id"))
    .bind(section_id)
    .bind(revision_id)
    .bind(provider_id)
    .bind(model_key)
    .bind(voice_key)
    .bind(options_json)
    .bind(initial_status)
    .bind(rank)
    .bind(now)
    .bind(now)
    .bind(preset_id)
    .bind(preset_name)
    .bind(reference_voice_id)
    .bind(reference_voice_name)
    .bind(reference_version)
    .bind(chars_total)
    .execute(&mut *c)
    .await
    .map_err(internal)?;
    crate::tts::reading_ai::workflow::check_required(c, &id).await?;
    quality::enroll(c, &id, consent).await?;
    Ok(id)
}

fn normalize_batch_replay(
    status: StatusCode,
    body: String,
) -> Result<(StatusCode, Value), ApiError> {
    let mut v: Value = serde_json::from_str(&body).map_err(internal)?;
    if status == StatusCode::CREATED {
        if let Some(obj) = v.as_object_mut() {
            if obj.contains_key("batch_id") && !obj.contains_key("chunks") {
                obj.insert("chunks".into(), json!(1));
            }
        }
    }
    Ok((status, v))
}

enum BatchIdemLookup {
    Missing,
    Reserved { batch_id: Option<String> },
    Completed(StatusCode, Value),
}

async fn lookup_batch_idempotency(
    c: &mut SqliteConnection,
    owner: &str,
    key: &str,
    digest: &str,
) -> Result<BatchIdemLookup, ApiError> {
    if !(8..=128).contains(&key.len()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_KEY",
            "请求标识无效",
            RequestId,
        ));
    }
    let row = sqlx::query(
        "SELECT request_sha256, response_status, response_body
         FROM idempotency_keys WHERE user_id=? AND key=?",
    )
    .bind(owner)
    .bind(key)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?;
    let Some(row) = row else {
        return Ok(BatchIdemLookup::Missing);
    };
    if row.get::<String, _>("request_sha256") != digest {
        return Err(key_reused());
    }
    let raw_status = row.get::<i64, _>("response_status");
    let raw_body: String = row.get("response_body");
    if raw_status <= 0 {
        let batch_id = serde_json::from_str::<Value>(&raw_body)
            .ok()
            .and_then(|v| v.get("batch_id").and_then(Value::as_str).map(str::to_owned));
        return Ok(BatchIdemLookup::Reserved { batch_id });
    }
    let status = StatusCode::from_u16(raw_status as u16).map_err(internal)?;
    let (status, value) = normalize_batch_replay(status, raw_body)?;
    Ok(BatchIdemLookup::Completed(status, value))
}

async fn replay_batch_generation(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    user: &str,
    key: &str,
    bytes: &str,
) -> Result<Option<Response>, ApiError> {
    if let Some((status, body)) =
        crate::http::replay(tx, user, key, bytes.as_bytes(), RequestId).await?
    {
        let status = StatusCode::from_u16(status).map_err(internal)?;
        let (status, value) = normalize_batch_replay(status, body)?;
        return Ok(Some(
            (
                status,
                [("content-type", "application/json")],
                value.to_string(),
            )
                .into_response(),
        ));
    }
    Ok(None)
}

async fn validate_revisions(
    s: &LibraryState,
    policy: &str,
    revisions: Vec<String>,
) -> Result<(), ApiError> {
    for revision in revisions {
        let text: String = sqlx::query_scalar("SELECT text FROM section_revisions WHERE id=?")
            .bind(revision)
            .fetch_optional(&s.auth.pool)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
        preflight(policy, text).await?;
    }
    Ok(())
}

fn stamp_token(stamp: [u8; 32]) -> String {
    format!("{:x}", Sha256::digest(stamp))
}

async fn factory_input(c: &mut SqliteConnection, input: &Input) -> Result<bool, ApiError> {
    if input.preset_id.is_none()
        && input.voice_key.is_empty()
        && !input.model_id.is_empty()
        && input.reference_voice_id.is_some()
    {
        Ok(super::factory::factory_model_row(c, &input.model_id)
            .await?
            .is_some())
    } else {
        Ok(false)
    }
}

pub(super) async fn preview(
    State(s): State<LibraryState>,
    Path(book): Path<String>,
    h: HeaderMap,
    axum::Extension(exceptions): axum::Extension<String>,
    StrictJson(mut input): StrictJson<Input>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = crate::library::begin_preview(&s, &h).await?;
    if factory_input(&mut tx, &input).await?
        && (input.narration_auto.is_some()
            || input.cosy_readings.is_some()
            || input.cosy_seed.is_some()
            || h.contains_key("x-tts-planner")
            || quality::consent(&h)?.is_some())
    {
        return Err(invalid());
    }
    input.expected_version = selection_version(&h, input.preset_id.is_some())?;
    let selected = select(
        &mut tx,
        &u,
        &book,
        &input,
        false,
        requested(&h, input.cosy_readings.as_deref(), input.cosy_seed, None)?,
        Some(FactoryContext {
            files: &s.files,
            exceptions: &exceptions,
        }),
    )
    .await?;
    if input.narration_auto.is_some() {
        return Err(invalid());
    }
    let mut view = selected.preview();
    if selected
        .planner
        .as_deref()
        .and_then(|s| serde_json::from_str::<crate::tts::planner::Policy>(s).ok())
        .is_some_and(|p| p.narration())
    {
        view["automatic"] = automatic::options(&mut tx, &u, stamp_token(selected.stamp)).await?;
    }
    if let Some(policy) = selected.planner {
        tx.commit().await.map_err(internal)?;
        validate_revisions(&s, &policy, selected.ids).await?;
    }
    Ok(Json(view))
}

fn outcome_response((status, body): FlightOutcome) -> Response {
    (status, [("content-type", "application/json")], body).into_response()
}

fn admission_in_progress() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "BATCH_ADMISSION_IN_PROGRESS",
        "这本书已有批量任务正在加入队列，请稍候完成后再试。",
        RequestId,
    )
}

fn key_reused() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "IDEMPOTENCY_KEY_REUSED",
        "请为不同的请求使用新的标识",
        RequestId,
    )
}

fn nothing_to_queue() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "BATCH_NOTHING_TO_QUEUE",
        "没有需要排队的节",
        RequestId,
    )
}

async fn finalize_partial_batch_error(
    pool: &sqlx::SqlitePool,
    owner: &str,
    key: &str,
    digest: &str,
    batch_id: &str,
    err: ApiError,
) -> Result<(StatusCode, Value), ApiError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(internal)?;
    if let BatchIdemLookup::Completed(status, body) =
        lookup_batch_idempotency(&mut tx, owner, key, digest).await?
    {
        tx.commit().await.map_err(internal)?;
        return Ok((status, body));
    }
    let row = sqlx::query(
        "SELECT admission_state, next_ordinal, skipped_count, already_queued_count, chunks_committed
         FROM tts_batches WHERE id=? AND owner_id=?",
    )
    .bind(batch_id)
    .bind(owner)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let now = crate::auth::now_ms();
    if let Some(row) = row {
        let state: &str = row.get("admission_state");
        if state == "canceled" {
            let v = json!({
                "batch_id": batch_id,
                "queued": row.get::<i64, _>("next_ordinal"),
                "skipped": row.get::<i64, _>("skipped_count"),
                "already_queued": row.get::<i64, _>("already_queued_count"),
                "chunks": row.get::<i64, _>("chunks_committed").max(1),
            });
            upsert_idempotency_result(&mut tx, owner, key, digest, 201, &v.to_string(), now)
                .await?;
            tx.commit().await.map_err(internal)?;
            return Ok((StatusCode::CREATED, v));
        }
        if state == "admitting" {
            sqlx::query(
                "UPDATE tts_batches
                 SET admission_state='committed', idempotency_key=NULL, reserved_rank_end=NULL,
                     frozen_plan_json=NULL, updated_at_ms=?
                 WHERE id=? AND admission_state='admitting'",
            )
            .bind(now)
            .bind(batch_id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }
    let (status, body_str) = err.with_batch_id(batch_id.to_owned()).into_status_body();
    upsert_idempotency_result(
        &mut tx,
        owner,
        key,
        digest,
        status.as_u16() as i64,
        &body_str,
        now,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    let value: Value = serde_json::from_str(&body_str).map_err(internal)?;
    Ok((status, value))
}

async fn upsert_idempotency_result(
    c: &mut SqliteConnection,
    owner: &str,
    key: &str,
    digest: &str,
    status: i64,
    body: &str,
    now: i64,
) -> Result<(), ApiError> {
    let updated = sqlx::query(
        "UPDATE idempotency_keys
         SET response_status=?, response_body=?, created_at_ms=?
         WHERE user_id=? AND key=? AND request_sha256=? AND response_status<=0",
    )
    .bind(status)
    .bind(body)
    .bind(now)
    .bind(owner)
    .bind(key)
    .bind(digest)
    .execute(&mut *c)
    .await
    .map_err(internal)?
    .rows_affected();
    if updated == 0 {
        sqlx::query(
            "INSERT OR IGNORE INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
             VALUES(?,?,?,?,?,?)",
        )
        .bind(owner)
        .bind(key)
        .bind(digest)
        .bind(status)
        .bind(body)
        .bind(now)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_auto_split_admission(
    s: LibraryState,
    owner: String,
    book: String,
    key: String,
    digest: String,
    consent: Option<i64>,
    exceptions: String,
    mut input: Input,
) -> Result<(StatusCode, Value), ApiError> {
    let is_sections = matches!(input.scope, Scope::Sections { .. });
    // Step 1: check global idempotency table and any resumable checkpoint in a read tx.
    let mut read_tx = s.auth.pool.begin().await.map_err(internal)?;
    let lookup = lookup_batch_idempotency(&mut read_tx, &owner, &key, &digest).await?;
    let mut active_batch_id: Option<String> = match lookup {
        BatchIdemLookup::Completed(status, body) => return Ok((status, body)),
        BatchIdemLookup::Reserved { batch_id } => batch_id,
        BatchIdemLookup::Missing => None,
    };

    let mut validated_revisions = HashSet::new();
    let mut wav_verified = false;
    let mut preflight_ref_hash: Option<String> = None;

    if active_batch_id.is_none() {
        let existing = sqlx::query(
            "SELECT id, admission_state, request_sha256, next_ordinal, skipped_count, already_queued_count, chunks_committed
             FROM tts_batches WHERE owner_id=? AND idempotency_key=?",
        )
        .bind(&owner)
        .bind(&key)
        .fetch_optional(&mut *read_tx)
        .await
        .map_err(internal)?;
        if let Some(row) = existing {
            if row.get::<Option<&str>, _>("request_sha256") != Some(digest.as_str()) {
                return Err(key_reused());
            }
            if row.get::<&str, _>("admission_state") == "admitting" {
                active_batch_id = Some(row.get("id"));
            } else {
                let v = json!({
                    "batch_id": row.get::<String, _>("id"),
                    "queued": row.get::<i64, _>("next_ordinal"),
                    "skipped": row.get::<i64, _>("skipped_count"),
                    "already_queued": row.get::<i64, _>("already_queued_count"),
                    "chunks": row.get::<i64, _>("chunks_committed").max(1),
                });
                return Ok((StatusCode::CREATED, v));
            }
        }
    }

    if active_batch_id.is_some() {
        read_tx.commit().await.map_err(internal)?;
    } else {
        // Fresh submission: read-only preflight validates book, scope, voice/model,
        // reference WAV (once), quality consent, and every eligible section before
        // writing tx1 so deterministic 4xx errors produce zero dirty rows.
        if let Some(v) = consent {
            quality::grant(&mut read_tx, v).await?;
        }
        let context = FactoryContext {
            files: &s.files,
            exceptions: &exceptions,
        };
        let preflight = select_inner(
            &mut read_tx,
            &owner,
            &book,
            &input,
            false,
            true,
            None,
            Some(context),
        )
        .await?;
        if preflight.eligible == 0 {
            return Err(nothing_to_queue());
        }
        if let Some(prepared) = &preflight.factory {
            if input.expected_version.is_none() {
                input.expected_version = Some(prepared.reference_version);
            }
            preflight_ref_hash = Some(prepared.binding.reference_hash.clone());
            wav_verified = true;
        }
        validated_revisions = preflight.validated_revisions;
        read_tx.commit().await.map_err(internal)?;
    }

    // Step 2: chunked BEGIN IMMEDIATE write loop (at most MAX_BATCH_TX_JOBS per tx).
    let mut cached_plan: Option<FrozenBatchPlan> = None;
    let mut chunk_index = 0usize;
    loop {
        let mut tx = s
            .auth
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(internal)?;

        // Check global idempotency cache again inside write tx (e.g. concurrent cancel).
        match lookup_batch_idempotency(&mut tx, &owner, &key, &digest).await? {
            BatchIdemLookup::Completed(status, body) => return Ok((status, body)),
            BatchIdemLookup::Reserved { batch_id } => {
                if active_batch_id.is_none() {
                    active_batch_id = batch_id;
                }
            }
            BatchIdemLookup::Missing => {}
        }

        let is_resume_or_later_chunk = active_batch_id.is_some();
        let chunk_outcome: Result<(String, usize, usize, bool, Option<Value>), ApiError> = async {
            let (
                batch_id,
                plan,
                control_intent,
                mut plan_cursor,
                mut next_ordinal,
                mut skipped_total,
                mut already_queued_total,
                mut chunks_committed,
                reserved_start,
                reserved_end,
            ) = if let Some(id) = active_batch_id.clone() {
                let row = sqlx::query(
                    "SELECT admission_state, control_intent, frozen_plan_json, plan_cursor,
                            next_ordinal, skipped_count, already_queued_count, chunks_committed,
                            reserved_rank_start, reserved_rank_end
                     FROM tts_batches WHERE id=? AND owner_id=?",
                )
                .bind(&id)
                .bind(&owner)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
                let state: &str = row.get("admission_state");
                if state == "canceled" {
                    let next_ordinal = row.get::<i64, _>("next_ordinal") as usize;
                    let skipped_count = row.get::<i64, _>("skipped_count") as usize;
                    let already_queued_count = row.get::<i64, _>("already_queued_count") as usize;
                    let chunks = (row.get::<i64, _>("chunks_committed") as usize).max(1);
                    let now = crate::auth::now_ms();
                    sqlx::query(
                        "UPDATE tts_batches
                         SET idempotency_key=NULL, reserved_rank_end=NULL, frozen_plan_json=NULL, updated_at_ms=?
                         WHERE id=?",
                    )
                    .bind(now)
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                    let v = json!({
                        "batch_id": id,
                        "queued": next_ordinal,
                        "skipped": skipped_count,
                        "already_queued": already_queued_count,
                        "chunks": chunks,
                    });
                    upsert_idempotency_result(
                        &mut tx,
                        &owner,
                        &key,
                        &digest,
                        201,
                        &v.to_string(),
                        now,
                    )
                    .await?;
                    return Ok((id, 0, next_ordinal, false, Some(v)));
                }
                if state == "committed" {
                    let next_ordinal = row.get::<i64, _>("next_ordinal") as usize;
                    let skipped_count = row.get::<i64, _>("skipped_count") as usize;
                    let already_queued_count = row.get::<i64, _>("already_queued_count") as usize;
                    let chunks = (row.get::<i64, _>("chunks_committed") as usize).max(1);
                    let v = json!({
                        "batch_id": id,
                        "queued": next_ordinal,
                        "skipped": skipped_count,
                        "already_queued": already_queued_count,
                        "chunks": chunks,
                    });
                    return Ok((id, 0, next_ordinal, false, Some(v)));
                }
                let plan = if let Some(plan) = cached_plan.clone() {
                    plan
                } else {
                    let raw: String = row
                        .get::<Option<String>, _>("frozen_plan_json")
                        .ok_or_else(|| internal("missing frozen batch plan"))?;
                    let parsed: FrozenBatchPlan = serde_json::from_str(&raw).map_err(internal)?;
                    cached_plan = Some(parsed.clone());
                    parsed
                };
                let r_start = row.get::<Option<i64>, _>("reserved_rank_start").unwrap_or(0);
                let r_end = row.get::<Option<i64>, _>("reserved_rank_end").unwrap_or(-1);
                (
                    id,
                    plan,
                    row.get::<Option<String>, _>("control_intent"),
                    row.get::<i64, _>("plan_cursor").max(0) as usize,
                    row.get::<i64, _>("next_ordinal") as usize,
                    row.get::<i64, _>("skipped_count") as usize,
                    row.get::<i64, _>("already_queued_count") as usize,
                    row.get::<i64, _>("chunks_committed") as usize,
                    r_start,
                    r_end,
                )
            } else {
                let concurrent: bool = sqlx::query_scalar(
                    "SELECT EXISTS(
                        SELECT 1 FROM tts_batches
                        WHERE owner_id=? AND book_id=? AND admission_state='admitting'
                          AND (idempotency_key IS NULL OR idempotency_key<>?)
                    )",
                )
                .bind(&owner)
                .bind(&book)
                .bind(&key)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?;
                if concurrent {
                    return Err(admission_in_progress());
                }
                if let Some(v) = consent {
                    quality::grant(&mut tx, v).await?;
                }
                let (base_label, scope_json) =
                    validate_scope_and_base_label(&mut tx, &owner, &book, &input).await?;
                let context = FactoryContext {
                    files: &s.files,
                    exceptions: &exceptions,
                };
                let resolved = resolve_batch_selection(
                    &mut tx,
                    &owner,
                    &book,
                    &input,
                    !wav_verified,
                    None,
                    Some(context),
                )
                .await?;
                if let Some(prepared) = &resolved.factory {
                    if preflight_ref_hash.as_deref() != Some(prepared.binding.reference_hash.as_str())
                    {
                        let context = FactoryContext {
                            files: &s.files,
                            exceptions: &exceptions,
                        };
                        super::factory::verify_prepared_live(
                            &mut tx,
                            Some(context.files),
                            context.exceptions,
                            &owner,
                            prepared,
                        )
                        .await?;
                    }
                    wav_verified = true;
                }
                let initial = collect_initial_plan(
                    &mut tx,
                    &owner,
                    &book,
                    &input,
                    &scope_json,
                    &resolved,
                    &validated_revisions,
                )
                .await?;
                if initial.items.is_empty() {
                    return Err(nothing_to_queue());
                }
                let config = FrozenConfig::from_resolved(&input, &resolved);
                let plan = FrozenBatchPlan {
                    is_sections,
                    skip_existing: input.skip_existing,
                    base_label,
                    consent,
                    config,
                    items: initial.items,
                };
                let frozen_plan_json = serde_json::to_string(&plan).map_err(internal)?;
                cached_plan = Some(plan.clone());

                let r_start = next_queue_rank(&mut tx).await?;
                let r_end = r_start + plan.items.len().max(1) as i64 - 1;
                let id = uuid::Uuid::new_v4().to_string();
                let now = crate::auth::now_ms();
                let label = format_batch_label(&plan.base_label, plan.is_sections, 0);
                sqlx::query(
                    "INSERT INTO tts_batches(
                        id, owner_id, book_id, label, created_at_ms,
                        admission_state, control_intent, idempotency_key, request_sha256, base_label,
                        frozen_plan_json, plan_cursor,
                        next_ordinal, skipped_count, already_queued_count, chunks_committed,
                        reserved_rank_start, reserved_rank_end, updated_at_ms
                    ) VALUES(?,?,?,?,?,'admitting',NULL,?,?,?,?,0,0,?,?,0,?,?,?)",
                )
                .bind(&id)
                .bind(&owner)
                .bind(&book)
                .bind(&label)
                .bind(now)
                .bind(&key)
                .bind(&digest)
                .bind(&plan.base_label)
                .bind(&frozen_plan_json)
                .bind(initial.skipped as i64)
                .bind(initial.already_queued as i64)
                .bind(r_start)
                .bind(r_end)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                // Globally reserve (owner, key) in idempotency_keys inside tx1 so no
                // other endpoint can hijack this key while chunks 2..K are admitting.
                sqlx::query(
                    "INSERT INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
                     VALUES(?,?,?,0,?,?)",
                )
                .bind(&owner)
                .bind(&key)
                .bind(&digest)
                .bind(json!({"batch_id": &id}).to_string())
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                (
                    id,
                    plan,
                    None,
                    0usize,
                    0usize,
                    initial.skipped,
                    initial.already_queued,
                    0usize,
                    r_start,
                    r_end,
                )
            };

            let prepared = plan.config.to_prepared(&owner)?;
            if is_resume_or_later_chunk {
                let context = FactoryContext {
                    files: &s.files,
                    exceptions: &exceptions,
                };
                verify_frozen_config_live(
                    &mut tx,
                    &owner,
                    &book,
                    &plan.config,
                    prepared.as_ref(),
                    plan.consent,
                    !wav_verified,
                    &context,
                )
                .await?;
                if prepared.is_some() {
                    wav_verified = true;
                }
            }

            let initial_status = if control_intent.as_deref() == Some("pause") {
                "paused"
            } else {
                "queued"
            };
            let mut inserted = 0usize;
            while plan_cursor < plan.items.len() && inserted < MAX_BATCH_TX_JOBS {
                let page_end = (plan_cursor + 128).min(plan.items.len());
                let page = &plan.items[plan_cursor..page_end];

                let (in_batch, has_audio, duplicates) = if is_resume_or_later_chunk {
                    let section_ids: Vec<&str> =
                        page.iter().map(|[sid, _]| sid.as_str()).collect();
                    let section_ids_json = serde_json::to_string(&section_ids).map_err(internal)?;
                    let in_batch: HashSet<String> = sqlx::query_scalar(
                        "SELECT section_id FROM tts_jobs
                         WHERE batch_id=? AND section_id IN (SELECT value FROM json_each(?))",
                    )
                    .bind(&batch_id)
                    .bind(&section_ids_json)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(internal)?
                    .into_iter()
                    .collect();
                    let has_audio: HashSet<(String, String)> = if plan.skip_existing {
                        sqlx::query_as(
                            "SELECT section_id, section_revision_id FROM eligible_recordings
                             WHERE section_id IN (SELECT value FROM json_each(?))",
                        )
                        .bind(&section_ids_json)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(internal)?
                        .into_iter()
                        .collect()
                    } else {
                        HashSet::new()
                    };
                    let check_revs: Vec<&str> = page
                        .iter()
                        .filter(|[sid, rev]| {
                            !in_batch.contains(sid.as_str())
                                && !has_audio.contains(&(sid.clone(), rev.clone()))
                        })
                        .map(|[_, rev]| rev.as_str())
                        .collect();
                    let duplicates = active_duplicates_for_frozen(
                        &mut tx,
                        &owner,
                        &plan.config,
                        prepared.as_ref(),
                        &check_revs,
                    )
                    .await?;
                    (in_batch, has_audio, duplicates)
                } else {
                    (HashSet::new(), HashSet::new(), HashSet::new())
                };

                for [section_id, revision_id] in page {
                    if in_batch.contains(section_id.as_str()) {
                        plan_cursor += 1;
                        continue;
                    }
                    if has_audio.contains(&(section_id.clone(), revision_id.clone())) {
                        skipped_total += 1;
                        plan_cursor += 1;
                        continue;
                    }
                    if duplicates.contains(revision_id.as_str()) {
                        already_queued_total += 1;
                        plan_cursor += 1;
                        continue;
                    }
                    if inserted >= MAX_BATCH_TX_JOBS {
                        break;
                    }
                    let ordinal = next_ordinal + inserted;
                    let planned_rank = reserved_start + ordinal as i64;
                    let rank = if reserved_end >= reserved_start && planned_rank <= reserved_end {
                        planned_rank
                    } else {
                        next_queue_rank(&mut tx).await?
                    };
                    let job_id = if let Some(prepared) = prepared.as_ref() {
                        super::factory::admit_prepared_frozen_at(
                            &mut tx,
                            prepared,
                            &owner,
                            section_id,
                            revision_id,
                            Some(rank),
                            initial_status,
                        )
                        .await?
                    } else {
                        admit_frozen_standard_at(
                            &mut tx,
                            &owner,
                            section_id,
                            revision_id,
                            &plan.config,
                            plan.consent,
                            rank,
                            initial_status,
                        )
                        .await?
                    };
                    sqlx::query("UPDATE tts_jobs SET batch_id=?,batch_ordinal=? WHERE id=?")
                        .bind(&batch_id)
                        .bind(ordinal as i64)
                        .bind(job_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
                    inserted += 1;
                    plan_cursor += 1;
                }
            }

            let has_more = plan_cursor < plan.items.len();
            next_ordinal += inserted;
            if inserted > 0 {
                chunks_committed += 1;
            }
            let now = crate::auth::now_ms();
            let label = format_batch_label(&plan.base_label, plan.is_sections, next_ordinal);

            if !has_more {
                if next_ordinal == 0 {
                    return Err(nothing_to_queue());
                }
                let chunks = chunks_committed.max(1);
                sqlx::query(
                    "UPDATE tts_batches
                     SET admission_state='committed', idempotency_key=NULL, reserved_rank_end=NULL,
                         frozen_plan_json=NULL, label=?, plan_cursor=?,
                         next_ordinal=?, skipped_count=?, already_queued_count=?, chunks_committed=?, updated_at_ms=?
                     WHERE id=?",
                )
                .bind(&label)
                .bind(plan_cursor as i64)
                .bind(next_ordinal as i64)
                .bind(skipped_total as i64)
                .bind(already_queued_total as i64)
                .bind(chunks as i64)
                .bind(now)
                .bind(&batch_id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                let v = json!({
                    "batch_id": batch_id,
                    "queued": next_ordinal,
                    "skipped": skipped_total,
                    "already_queued": already_queued_total,
                    "chunks": chunks,
                });
                upsert_idempotency_result(
                    &mut tx,
                    &owner,
                    &key,
                    &digest,
                    201,
                    &v.to_string(),
                    now,
                )
                .await?;
                Ok((batch_id, inserted, next_ordinal, false, Some(v)))
            } else {
                sqlx::query(
                    "UPDATE tts_batches
                     SET label=?, plan_cursor=?,
                         next_ordinal=?, skipped_count=?, already_queued_count=?, chunks_committed=?, updated_at_ms=?
                     WHERE id=?",
                )
                .bind(&label)
                .bind(plan_cursor as i64)
                .bind(next_ordinal as i64)
                .bind(skipped_total as i64)
                .bind(already_queued_total as i64)
                .bind(chunks_committed as i64)
                .bind(now)
                .bind(&batch_id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                Ok((batch_id, inserted, next_ordinal, true, None))
            }
        }
        .await;

        match chunk_outcome {
            Ok((batch_id, inserted, total_inserted, has_more, done_value)) => {
                tx.commit().await.map_err(internal)?;
                active_batch_id = Some(batch_id.clone());
                #[cfg(test)]
                {
                    let action = test_hooks::after_chunk(
                        &key,
                        test_hooks::ChunkEvent {
                            batch_id: batch_id.clone(),
                            chunk_index,
                            inserted_in_tx: inserted,
                            total_inserted,
                            has_more,
                        },
                    )
                    .await;
                    if action == test_hooks::HookAction::AbortCrash {
                        return Err(ApiError::internal(RequestId));
                    }
                }
                let _ = (inserted, total_inserted, chunk_index);
                chunk_index += 1;
                if let Some(v) = done_value {
                    return Ok((StatusCode::CREATED, v));
                }
                if !has_more {
                    return Err(ApiError::internal(RequestId));
                }
                tokio::task::yield_now().await;
            }
            Err(err) => {
                let _ = tx.rollback().await;
                // If an unrecoverable deterministic 4xx happens after chunk 1 already
                // committed, finalize the partial batch and persist a replayable error
                // containing batch_id in idempotency_keys so the book lock is released
                // and replaying the same key never creates duplicate jobs.
                if is_resume_or_later_chunk && err.status().is_client_error() {
                    if let Some(id) = &active_batch_id {
                        return finalize_partial_batch_error(
                            &s.auth.pool,
                            &owner,
                            &key,
                            &digest,
                            id,
                            err,
                        )
                        .await;
                    }
                }
                return Err(err);
            }
        }
    }
}

pub(super) async fn submit(
    State(s): State<LibraryState>,
    Path(book): Path<String>,
    h: HeaderMap,
    axum::Extension(exceptions): axum::Extension<String>,
    axum::Extension(flights): axum::Extension<AdmissionFlights>,
    StrictJson(mut input): StrictJson<Input>,
) -> Result<Response, ApiError> {
    let plan = requested(&h, input.cosy_readings.as_deref(), input.cosy_seed, None)?;
    if plan.is_some() {
        return submit_planner(s, book, h, exceptions, input).await;
    }

    let (mut tx, u) = crate::library::begin_checked(&s, &h, false, true).await?;
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?
        .to_owned();
    let consent = quality::consent(&h)?;
    if factory_input(&mut tx, &input).await?
        && (consent.is_some()
            || h.contains_key("x-tts-planner")
            || input.narration_auto.is_some()
            || input.cosy_readings.is_some()
            || input.cosy_seed.is_some())
    {
        return Err(invalid());
    }
    if input.narration_auto.is_some() {
        return Err(invalid());
    }
    let scope = match &input.scope {
        Scope::Book => json!({"kind":"book"}),
        Scope::Chapter { chapter_id } => json!({"kind":"chapter","chapter_id":chapter_id}),
        Scope::Sections { section_ids } => json!({"kind":"sections","section_ids":section_ids}),
    };
    let mut identity = json!({
        "book": book,
        "scope": scope,
        "model_id": input.model_id,
        "voice_key": input.voice_key,
        "options": input.options,
        "skip_existing": input.skip_existing
    });
    if let Some(id) = &input.preset_id {
        identity["preset_id"] = json!(id);
    }
    if let Some(id) = &input.reference_voice_id {
        identity["reference_voice_id"] = json!(id);
    }
    if let Some(v) = consent {
        identity["quality_version"] = json!(v);
    }
    let bytes = identity.to_string();
    let digest = format!("{:x}", Sha256::digest(bytes.as_bytes()));
    // Replay cached completed idempotency result (normalizing legacy rows without
    // chunks) or reject mismatched body against a reserved/completed key.
    if let BatchIdemLookup::Completed(status, value) =
        lookup_batch_idempotency(&mut tx, &u, &key, &digest).await?
    {
        return Ok(outcome_response((status, value.to_string())));
    }
    // Reject mismatched request body against an active admitting checkpoint immediately.
    if let Some(existing_sha) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT request_sha256 FROM tts_batches WHERE owner_id=? AND idempotency_key=?",
    )
    .bind(&u)
    .bind(&key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    {
        if existing_sha.as_deref() != Some(digest.as_str()) {
            return Err(key_reused());
        }
    }
    input.expected_version = selection_version(&h, input.preset_id.is_some())?;
    drop(tx);

    // Join an in-flight single-flight task for the same (owner, idempotency_key),
    // or spawn a detached task so client disconnection does not abort chunk 2..K.
    let flight_key = (u.clone(), key.clone());
    let mut rx = {
        let mut map = flights.0.lock().map_err(internal)?;
        if let Some(entry) = map.get(&flight_key) {
            if entry.request_sha256 != digest {
                return Err(key_reused());
            }
            entry.rx.clone()
        } else {
            let (tx_watch, rx_watch) = watch::channel(None);
            map.insert(
                flight_key.clone(),
                FlightEntry {
                    request_sha256: digest.clone(),
                    rx: rx_watch.clone(),
                },
            );
            let guard = FlightGuard {
                flights: flights.clone(),
                key: flight_key,
                tx: tx_watch,
                sent: false,
            };
            tokio::spawn(async move {
                let outcome = match run_auto_split_admission(
                    s, u, book, key, digest, consent, exceptions, input,
                )
                .await
                {
                    Ok((status, body)) => (status, body.to_string()),
                    Err(err) => err.into_status_body(),
                };
                guard.finish(outcome);
            });
            rx_watch
        }
    };

    loop {
        if let Some(outcome) = rx.borrow_and_update().clone() {
            return Ok(outcome_response(outcome));
        }
        if rx.changed().await.is_err() {
            return Err(ApiError::internal(RequestId));
        }
    }
}

async fn submit_planner(
    s: LibraryState,
    book: String,
    h: HeaderMap,
    exceptions: String,
    mut input: Input,
) -> Result<Response, ApiError> {
    let (mut tx, u) = crate::library::begin_checked(&s, &h, false, true).await?;
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?;
    let consent = quality::consent(&h)?;
    if factory_input(&mut tx, &input).await? {
        return Err(invalid());
    }
    let scope = match &input.scope {
        Scope::Book => json!({"kind":"book"}),
        Scope::Chapter { chapter_id } => json!({"kind":"chapter","chapter_id":chapter_id}),
        Scope::Sections { section_ids } => json!({"kind":"sections","section_ids":section_ids}),
    };
    let mut identity = json!({
        "book": book,
        "scope": scope,
        "model_id": input.model_id,
        "voice_key": input.voice_key,
        "options": input.options,
        "skip_existing": input.skip_existing
    });
    if let Some(id) = &input.preset_id {
        identity["preset_id"] = json!(id);
    }
    if let Some(id) = &input.reference_voice_id {
        identity["reference_voice_id"] = json!(id);
    }
    if let Some(v) = consent {
        identity["quality_version"] = json!(v);
    }
    let plan = requested(&h, input.cosy_readings.as_deref(), input.cosy_seed, None)?;
    if let Some(chosen) = plan {
        identity["planner"] = json!(chosen.version);
        if let Some(raw) = chosen.readings {
            identity["cosy_readings"] = json!(raw);
        }
        if let Some(seed) = chosen.seed {
            identity["cosy_seed"] = json!(seed);
        }
    }
    if let Some(grant) = &input.narration_auto {
        if consent.is_some()
            || plan.is_none_or(|p| !crate::tts::planner::narration_version(p.version))
        {
            return Err(invalid());
        }
        identity["cosy_auto"] = json!(grant);
    }
    let bytes = identity.to_string();
    if let Some(response) = replay_batch_generation(&mut tx, &u, key, &bytes).await? {
        return Ok(response);
    }
    input.expected_version = selection_version(&h, input.preset_id.is_some())?;
    let read = select(&mut tx, &u, &book, &input, false, plan, None).await?;
    tx.commit().await.map_err(internal)?;
    validate_revisions(&s, read.planner.as_deref().ok_or_else(invalid)?, read.ids).await?;
    let (mut tx, owner) = begin(&s, &h, true).await?;
    if owner != u {
        return Err(missing());
    }
    if let Some(response) = replay_batch_generation(&mut tx, &u, key, &bytes).await? {
        return Ok(response);
    }
    let concurrent: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tts_batches WHERE owner_id=? AND book_id=? AND admission_state='admitting')",
    )
    .bind(&u)
    .bind(&book)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if concurrent {
        return Err(admission_in_progress());
    }
    let context = FactoryContext {
        files: &s.files,
        exceptions: &exceptions,
    };
    let selected = select(&mut tx, &u, &book, &input, true, plan, Some(context)).await?;
    if read.stamp != selected.stamp {
        return Err(invalid());
    }
    if selected.ids.is_empty() {
        return Err(nothing_to_queue());
    }
    let batch = uuid::Uuid::new_v4().to_string();
    let now = crate::auth::now_ms();
    sqlx::query(
        "INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms,admission_state,base_label,next_ordinal,skipped_count,already_queued_count,chunks_committed,updated_at_ms)
         VALUES(?,?,?,?,?,'committed',?,?,?,?,1,?)",
    )
    .bind(&batch)
    .bind(&u)
    .bind(&book)
    .bind(&selected.label)
    .bind(now)
    .bind(&selected.base_label)
    .bind(selected.ids.len() as i64)
    .bind(selected.skipped as i64)
    .bind(selected.already_queued as i64)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    for (ordinal, section) in selected.ids.iter().enumerate() {
        let id = admit_with_policy(
            &mut tx,
            &u,
            section,
            Generate {
                expected_version: input.expected_version,
                preset_id: input.preset_id.clone(),
                model_id: input.model_id.clone(),
                voice_key: input.voice_key.clone(),
                options: input.options.clone(),
                options_supplied: input.options_supplied,
                reference_voice_id: input.reference_voice_id.clone(),
            },
            plan,
        )
        .await?;
        if let Some(grant) = &input.narration_auto {
            automatic::enroll(&mut tx, &id, grant, &stamp_token(selected.stamp)).await?;
        } else {
            crate::tts::reading_ai::workflow::check_required(&mut tx, &id).await?;
        }
        quality::enroll(&mut tx, &id, consent).await?;
        sqlx::query("UPDATE tts_jobs SET batch_id=?,batch_ordinal=? WHERE id=?")
            .bind(&batch)
            .bind(ordinal as i64)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    let v = json!({
        "batch_id": batch,
        "queued": selected.ids.len(),
        "skipped": selected.skipped,
        "already_queued": selected.already_queued,
        "chunks": 1
    });
    sqlx::query(
        "INSERT INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
         VALUES(?,?,?,201,?,?)",
    )
    .bind(&u)
    .bind(key)
    .bind(format!("{:x}", Sha256::digest(bytes.as_bytes())))
    .bind(v.to_string())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

struct ControlStepResult {
    processed: usize,
    has_more: bool,
}

#[allow(clippy::too_many_arguments)]
async fn execute_control_chunk(
    tx: &mut SqliteConnection,
    files: &crate::files::Files,
    batch_id: &str,
    owner: &str,
    action: &str,
    epoch: i64,
    cursor_ord: i64,
    cursor_job_id: &str,
    wav_cache: &mut super::factory::WavVerificationCache,
) -> Result<ControlStepResult, ApiError> {
    let limit = (MAX_BATCH_TX_JOBS + 1) as i64;
    let (processed, has_more, next_cursor) = if action == "retry" {
        let rows = sqlx::query(
            "SELECT j.*, coalesce(j.batch_ordinal, 0) AS ord,
                    (SELECT kind FROM tts_providers WHERE id=j.provider_id) AS provider_kind
             FROM tts_jobs j
             WHERE j.batch_id=? AND j.owner_id=? AND j.kind='section' AND j.status='failed'
               AND (coalesce(j.batch_ordinal, 0), j.id) > (?, ?)
             ORDER BY coalesce(j.batch_ordinal, 0), j.id
             LIMIT ?",
        )
        .bind(batch_id)
        .bind(owner)
        .bind(cursor_ord)
        .bind(cursor_job_id)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let has_more = rows.len() > MAX_BATCH_TX_JOBS;
        let slice = &rows[..rows.len().min(MAX_BATCH_TX_JOBS)];
        let next_cursor = slice
            .last()
            .map(|last| (last.get::<i64, _>("ord"), last.get::<String, _>("id")));
        for row in slice {
            let job_id: &str = row.get("id");
            if row.get::<Option<&str>, _>("provider_kind") == Some("factory") {
                super::factory::retry_for_batch(tx, row, files, wav_cache).await?;
            } else {
                match control_job_inner(
                    tx,
                    owner,
                    job_id,
                    "retry",
                    ControlSource::Indirect,
                    None,
                    None,
                )
                .await
                {
                    Ok(()) => {}
                    Err(err) if err.status().is_server_error() => return Err(err),
                    Err(_) => {}
                }
            }
        }
        (slice.len(), has_more, next_cursor)
    } else {
        let rows = sqlx::query(
            "SELECT id, status, control, error_code, coalesce(batch_ordinal, 0) AS ord
             FROM tts_jobs
             WHERE batch_id=? AND owner_id=? AND status IN ('running','queued','retry_wait','paused')
               AND (coalesce(batch_ordinal, 0), id) > (?, ?)
             ORDER BY coalesce(batch_ordinal, 0), id
             LIMIT ?",
        )
        .bind(batch_id)
        .bind(owner)
        .bind(cursor_ord)
        .bind(cursor_job_id)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let has_more = rows.len() > MAX_BATCH_TX_JOBS;
        let slice = &rows[..rows.len().min(MAX_BATCH_TX_JOBS)];
        let next_cursor = slice
            .last()
            .map(|last| (last.get::<i64, _>("ord"), last.get::<String, _>("id")));
        for row in slice {
            let status: &str = row.get("status");
            if action == "resume" {
                if owner_confirmation_required(row.get("error_code")) {
                    continue;
                }
                if status == "running" && row.get::<Option<&str>, _>("control") == Some("pause") {
                    sqlx::query("UPDATE tts_jobs SET control=NULL,updated_at_ms=? WHERE id=?")
                        .bind(crate::auth::now_ms())
                        .bind(row.get::<&str, _>("id"))
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
                } else if status == "paused" && !quality::blocked(tx, row.get("id"), status).await?
                {
                    // Revoked clone permissions or a changed reference are local
                    // to this member. Leave it paused, including its call ledger.
                    let mut member = sqlx::Connection::begin(&mut *tx).await.map_err(internal)?;
                    match apply_control(&mut member, owner, row.get("id"), action).await {
                        Ok(()) => member.commit().await.map_err(internal)?,
                        Err(err) if err.status().is_client_error() => {
                            member.rollback().await.map_err(internal)?;
                        }
                        Err(err) => return Err(err),
                    }
                }
            } else if action == "cancel" || status != "paused" {
                apply_control(tx, owner, row.get("id"), action).await?;
            }
        }
        (slice.len(), has_more, next_cursor)
    };

    let now = crate::auth::now_ms();
    if has_more {
        let (next_ord, next_id) = next_cursor.unwrap_or((cursor_ord, cursor_job_id.to_owned()));
        sqlx::query(
            "UPDATE tts_batches
             SET pending_control_ord=?, pending_control_job_id=?, updated_at_ms=?
             WHERE id=? AND control_epoch=?",
        )
        .bind(next_ord)
        .bind(&next_id)
        .bind(now)
        .bind(batch_id)
        .bind(epoch)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    } else {
        sqlx::query(
            "UPDATE tts_batches
             SET pending_control=NULL, pending_control_ord=-1, pending_control_job_id='', updated_at_ms=?
             WHERE id=? AND control_epoch=?",
        )
        .bind(now)
        .bind(batch_id)
        .bind(epoch)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    Ok(ControlStepResult {
        processed,
        has_more,
    })
}

/// 恢复因进程中断尚未处理完的跨片批次控制（每事务最多 2,000 条，遵循控制版本号）。
pub(crate) async fn drain_pending_controls(
    pool: &sqlx::SqlitePool,
    files: &crate::files::Files,
) -> Result<(), ApiError> {
    let pending: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, owner_id FROM tts_batches
         WHERE pending_control IS NOT NULL
         ORDER BY coalesce(updated_at_ms, created_at_ms), id",
    )
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    let mut failure = None;
    for (batch_id, owner) in pending {
        // A broken checkpoint must not block other owners' pause/cancel.
        // Keep its cursor for the next pass and surface the error afterwards.
        if let Err(err) = drain_batch_control(pool, files, &batch_id, &owner).await {
            failure.get_or_insert(err);
        }
    }
    failure.map_or(Ok(()), Err)
}

async fn drain_batch_control(
    pool: &sqlx::SqlitePool,
    files: &crate::files::Files,
    batch_id: &str,
    owner: &str,
) -> Result<(), ApiError> {
    let mut wav_cache = super::factory::WavVerificationCache::new();
    loop {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(internal)?;
        let row = sqlx::query(
            "SELECT control_epoch, pending_control, pending_control_ord, pending_control_job_id
                 FROM tts_batches WHERE id=? AND owner_id=?",
        )
        .bind(batch_id)
        .bind(owner)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some(row) = row else {
            tx.commit().await.map_err(internal)?;
            break;
        };
        let Some(action) = row.get::<Option<String>, _>("pending_control") else {
            tx.commit().await.map_err(internal)?;
            break;
        };
        let epoch: i64 = row.get("control_epoch");
        let cursor_ord: i64 = row.get("pending_control_ord");
        let cursor_job_id: String = row.get("pending_control_job_id");
        let step = execute_control_chunk(
            &mut tx,
            files,
            batch_id,
            owner,
            &action,
            epoch,
            cursor_ord,
            &cursor_job_id,
            &mut wav_cache,
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        if !step.has_more {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}

pub(super) async fn control(
    State(s): State<LibraryState>,
    Path((id, action)): Path<(String, String)>,
    h: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !["pause", "resume", "cancel", "retry"].contains(&action.as_str()) {
        return Err(missing());
    }
    let (mut tx, u) = begin(&s, &h, true).await?;
    let batch_row = sqlx::query(
        "SELECT admission_state, control_epoch, pending_control, pending_control_ord, pending_control_job_id,
                idempotency_key, request_sha256, next_ordinal, skipped_count, already_queued_count, chunks_committed
         FROM tts_batches WHERE id=? AND owner_id=?",
    )
    .bind(&id)
    .bind(&u)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;

    let now = crate::auth::now_ms();
    let existing_epoch: i64 = batch_row.get("control_epoch");
    let existing_pending: Option<String> = batch_row.get("pending_control");
    // Retry only touches failed members. It cannot replace a pending
    // pause/resume cursor, even when there are no failed members to retry.
    if let Some(pending) = existing_pending.as_deref() {
        if (action == "retry" && pending != "retry") || (pending == "retry" && action == "resume") {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "BATCH_CONTROL_BUSY",
                "该批次正在处理其他操作，请稍后重试。",
                RequestId,
            ));
        }
    }
    let (effective_action, my_epoch, start_ord, start_job_id) = if let Some(pending) =
        existing_pending.filter(|pending| pending == "cancel" || *pending == action)
    {
        // Repeated controls join the same cursor. Cancellation is final.
        (
            pending,
            existing_epoch,
            batch_row.get::<i64, _>("pending_control_ord"),
            batch_row.get::<String, _>("pending_control_job_id"),
        )
    } else {
        let next_epoch = existing_epoch + 1;
        sqlx::query(
            "UPDATE tts_batches
                 SET control_epoch=?, pending_control=?, pending_control_ord=-1,
                     pending_control_job_id='', updated_at_ms=?
                 WHERE id=? AND owner_id=?",
        )
        .bind(next_epoch)
        .bind(&action)
        .bind(now)
        .bind(&id)
        .bind(&u)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if batch_row.get::<&str, _>("admission_state") == "admitting" {
            match action.as_str() {
                "cancel" => {
                    sqlx::query(
                            "UPDATE tts_batches
                             SET admission_state='canceled', control_intent='cancel',
                                 idempotency_key=NULL, reserved_rank_end=NULL, frozen_plan_json=NULL,
                                 updated_at_ms=?
                             WHERE id=? AND owner_id=? AND admission_state='admitting'",
                        )
                        .bind(now)
                        .bind(&id)
                        .bind(&u)
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
                    // Finalize the globally reserved idempotency key so a late retry
                    // after crash or disconnect never resurrects a canceled batch.
                    if let (Some(idem_key), Some(req_sha)) = (
                        batch_row.get::<Option<String>, _>("idempotency_key"),
                        batch_row.get::<Option<String>, _>("request_sha256"),
                    ) {
                        let v = json!({
                            "batch_id": id,
                            "queued": batch_row.get::<i64, _>("next_ordinal"),
                            "skipped": batch_row.get::<i64, _>("skipped_count"),
                            "already_queued": batch_row.get::<i64, _>("already_queued_count"),
                            "chunks": batch_row.get::<i64, _>("chunks_committed").max(1),
                        });
                        upsert_idempotency_result(
                            &mut tx,
                            &u,
                            &idem_key,
                            &req_sha,
                            201,
                            &v.to_string(),
                            now,
                        )
                        .await?;
                    }
                }
                "pause" => {
                    sqlx::query(
                        "UPDATE tts_batches SET control_intent='pause', updated_at_ms=?
                             WHERE id=? AND owner_id=? AND admission_state='admitting'",
                    )
                    .bind(now)
                    .bind(&id)
                    .bind(&u)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                }
                "resume" => {
                    sqlx::query(
                        "UPDATE tts_batches SET control_intent=NULL, updated_at_ms=?
                             WHERE id=? AND owner_id=? AND admission_state='admitting'",
                    )
                    .bind(now)
                    .bind(&id)
                    .bind(&u)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                }
                _ => {}
            }
        }
        (action, next_epoch, -1, String::new())
    };

    let mut wav_cache = super::factory::WavVerificationCache::new();
    let first_step = execute_control_chunk(
        &mut tx,
        &s.files,
        &id,
        &u,
        &effective_action,
        my_epoch,
        start_ord,
        &start_job_id,
        &mut wav_cache,
    )
    .await?;
    if !first_step.has_more {
        let v = views::queue(&mut tx, &u).await?;
        tx.commit().await.map_err(internal)?;
        return Ok(Json(v));
    }
    tx.commit().await.map_err(internal)?;

    // Run remaining control chunks in a detached task so client disconnection does
    // not leave a batch half-controlled, while enforcing control_epoch isolation.
    let (res_tx, res_rx) = oneshot::channel::<Result<Value, ApiError>>();
    let s_bg = s.clone();
    let id_bg = id.clone();
    let u_bg = u.clone();
    let action_bg = effective_action.clone();
    tokio::spawn(async move {
        let outcome: Result<Value, ApiError> = async {
            let mut chunk_index = 0usize;
            #[cfg(test)]
            {
                let hook_action = test_hooks::after_control_chunk(
                    &id_bg,
                    &action_bg,
                    test_hooks::ControlChunkEvent {
                        batch_id: id_bg.clone(),
                        action: action_bg.clone(),
                        epoch: my_epoch,
                        chunk_index,
                        processed_in_tx: first_step.processed,
                        has_more: true,
                    },
                )
                .await;
                if hook_action == test_hooks::HookAction::AbortCrash {
                    return Err(ApiError::internal(RequestId));
                }
            }
            let _ = first_step.processed;
            loop {
                chunk_index += 1;
                tokio::task::yield_now().await;
                let mut tx = s_bg
                    .auth
                    .pool
                    .begin_with("BEGIN IMMEDIATE")
                    .await
                    .map_err(internal)?;
                let row = sqlx::query(
                    "SELECT control_epoch, pending_control, pending_control_ord, pending_control_job_id
                     FROM tts_batches WHERE id=? AND owner_id=?",
                )
                .bind(&id_bg)
                .bind(&u_bg)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?;
                let still_owner = row.as_ref().is_some_and(|r| {
                    r.get::<i64, _>("control_epoch") == my_epoch
                        && r.get::<Option<&str>, _>("pending_control") == Some(action_bg.as_str())
                });
                if !still_owner {
                    // Superseded by a newer control epoch or completed cooperatively.
                    let v = views::queue(&mut tx, &u_bg).await?;
                    tx.commit().await.map_err(internal)?;
                    return Ok(v);
                }
                let row = row.unwrap();
                let cursor_ord: i64 = row.get("pending_control_ord");
                let cursor_job_id: String = row.get("pending_control_job_id");
                let step = execute_control_chunk(
                    &mut tx,
                    &s_bg.files,
                    &id_bg,
                    &u_bg,
                    &action_bg,
                    my_epoch,
                    cursor_ord,
                    &cursor_job_id,
                    &mut wav_cache,
                )
                .await?;
                if !step.has_more {
                    let v = views::queue(&mut tx, &u_bg).await?;
                    tx.commit().await.map_err(internal)?;
                    return Ok(v);
                }
                tx.commit().await.map_err(internal)?;
                #[cfg(test)]
                {
                    let hook_action = test_hooks::after_control_chunk(
                        &id_bg,
                        &action_bg,
                        test_hooks::ControlChunkEvent {
                            batch_id: id_bg.clone(),
                            action: action_bg.clone(),
                            epoch: my_epoch,
                            chunk_index,
                            processed_in_tx: step.processed,
                            has_more: true,
                        },
                    )
                    .await;
                    if hook_action == test_hooks::HookAction::AbortCrash {
                        return Err(ApiError::internal(RequestId));
                    }
                }
                let _ = (chunk_index, step.processed);
            }
        }
        .await;
        let _ = res_tx.send(outcome);
    });

    let value = res_rx.await.map_err(|_| ApiError::internal(RequestId))??;
    Ok(Json(value))
}
