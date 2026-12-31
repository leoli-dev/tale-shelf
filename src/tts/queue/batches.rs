//! 批量准入沿用单节任务的身份判定、校验和后台任务控制。
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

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

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum HookAction {
        Continue,
        AbortCrash,
    }

    pub(crate) type HookFn =
        Arc<dyn Fn(ChunkEvent) -> Pin<Box<dyn Future<Output = HookAction> + Send>> + Send + Sync>;

    static HOOKS: LazyLock<Mutex<HashMap<String, HookFn>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) struct HookGuard(String);

    impl Drop for HookGuard {
        fn drop(&mut self) {
            if let Ok(mut map) = HOOKS.lock() {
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
    planner: Option<String>,
    canonical: Value,
    factory: Option<super::factory::Prepared>,
}

type SectionCursor = (i64, String, i64, String);

struct SliceResult {
    ids: Vec<String>,
    skipped: usize,
    already_queued: usize,
    cursor: SectionCursor,
    has_more: bool,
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
            planner: None,
            canonical,
            factory: Some(prepared),
        })
    } else {
        let (m, voice, options, _) = Generate {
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
        if let Some(id) = &input.reference_voice_id {
            super::require_reference_for_provider(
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
        }
        let planner = freeze(c, plan, &m, &options, None).await?;
        let canonical: Value = serde_json::from_str(&options).map_err(internal)?;
        Ok(ResolvedBatchSelection {
            model: m,
            voice,
            options,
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

#[allow(clippy::too_many_arguments)]
async fn select_slice(
    c: &mut SqliteConnection,
    owner: &str,
    book: &str,
    input: &Input,
    scope_json: &str,
    resolved: &ResolvedBatchSelection,
    batch_id: &str,
    start_cursor: SectionCursor,
    max_jobs: usize,
) -> Result<SliceResult, ApiError> {
    let mut ids = Vec::new();
    let mut skipped = 0usize;
    let mut already_queued = 0usize;
    let mut cursor = start_cursor;
    let mut has_more = false;
    loop {
        let audio = if input.skip_existing {
            "EXISTS(SELECT 1 FROM eligible_recordings a WHERE a.section_id=s.id AND a.section_revision_id=s.current_revision_id)"
        } else {
            "0"
        };
        let mut prefix_query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(format!(
            "SELECT s.id,s.current_revision_id,c.position AS cp,c.id AS cid,s.position AS sp,{audio} AS has_audio,
             EXISTS(SELECT 1 FROM tts_jobs bj WHERE bj.batch_id="
        ));
        prefix_query
            .push_bind(batch_id)
            .push(" AND bj.section_id=s.id) AS in_batch");
        if matches!(input.scope, Scope::Sections { .. }) {
            prefix_query
                .push(" FROM json_each(")
                .push_bind(scope_json)
                .push(") selected CROSS JOIN sections s ON s.id=selected.value JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=")
                .push_bind(book);
        } else {
            prefix_query
                .push(" FROM sections s JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=")
                .push_bind(book);
        }
        if let Scope::Chapter { chapter_id } = &input.scope {
            prefix_query.push(" AND c.id=").push_bind(chapter_id);
        }
        let rows = prefix_query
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
        if rows.is_empty() {
            break;
        }
        let revisions: Vec<&str> = rows
            .iter()
            .filter(|r| !r.get::<bool, _>("has_audio") && !r.get::<bool, _>("in_batch"))
            .map(|r| r.get("current_revision_id"))
            .collect();
        let duplicates =
            active_duplicates_for_revisions(c, owner, input, resolved, &revisions).await?;
        for row in rows {
            let row_cursor: SectionCursor =
                (row.get("cp"), row.get("cid"), row.get("sp"), row.get("id"));
            if row.get::<bool, _>("in_batch") {
                cursor = row_cursor;
                continue;
            }
            if row.get::<bool, _>("has_audio") {
                skipped += 1;
                cursor = row_cursor;
                continue;
            }
            if duplicates.contains(row.get::<&str, _>("current_revision_id")) {
                already_queued += 1;
                cursor = row_cursor;
                continue;
            }
            if ids.len() >= max_jobs {
                // Leave cursor pointing strictly before this eligible section so
                // the next chunk transaction picks it up first with zero gaps.
                has_more = true;
                break;
            }
            ids.push(row.get("id"));
            cursor = row_cursor;
        }
        if has_more {
            break;
        }
    }
    Ok(SliceResult {
        ids,
        skipped,
        already_queued,
        cursor,
        has_more,
    })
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

async fn finalize_partial_batch(pool: &sqlx::SqlitePool, batch_id: &str) {
    if let Ok(mut tx) = pool.begin_with("BEGIN IMMEDIATE").await {
        let _ = sqlx::query(
            "UPDATE tts_batches
             SET admission_state='committed', idempotency_key=NULL, reserved_rank_end=NULL, updated_at_ms=?
             WHERE id=? AND admission_state='admitting'",
        )
        .bind(crate::auth::now_ms())
        .bind(batch_id)
        .execute(&mut *tx)
        .await;
        let _ = tx.commit().await;
    }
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
    // Step 1: check idempotency cache and any resumable checkpoint in a read tx.
    let mut read_tx = s.auth.pool.begin().await.map_err(internal)?;
    let cached = sqlx::query(
        "SELECT request_sha256, response_status, response_body
         FROM idempotency_keys WHERE user_id=? AND key=?",
    )
    .bind(&owner)
    .bind(&key)
    .fetch_optional(&mut *read_tx)
    .await
    .map_err(internal)?;
    if let Some(row) = cached {
        if row.get::<String, _>("request_sha256") != digest {
            return Err(key_reused());
        }
        let status =
            StatusCode::from_u16(row.get::<i64, _>("response_status") as u16).map_err(internal)?;
        let body: Value =
            serde_json::from_str(row.get::<&str, _>("response_body")).map_err(internal)?;
        return Ok((status, body));
    }

    let existing = sqlx::query(
        "SELECT id, admission_state, request_sha256, base_label, next_ordinal, skipped_count, already_queued_count, chunks_committed
         FROM tts_batches WHERE owner_id=? AND idempotency_key=?",
    )
    .bind(&owner)
    .bind(&key)
    .fetch_optional(&mut *read_tx)
    .await
    .map_err(internal)?;

    let mut active_batch_id: Option<String> = None;
    let mut planned_total: usize = 0;
    let mut initial_base_label = String::new();
    let mut wav_verified = false;

    if let Some(row) = existing {
        if row.get::<Option<&str>, _>("request_sha256") != Some(digest.as_str()) {
            return Err(key_reused());
        }
        let state: &str = row.get("admission_state");
        if state == "admitting" {
            let id: String = row.get("id");
            // When resuming a checkpoint without an explicit version header,
            // pin the reference version frozen by the already-committed chunk.
            if input.expected_version.is_none()
                && input.reference_voice_id.is_some()
                && input.preset_id.is_none()
            {
                let pinned: Option<i64> = sqlx::query_scalar(
                    "SELECT reference_version FROM tts_jobs WHERE batch_id=? ORDER BY batch_ordinal LIMIT 1",
                )
                .bind(&id)
                .fetch_optional(&mut *read_tx)
                .await
                .map_err(internal)?
                .flatten();
                input.expected_version = pinned;
            }
            active_batch_id = Some(id);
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
        if input.expected_version.is_none() {
            if let Some(prepared) = &preflight.factory {
                input.expected_version = Some(prepared.reference_version);
            }
        }
        planned_total = preflight.eligible;
        initial_base_label = preflight.base_label;
        wav_verified = preflight.factory.is_some();
        read_tx.commit().await.map_err(internal)?;
    }

    // Step 2: chunked BEGIN IMMEDIATE write loop (at most MAX_BATCH_TX_JOBS per tx).
    let mut chunk_index = 0usize;
    loop {
        let mut tx = s
            .auth
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(internal)?;

        // Check idempotency cache again inside write tx (e.g., if cancel just finalized it).
        let cached = sqlx::query(
            "SELECT request_sha256, response_status, response_body
             FROM idempotency_keys WHERE user_id=? AND key=?",
        )
        .bind(&owner)
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if let Some(row) = cached {
            if row.get::<String, _>("request_sha256") != digest {
                return Err(key_reused());
            }
            let status = StatusCode::from_u16(row.get::<i64, _>("response_status") as u16)
                .map_err(internal)?;
            let body: Value =
                serde_json::from_str(row.get::<&str, _>("response_body")).map_err(internal)?;
            return Ok((status, body));
        }

        let is_resume_or_later_chunk = active_batch_id.is_some();
        let chunk_outcome: Result<(String, usize, usize, bool, Option<Value>), ApiError> = async {
            let (batch_id, base_label, control_intent, start_cursor, mut next_ordinal, mut skipped_total, mut already_queued_total, mut chunks_committed, reserved_start, reserved_end) =
                if let Some(id) = active_batch_id.clone() {
                    let row = sqlx::query(
                        "SELECT admission_state, control_intent, base_label,
                                cursor_chapter_pos, cursor_chapter_id, cursor_section_pos, cursor_section_id,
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
                            "UPDATE tts_batches SET idempotency_key=NULL, reserved_rank_end=NULL, updated_at_ms=? WHERE id=?",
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
                        sqlx::query(
                            "INSERT OR IGNORE INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
                             VALUES(?,?,?,201,?,?)",
                        )
                        .bind(&owner)
                        .bind(&key)
                        .bind(&digest)
                        .bind(v.to_string())
                        .bind(now)
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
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
                    let cursor: SectionCursor = (
                        row.get::<Option<i64>, _>("cursor_chapter_pos").unwrap_or(-1),
                        row.get::<Option<String>, _>("cursor_chapter_id").unwrap_or_default(),
                        row.get::<Option<i64>, _>("cursor_section_pos").unwrap_or(-1),
                        row.get::<Option<String>, _>("cursor_section_id").unwrap_or_default(),
                    );
                    let r_start = row.get::<Option<i64>, _>("reserved_rank_start").unwrap_or(0);
                    let r_end = row.get::<Option<i64>, _>("reserved_rank_end").unwrap_or(-1);
                    (
                        id,
                        row.get::<Option<String>, _>("base_label").unwrap_or_default(),
                        row.get::<Option<String>, _>("control_intent"),
                        cursor,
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
                    let r_start = next_queue_rank(&mut tx).await?;
                    let r_end = r_start + planned_total.max(1) as i64 - 1;
                    let id = uuid::Uuid::new_v4().to_string();
                    let now = crate::auth::now_ms();
                    let label = format_batch_label(&initial_base_label, is_sections, 0);
                    sqlx::query(
                        "INSERT INTO tts_batches(
                            id, owner_id, book_id, label, created_at_ms,
                            admission_state, control_intent, idempotency_key, request_sha256, base_label,
                            cursor_chapter_pos, cursor_chapter_id, cursor_section_pos, cursor_section_id,
                            next_ordinal, skipped_count, already_queued_count, chunks_committed,
                            reserved_rank_start, reserved_rank_end, updated_at_ms
                        ) VALUES(?,?,?,?,?,'admitting',NULL,?,?,?,-1,'',-1,'',0,0,0,0,?,?,?)",
                    )
                    .bind(&id)
                    .bind(&owner)
                    .bind(&book)
                    .bind(&label)
                    .bind(now)
                    .bind(&key)
                    .bind(&digest)
                    .bind(&initial_base_label)
                    .bind(r_start)
                    .bind(r_end)
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                    (
                        id,
                        initial_base_label.clone(),
                        None,
                        (-1, String::new(), -1, String::new()),
                        0usize,
                        0usize,
                        0usize,
                        0usize,
                        r_start,
                        r_end,
                    )
                };

            let (live_base_label, scope_json) =
                validate_scope_and_base_label(&mut tx, &owner, &book, &input).await?;
            let effective_base_label = if base_label.is_empty() {
                live_base_label
            } else {
                base_label
            };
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
            if resolved.factory.is_some() {
                wav_verified = true;
            }
            if input.expected_version.is_none() {
                if let Some(prepared) = &resolved.factory {
                    input.expected_version = Some(prepared.reference_version);
                } else if input.preset_id.is_none() {
                    if let Some(ref_id) = &input.reference_voice_id {
                        let ref_ver: Option<i64> = sqlx::query_scalar(
                            "SELECT version FROM reference_voices WHERE id=? AND owner_id=?",
                        )
                        .bind(ref_id)
                        .bind(&owner)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(internal)?;
                        input.expected_version = ref_ver;
                    }
                }
            }

            let slice = select_slice(
                &mut tx,
                &owner,
                &book,
                &input,
                &scope_json,
                &resolved,
                &batch_id,
                start_cursor,
                MAX_BATCH_TX_JOBS,
            )
            .await?;

            let initial_status = if control_intent.as_deref() == Some("pause") {
                "paused"
            } else {
                "queued"
            };
            let mut inserted = 0usize;
            for section in &slice.ids {
                let ordinal = next_ordinal + inserted;
                let planned_rank = reserved_start + ordinal as i64;
                let rank = if reserved_end >= reserved_start && planned_rank <= reserved_end {
                    planned_rank
                } else {
                    next_queue_rank(&mut tx).await?
                };
                let job_id = if let Some(prepared) = &resolved.factory {
                    super::factory::admit_prepared_at(
                        &mut tx,
                        prepared,
                        &owner,
                        section,
                        None,
                        vec![],
                        vec![],
                        Some(rank),
                        initial_status,
                    )
                    .await?
                } else {
                    let job_id = admit_with_policy_at(
                        &mut tx,
                        &owner,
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
                        None,
                        Some(rank),
                        initial_status,
                    )
                    .await?;
                    crate::tts::reading_ai::workflow::check_required(&mut tx, &job_id).await?;
                    quality::enroll(&mut tx, &job_id, consent).await?;
                    job_id
                };
                sqlx::query("UPDATE tts_jobs SET batch_id=?,batch_ordinal=? WHERE id=?")
                    .bind(&batch_id)
                    .bind(ordinal as i64)
                    .bind(job_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                inserted += 1;
            }

            next_ordinal += inserted;
            skipped_total += slice.skipped;
            already_queued_total += slice.already_queued;
            if inserted > 0 {
                chunks_committed += 1;
            }
            let now = crate::auth::now_ms();
            let label = format_batch_label(&effective_base_label, is_sections, next_ordinal);

            if !slice.has_more {
                if next_ordinal == 0 {
                    return Err(nothing_to_queue());
                }
                let chunks = chunks_committed.max(1);
                sqlx::query(
                    "UPDATE tts_batches
                     SET admission_state='committed', idempotency_key=NULL, reserved_rank_end=NULL,
                         label=?, cursor_chapter_pos=?, cursor_chapter_id=?, cursor_section_pos=?, cursor_section_id=?,
                         next_ordinal=?, skipped_count=?, already_queued_count=?, chunks_committed=?, updated_at_ms=?
                     WHERE id=?",
                )
                .bind(&label)
                .bind(slice.cursor.0)
                .bind(&slice.cursor.1)
                .bind(slice.cursor.2)
                .bind(&slice.cursor.3)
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
                sqlx::query(
                    "INSERT INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
                     VALUES(?,?,?,201,?,?)",
                )
                .bind(&owner)
                .bind(&key)
                .bind(&digest)
                .bind(v.to_string())
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                Ok((batch_id, inserted, next_ordinal, false, Some(v)))
            } else {
                sqlx::query(
                    "UPDATE tts_batches
                     SET label=?, cursor_chapter_pos=?, cursor_chapter_id=?, cursor_section_pos=?, cursor_section_id=?,
                         next_ordinal=?, skipped_count=?, already_queued_count=?, chunks_committed=?, updated_at_ms=?
                     WHERE id=?",
                )
                .bind(&label)
                .bind(slice.cursor.0)
                .bind(&slice.cursor.1)
                .bind(slice.cursor.2)
                .bind(&slice.cursor.3)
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
                // If an external concurrent change causes a deterministic 4xx error
                // after an earlier chunk already committed, finalize the admitted
                // chunk so the book lock and reserved ranks are released cleanly.
                if is_resume_or_later_chunk && err.status().is_client_error() {
                    if let Some(id) = &active_batch_id {
                        finalize_partial_batch(&s.auth.pool, id).await;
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
    // Replay cached completed idempotency result before validating version headers.
    if let Some(response) = replay_generation(&mut tx, &u, &key, &bytes).await? {
        return Ok(response);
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
    if let Some(response) = replay_generation(&mut tx, &u, key, &bytes).await? {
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
    if let Some(response) = replay_generation(&mut tx, &u, key, &bytes).await? {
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
        "SELECT admission_state, idempotency_key, request_sha256, next_ordinal, skipped_count, already_queued_count, chunks_committed
         FROM tts_batches WHERE id=? AND owner_id=?",
    )
    .bind(&id)
    .bind(&u)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;

    let now = crate::auth::now_ms();
    if batch_row.get::<&str, _>("admission_state") == "admitting" {
        match action.as_str() {
            "cancel" => {
                sqlx::query(
                    "UPDATE tts_batches
                     SET admission_state='canceled', control_intent='cancel',
                         idempotency_key=NULL, reserved_rank_end=NULL, updated_at_ms=?
                     WHERE id=? AND owner_id=? AND admission_state='admitting'",
                )
                .bind(now)
                .bind(&id)
                .bind(&u)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                // Record the finalized idempotency response so a late client retry
                // after a crash or disconnect never resurrects a canceled batch.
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
                    sqlx::query(
                        "INSERT OR IGNORE INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body, created_at_ms)
                         VALUES(?,?,?,201,?,?)",
                    )
                    .bind(&u)
                    .bind(idem_key)
                    .bind(req_sha)
                    .bind(v.to_string())
                    .bind(now)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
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

    if action == "retry" {
        let mut wav_cache = super::factory::WavVerificationCache::new();
        let mut cursor: (i64, String) = (-1, String::new());
        loop {
            let rows = sqlx::query(
                "SELECT j.*, coalesce(j.batch_ordinal, 0) AS ord,
                        (SELECT kind FROM tts_providers WHERE id=j.provider_id) AS provider_kind
                 FROM tts_jobs j
                 WHERE j.batch_id=? AND j.owner_id=? AND j.kind='section' AND j.status='failed'
                   AND (coalesce(j.batch_ordinal, 0), j.id) > (?, ?)
                 ORDER BY coalesce(j.batch_ordinal, 0), j.id
                 LIMIT ?",
            )
            .bind(&id)
            .bind(&u)
            .bind(cursor.0)
            .bind(&cursor.1)
            .bind(MAX_BATCH_TX_JOBS as i64)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
            let count = rows.len();
            if let Some(last) = rows.last() {
                cursor = (last.get("ord"), last.get("id"));
            }
            for row in &rows {
                let job_id: &str = row.get("id");
                if row.get::<Option<&str>, _>("provider_kind") == Some("factory") {
                    super::factory::retry_for_batch(&mut tx, row, &s.files, &mut wav_cache).await?;
                } else {
                    match control_job_inner(
                        &mut tx,
                        &u,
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
            if count < MAX_BATCH_TX_JOBS {
                let v = views::queue(&mut tx, &u).await?;
                tx.commit().await.map_err(internal)?;
                return Ok(Json(v));
            }
            tx.commit().await.map_err(internal)?;
            tokio::task::yield_now().await;
            tx = s
                .auth
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(internal)?;
        }
    }

    let mut cursor: (i64, String) = (-1, String::new());
    loop {
        let rows = sqlx::query(
            "SELECT id, status, control, error_code, coalesce(batch_ordinal, 0) AS ord
             FROM tts_jobs
             WHERE batch_id=? AND owner_id=? AND status IN ('running','queued','retry_wait','paused')
               AND (coalesce(batch_ordinal, 0), id) > (?, ?)
             ORDER BY coalesce(batch_ordinal, 0), id
             LIMIT ?",
        )
        .bind(&id)
        .bind(&u)
        .bind(cursor.0)
        .bind(&cursor.1)
        .bind(MAX_BATCH_TX_JOBS as i64)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let count = rows.len();
        if let Some(last) = rows.last() {
            cursor = (last.get("ord"), last.get("id"));
        }
        for row in rows {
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
                } else if status == "paused"
                    && !quality::blocked(&mut tx, row.get("id"), status).await?
                {
                    apply_control(&mut tx, &u, row.get("id"), &action).await?;
                }
            } else if action == "cancel" || status != "paused" {
                apply_control(&mut tx, &u, row.get("id"), &action).await?;
            }
        }
        if count < MAX_BATCH_TX_JOBS {
            let v = views::queue(&mut tx, &u).await?;
            tx.commit().await.map_err(internal)?;
            return Ok(Json(v));
        }
        tx.commit().await.map_err(internal)?;
        tokio::task::yield_now().await;
        tx = s
            .auth
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(internal)?;
    }
}
