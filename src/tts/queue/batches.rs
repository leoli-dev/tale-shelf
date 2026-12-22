//! 批量准入沿用单节任务的身份判定、校验和后台任务控制。
use super::*;
use sha2::{Digest, Sha256};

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
    factory: Option<super::factory::Prepared>,
}
impl Selection {
    fn preview(&self) -> Value {
        json!({"will_queue":self.eligible,"skipped":self.skipped,"already_queued":self.already_queued,"total_chars":self.chars,"eta_seconds":self.eta})
    }
}
pub(crate) struct FactoryContext<'a> {
    pub files: &'a crate::files::Files,
    pub exceptions: &'a str,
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
    // Scope validation only reads identifiers; excluded revisions never fetch text.
    let scope_json = match &input.scope {
        Scope::Sections { section_ids } => serde_json::to_string(section_ids).map_err(internal)?,
        _ => "[]".to_owned(),
    };
    let scoped = |prefix: &str| {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(prefix.to_owned());
        if matches!(input.scope, Scope::Sections { .. }) {
            // Anchor the plan at the explicit IDs: directory ordering must not
            // persuade SQLite to walk the entire book for a tiny selection.
            query.push(" FROM json_each(").push_bind(&scope_json)
                .push(") selected CROSS JOIN sections s ON s.id=selected.value JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=")
                .push_bind(book);
        } else {
            query
                .push(" FROM sections s JOIN chapters c ON c.id=s.chapter_id WHERE c.book_id=")
                .push_bind(book);
        }
        match &input.scope {
            Scope::Book => {}
            Scope::Chapter { chapter_id } => {
                query.push(" AND c.id=").push_bind(chapter_id);
            }
            Scope::Sections { .. } => {}
        }
        query
    };
    if let Scope::Sections { section_ids } = &input.scope {
        let count: i64 = scoped("SELECT count(*)")
            .build_query_scalar()
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?;
        if count as usize != section_ids.len() {
            return Err(missing());
        }
    }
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
    let (m, voice, options, planner, canonical, factory) = if let Some(row) = factory_row {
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
            if submitting { Some(ctx.files) } else { None },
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
        (row, String::new(), options, None, canonical, Some(prepared))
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
        (m, voice, options, planner, canonical, None)
    };
    let caps: Capabilities = serde_json::from_str(m.get("capabilities_json")).map_err(internal)?;
    let mut stamp = Sha256::new();
    if let Some(policy) = &planner {
        stamp.update(
            selection_stamp(
                c,
                &m,
                &voice,
                &options,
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
        planner: planner.clone(),

        ids: Vec::new(),
        eligible: 0,
        skipped: 0,
        already_queued: 0,
        chars: 0,
        eta: None,
        label: String::new(),
        factory: None,
    };
    let mut cursor = (-1i64, String::new(), -1i64, String::new());
    loop {
        // Keyset pages bound row memory even for an entire very large book.
        // Do not even query audio when skipping is disabled.
        let audio = if input.skip_existing {
            "EXISTS(SELECT 1 FROM eligible_recordings a WHERE a.section_id=s.id AND a.section_revision_id=s.current_revision_id)"
        } else {
            "0"
        };
        let mut query = scoped(&format!("SELECT s.id,s.current_revision_id,c.position AS cp,c.id AS cid,s.position AS sp,{audio} AS has_audio"));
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
        let revisions_json = serde_json::to_string(&revisions).map_err(internal)?;
        let mut duplicates = std::collections::HashSet::new();
        let (mut after_revision, mut after) = (String::new(), String::new());
        let empty_readings: [crate::tts::factory::input::Reading; 0] = [];
        let empty_breaks: [crate::tts::factory::input::Break; 0] = [];
        loop {
            // One bounded candidate stream per scope page, indexed by exact
            // revision/provider/model/voice. Preserve decimal/object semantics.
            let next = if let Some(prepared) = factory.as_ref() {
                // Whole-section identity: options plus empty rules, model and
                // frozen reference binding all participate, matching single
                // admission and retry.
                let candidates = sqlx::query("SELECT j.id,j.section_revision_id AS revision_id,
                    f.provider_id,f.model_id,f.model_key,f.reference_id,f.reference_version,
                    f.reference_hash,f.options,f.readings,f.breaks
                 FROM tts_jobs j JOIN tts_factory_jobs f ON f.job_id=j.id
                 WHERE j.owner_id=? AND j.section_revision_id IN (SELECT value FROM json_each(?))
                   AND j.check_source IS NULL AND j.provider_id=? AND j.model_key=?
                   AND j.voice_key=? AND j.reference_voice_id IS ? AND j.planner_json IS ?
                   AND f.revision_id=j.section_revision_id AND f.provider_id=j.provider_id
                   AND j.status IN ('queued','running','paused','retry_wait')
                   AND (j.section_revision_id,j.id)>(?,?) ORDER BY j.section_revision_id,j.id LIMIT 128")
                    .bind(owner).bind(&revisions_json).bind(m.get::<&str,_>("provider_id"))
                    .bind(m.get::<&str,_>("model_key")).bind(&voice).bind(&input.reference_voice_id).bind(&planner).bind(&after_revision).bind(&after)
                    .fetch_all(&mut *c).await.map_err(internal)?;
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
                let candidates = sqlx::query("SELECT id,section_revision_id,options_json FROM tts_jobs WHERE owner_id=? AND section_revision_id IN (SELECT value FROM json_each(?)) AND check_source IS NULL AND provider_id=? AND model_key=? AND voice_key=? AND reference_voice_id IS ? AND planner_json IS ? AND status IN ('queued','running','paused','retry_wait') AND (section_revision_id,id)>(?,?) ORDER BY section_revision_id,id LIMIT 128")
                    .bind(owner).bind(&revisions_json).bind(m.get::<&str,_>("provider_id"))
                    .bind(m.get::<&str,_>("model_key")).bind(&voice).bind(&input.reference_voice_id).bind(&planner).bind(&after_revision).bind(&after)
                    .fetch_all(&mut *c).await.map_err(internal)?;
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
                next
            };
            let Some((next_revision, next_id)) = next else {
                break;
            };
            after_revision = next_revision;
            after = next_id;
        }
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
            if submitting && result.eligible > 2000 {
                return Err(limit_exceeded());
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
            if let Some(prepared) = factory.as_ref() {
                for revision in page {
                    let Some((_, section_id, text)) = rows.iter().find(|(id, _, _)| id == revision)
                    else {
                        return Err(invalid());
                    };
                    super::factory::validate_section(prepared, section_id, revision, text)?;
                }
            }
            check_vox(c, &m, &texts).await?;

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
    // Submission first enforces the eligible cap without fetching any body.
    // Admission counts the text later, one section at a time.
    let speed: Option<f64> = sqlx::query_scalar(
        "SELECT chars_per_sec FROM tts_model_speed WHERE provider_id=? AND model_key=?",
    )
    .bind(m.get::<&str, _>("provider_id"))
    .bind(m.get::<&str, _>("model_key"))
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?;
    if let Some(speed) = speed {
        let ahead: i64 = sqlx::query_scalar(r#"
        SELECT coalesce(sum(max(chars_total-chars_done,0)),0) FROM tts_jobs WHERE provider_id=? AND status IN
        ('running','queued','retry_wait')
        "#)
        .bind(m.get::<&str, _>("provider_id"))
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
        let concurrency: i64 =
            sqlx::query_scalar("SELECT max_concurrency FROM tts_providers WHERE id=?")
                .bind(m.get::<&str, _>("provider_id"))
                .fetch_one(&mut *c)
                .await
                .map_err(internal)?;
        result.eta =
            Some(((ahead + result.chars) as f64 / speed / concurrency as f64).ceil() as i64);
    }
    result.label = if matches!(input.scope, Scope::Sections { .. }) {
        format!("《{title}》选中的 {} 节", result.eligible)
    } else {
        format!("《{title}》{suffix} · {} 节", result.eligible)
    };
    result.stamp = stamp.finalize().into();
    result.factory = factory;
    Ok(result)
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
pub(super) async fn submit(
    State(s): State<LibraryState>,
    Path(book): Path<String>,
    h: HeaderMap,
    axum::Extension(exceptions): axum::Extension<String>,
    StrictJson(mut input): StrictJson<Input>,
) -> Result<Response, ApiError> {
    let (mut tx, u) =
        crate::library::begin_checked(&s, &h, !h.contains_key("x-tts-planner"), true).await?;
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?;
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
    let scope = match &input.scope {
        Scope::Book => json!({"kind":"book"}),
        Scope::Chapter { chapter_id } => json!({"kind":"chapter","chapter_id":chapter_id}),
        Scope::Sections { section_ids } => json!({"kind":"sections","section_ids":section_ids}),
    };
    let mut identity = json!({"book":book,"scope":scope,"model_id":input.model_id,"voice_key":input.voice_key,"options":input.options,"skip_existing":input.skip_existing});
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
            identity["cosy_readings"] = json!(raw)
        }
        if let Some(seed) = chosen.seed {
            identity["cosy_seed"] = json!(seed)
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
    let checked = if plan.is_some() {
        let read = select(&mut tx, &u, &book, &input, false, plan, None).await?;
        tx.commit().await.map_err(internal)?;
        validate_revisions(&s, read.planner.as_deref().ok_or_else(invalid)?, read.ids).await?;
        let (write, owner) = begin(&s, &h, true).await?;
        tx = write;
        if owner != u {
            return Err(missing());
        }
        if let Some(response) = replay_generation(&mut tx, &u, key, &bytes).await? {
            return Ok(response);
        }
        Some(read.stamp)
    } else {
        None
    };
    let context = FactoryContext {
        files: &s.files,
        exceptions: &exceptions,
    };
    let selected = select(&mut tx, &u, &book, &input, true, plan, Some(context)).await?;
    if checked.is_some_and(|stamp| stamp != selected.stamp) {
        return Err(invalid());
    }
    if selected.ids.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "BATCH_NOTHING_TO_QUEUE",
            "没有需要排队的节",
            RequestId,
        ));
    }
    if selected.ids.len() > 2000 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "BATCH_LIMIT_EXCEEDED",
            "一次最多 2,000 节，请改为按章生成，或少选一些节。",
            RequestId,
        ));
    }
    let batch = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES(?,?,?,?,?)",
    )
    .bind(&batch)
    .bind(&u)
    .bind(&book)
    .bind(&selected.label)
    .bind(crate::auth::now_ms())
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    for (ordinal, section) in selected.ids.iter().enumerate() {
        let id = if let Some(prepared) = &selected.factory {
            super::factory::admit_prepared(&mut tx, prepared, &u, section, None, vec![], vec![])
                .await?
        } else {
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
            id
        };
        sqlx::query("UPDATE tts_jobs SET batch_id=?,batch_ordinal=? WHERE id=?")
            .bind(&batch)
            .bind(ordinal as i64)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    let v = json!({"batch_id":batch,"queued":selected.ids.len(),"skipped":selected.skipped,"already_queued":selected.already_queued});

    sqlx::query(
        r#"
        INSERT INTO idempotency_keys(user_id, key, request_sha256, response_status, response_body,
        created_at_ms) VALUES(?,?,?,201,?,?)
        "#,
    )
    .bind(&u)
    .bind(key)
    .bind(format!("{:x}", Sha256::digest(bytes.as_bytes())))
    .bind(v.to_string())
    .bind(crate::auth::now_ms())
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
    if !["pause", "resume", "cancel"].contains(&action.as_str()) {
        return Err(missing());
    }
    let (mut tx, u) = begin(&s, &h, true).await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_batches WHERE id=? AND owner_id=?)")
            .bind(&id)
            .bind(&u)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !exists {
        return Err(missing());
    }
    let rows = sqlx::query(
        r#"
        SELECT id, status, control, error_code FROM tts_jobs WHERE batch_id=? AND owner_id=? AND status IN
        ('running','queued','retry_wait','paused')
        "#,
    )
    .bind(&id)
    .bind(&u)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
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
    let v = views::queue(&mut tx, &u).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(v))
}

fn limit_exceeded() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "BATCH_LIMIT_EXCEEDED",
        "一次最多 2,000 节，请改为按章生成，或少选一些节。",
        RequestId,
    )
}
