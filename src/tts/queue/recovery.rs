//! 人工决定按冻结的原文码点区间定位，不能采用语音识别偏移。
use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteRow;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Approval {
    section_revision_id: String,
    generation: i64,
    digest: String,
    requests: i64,
    extra_tts: i64,
    provider_version: i64,
    confirm_tts_charges: bool,
    start_char: i64,
    end_char: i64,
    defect: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    section_revision_id: String,
    preset_id: Option<String>,
    reference_voice_id: Option<String>,
    model_id: Option<String>,
    selection_version: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    Repair {
        approval: Approval,
    },
    RetryRepair {
        approval: Approval,
    },
    Release {
        batch_id: String,
    },
    Quote {
        choice: Choice,
    },
    Regenerate {
        choice: Choice,
        quote: String,
        confirm_full_section_and_charges: bool,
        confirm_reference_upload: bool,
    },
}

pub(super) async fn report(c: &mut SqliteConnection, r: &SqliteRow) -> Result<Value, ApiError> {
    let id: &str = r.get("job_id");
    let segments = sqlx::query(
        "SELECT s.start_char,s.end_char,s.safe_cut,count(t.generation)+
          (SELECT count(*) FROM tts_quality q,json_each(q.prior_rounds) h WHERE q.job_id=s.job_id
           AND h.value->>'start'<s.end_char AND h.value->>'end'>s.start_char) AS rounds
         FROM tts_quality_segments s LEFT JOIN tts_quality_rounds t
         ON t.job_id=s.job_id AND t.start_char=s.start_char
         WHERE s.job_id=? GROUP BY s.start_char ORDER BY s.start_char",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await
    .map_err(internal)?;
    let local_job = r.get::<Option<&str>, _>("check_source").is_some();
    let live = !local_job || local::repairable(c, id).await.map_err(internal)?;
    let segments: Vec<_> = segments
        .iter()
        .map(|s| {
            json!({
                "start_char":s.get::<i64,_>("start_char"),
                "end_char":s.get::<i64,_>("end_char"),
                "safe_cut":s.get::<bool,_>("safe_cut"),"rounds":s.get::<i64,_>("rounds")
            })
        })
        .collect();
    let rounds = sqlx::query("SELECT * FROM tts_quality_rounds WHERE job_id=? ORDER BY generation")
        .bind(id)
        .fetch_all(&mut *c)
        .await
        .map_err(internal)?;
    let rounds: Vec<_> = rounds
        .iter()
        .map(|t| {
            json!({
                "digest":t.get::<&str,_>("digest"),
                "generation":t.get::<i64,_>("generation"),
                "start_char":t.get::<i64,_>("start_char"),
                "defect":t.get::<&str,_>("defect"),
                "strategy":t.get::<&str,_>("strategy"),
                "leaves":t.get::<i64,_>("leaves"),
                "seed":t.get::<Option<i64>,_>("seed"),
                "num_step":t.get::<Option<i64>,_>("steps"),
                "upstream_confirmed":false
            })
        })
        .collect();
    let pending_deletions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM file_deletions WHERE rel_path GLOB ? OR rel_path GLOB ?",
    )
    .bind(format!("audio/tmp-jobs/{id}/*"))
    .bind(format!("audio/quality/{id}/*"))
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    let report: Option<String> = sqlx::query_scalar(
        "SELECT a.synthesis_report FROM audio_renditions a
         JOIN tts_jobs j ON j.result_rendition_id=a.id AND j.owner_id=a.created_by
         WHERE j.id=?",
    )
    .bind(id)
    .fetch_optional(c)
    .await
    .map_err(internal)?
    .flatten();
    let leaves: Option<Value> = report
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(internal)?;
    let uncertain = r.get::<Option<i64>, _>("inflight").is_some();
    Ok(json!({
        "job_status":r.get::<&str,_>("status"),
        "pending_deletions":pending_deletions,
        "generation":r.get::<i64,_>("generation"),
        "provider_version":r.get::<Option<i64>,_>("provider_version").filter(|_|live),
        "segments":segments,"rounds":rounds,"leaves":leaves,
        "round_limit":3,"tts_limit":6,"extra_tts":r.get::<i64,_>("extra_tts"),
        "extra_stt":r.get::<i64,_>("extra_stt"),
        "stt_limit":r.get::<Option<i64>,_>("original_windows").map(|n|3*n),
        "confirmed_start":r.get::<Option<i64>,_>("confirmed_start"),
        "confirmed_defect":r.get::<Option<&str>,_>("confirmed_defect"),
        "charges_unknown":true,"uncertain":uncertain,
        "needs_reauthorization":r.get::<&str,_>("status")=="paused" &&
            (uncertain || r.get::<Option<&str>,_>("error_code")==Some("QUALITY_UNCERTAIN")),
        "batch_hold":r.get::<bool,_>("batch_hold"),
        "exhausted":r.get::<bool,_>("exhausted"),
        "replacement":r.get::<Option<&str>,_>("replacement")
    }))
}

pub(super) async fn decide(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(action): StrictJson<Action>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, u) = begin(&s, &h, true).await?;
    let r = quality::owned(&mut tx, &u, &id).await?;
    if h.get_all("idempotency-key").iter().count() != 1 {
        return Err(invalid());
    }
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?;
    let version = quality::consent(&h)?;
    let bytes = json!({"recovery":id,"action":action,"version":version}).to_string();
    if let Some((_, body)) =
        crate::http::replay(&mut tx, &u, key, bytes.as_bytes(), RequestId).await?
    {
        return Ok(Json(serde_json::from_str(&body).map_err(internal)?));
    }
    let result = match &action {
        Action::Release { batch_id } => {
            if !r.get::<bool, _>("batch_hold")
                || !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM tts_jobs WHERE id=? AND batch_id=?)",
                )
                .bind(&id)
                .bind(batch_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?
            {
                return Err(invalid());
            }
            if quality::invalid_snapshot(&mut tx, &id)
                .await
                .map_err(internal)?
                .is_some()
            {
                return Err(invalid());
            }
            sqlx::query("UPDATE tts_quality SET batch_hold=0 WHERE job_id=?")
                .bind(&id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            apply_control(&mut tx, &u, &id, "resume").await?;
            sqlx::query("UPDATE tts_jobs SET error_code=NULL,error_message=NULL WHERE id=?")
                .bind(&id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            json!({"status":"queued"})
        }
        Action::Quote { choice } | Action::Regenerate { choice, .. } => {
            replacement(&mut tx, &u, &r, choice, &action, version).await?
        }
        Action::Repair { approval } | Action::RetryRepair { approval } => {
            let v = version.ok_or_else(invalid)?;
            quality::grant(&mut tx, v).await?;
            if r.get::<&str, _>("status") != "paused" || r.get::<bool, _>("batch_hold") {
                return Err(invalid());
            }
            if let Some(reason) = quality::invalid_snapshot(&mut tx, &id)
                .await
                .map_err(internal)?
            {
                quality::invalidate(&mut tx, &id, reason)
                    .await
                    .map_err(internal)?;
                tx.commit().await.map_err(internal)?;
                return Err(invalid());
            }
            if r.get::<Option<&str>, _>("check_source").is_some()
                && !local::repairable(&mut tx, &id).await.map_err(internal)?
            {
                sqlx::query("UPDATE tts_quality SET provider_version=NULL WHERE job_id=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                tx.commit().await.map_err(internal)?;
                return Err(invalid());
            }
            let queued = plan(
                &mut tx,
                &r,
                approval,
                v,
                matches!(action, Action::RetryRepair { .. }),
            )
            .await?;
            if queued {
                if r.get::<Option<&str>, _>("check_source").is_some()
                    && quality::invalid_snapshot(&mut tx, &id)
                        .await
                        .map_err(internal)?
                        .is_some()
                {
                    return Err(invalid());
                }
                apply_control(&mut tx, &u, &id, "resume").await?;
                sqlx::query("UPDATE tts_jobs SET error_code=NULL,error_message=NULL WHERE id=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                json!({"status":"queued"})
            } else {
                exhaust(&mut tx, &id).await.map_err(internal)?;
                json!({"status":"exhausted"})
            }
        }
    };
    sqlx::query(
        "INSERT INTO idempotency_keys(user_id, key, request_sha256, response_status,
             response_body, created_at_ms) VALUES(?, ?, ?, 200, ?, ?)",
    )
    .bind(u)
    .bind(key)
    .bind(format!("{:x}", Sha256::digest(bytes)))
    .bind(result.to_string())
    .bind(crate::auth::now_ms())
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(result))
}

async fn replacement(
    c: &mut SqliteConnection,
    user: &str,
    r: &SqliteRow,
    choice: &Choice,
    action: &Action,
    version: Option<i64>,
) -> Result<Value, ApiError> {
    if !r.get::<bool, _>("exhausted")
        || r.get::<Option<&str>, _>("replacement").is_some()
        || choice.section_revision_id != r.get::<&str, _>("section_revision_id")
        || choice.preset_id.is_some() == choice.reference_voice_id.is_some()
    {
        return Err(invalid());
    }
    let mut input = Generate::try_from(SelectionInput {
        preset_id: choice.preset_id.clone(),
        model_id: choice.model_id.clone(),
        reference_voice_id: choice.reference_voice_id.clone().map(Some),
        voice_key: None,
        options: None,
    })
    .map_err(|_| invalid())?;
    input.expected_version = Some(choice.selection_version);
    // Use the actual admission checks even for a quote. Nothing becomes claimable
    // until this transaction commits a matching explicit confirmation.
    sqlx::query("SAVEPOINT selection")
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    let job = admit(c, user, r.get("section_id"), input).await?;
    let target = sqlx::query(
        "SELECT j.*, p.label, p.version, p.kind AS provider_kind,m.capabilities_json, m.id AS model_id, m.updated_at_ms AS model_version,
             s.char_count FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id JOIN
             tts_models m ON m.provider_id=p.id AND m.model_key=j.model_key JOIN section_revisions
             s ON s.id=j.section_revision_id WHERE j.id=?",
    )
    .bind(&job)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    let provider = target.get::<&str, _>("provider_id");
    let model = target.get::<&str, _>("model_key");
    if target.get::<&str, _>("section_revision_id") != choice.section_revision_id
        || model == r.get::<&str, _>("model_key")
    {
        return Err(invalid());
    }
    if let Some(reference) = &choice.reference_voice_id {
        let language: String =
            sqlx::query_scalar("SELECT language FROM reference_voices WHERE id=? AND owner_id=?")
                .bind(reference)
                .bind(user)
                .fetch_one(&mut *c)
                .await
                .map_err(internal)?;
        // VoiceStudio keeps the Cantonese recording but synthesizes in zh.
        let code = if language == "yue" && target.get::<&str, _>("provider_kind") == "voicestudio" {
            "zh"
        } else {
            language.as_str()
        };
        if !cloning::languages(&target)?.iter().any(|s| s == code) {
            return Err(invalid());
        }
    }
    let upload = choice.reference_voice_id.is_some();
    let mut view = json!({
        "status":"quote","provider_id":provider,
        "provider_label":target.get::<&str,_>("label"),
        "provider_version":target.get::<i64,_>("version"),
        "model_key":model,"characters":target.get::<i64,_>("char_count"),
        "reference_upload_possible":upload,"charges_unknown":true
    });
    let token = format!(
        "{:x}",
        Sha256::digest(
            json!([
                r.get::<&str, _>("job_id"),
                choice,
                view,
                target.get::<&str, _>("model_id"),
                target.get::<i64, _>("model_version"),
                target.get::<&str, _>("options_json"),
                target.get::<&str, _>("voice_key")
            ])
            .to_string()
        )
    );
    match action {
        Action::Quote { .. } => {
            sqlx::query("ROLLBACK TO selection")
                .execute(&mut *c)
                .await
                .map_err(internal)?;
            view["quote"] = json!(token);
            Ok(view)
        }
        Action::Regenerate {
            quote,
            confirm_full_section_and_charges: true,
            confirm_reference_upload,
            ..
        } if quote == &token && *confirm_reference_upload == upload => {
            if let Some(reference) = &choice.reference_voice_id {
                let source=sqlx::query("SELECT file_sha256,language,transcript FROM reference_voices WHERE id=? AND owner_id=?")
                   .bind(reference).bind(user).fetch_one(&mut *c).await.map_err(internal)?;
                let hash = crate::tts::worker::reference::content_hash(
                    source.get("file_sha256"),
                    source.get("language"),
                    source.get("transcript"),
                );
                sqlx::query("UPDATE tts_jobs SET reference_hash=? WHERE id=?")
                    .bind(hash)
                    .bind(&job)
                    .execute(&mut *c)
                    .await
                    .map_err(internal)?;
            }
            quality::enroll(c, &job, Some(version.ok_or_else(invalid)?)).await?;
            sqlx::query("UPDATE tts_quality SET replacement=? WHERE job_id=?")
                .bind(&job)
                .bind(r.get::<&str, _>("job_id"))
                .execute(c)
                .await
                .map_err(internal)?;
            Ok(json!({"status":"queued","job_id":job}))
        }
        _ => Err(invalid()),
    }
}

fn split(text: &str, offset: i64) -> Vec<(i64, i64)> {
    let mut ranges = Vec::new();
    let mut start = offset;
    let mut end = offset;
    let mut readable = false;
    for sentence in text.split_sentence_bounds() {
        if readable && crate::tts::chunker::readable(sentence) && ranges.len() < 3 {
            ranges.push((start, end));
            start = end;
        }
        readable |= crate::tts::chunker::readable(sentence);
        end += sentence.chars().count() as i64;
    }
    ranges.push((start, end));
    ranges
}

// Before buying any synthesis, estimate the entire recheck, even when
// recognition stopped at the first suspect window. A new recipient may
// impose shorter windows. The worker checks the actual new duration again.
async fn recheck_fits(c: &mut SqliteConnection, r: &SqliteRow) -> Result<bool, ApiError> {
    let original = r.get::<Option<i64>, _>("original_windows").unwrap_or(0);
    let config = crate::stt::Config::routed(c, "manual")
        .await
        .map_err(internal)?;
    if !crate::stt::transcribe_available(&config.view) {
        return Err(invalid());
    }
    let mut needed = original;
    if let Some(ms) = r.get::<Option<i64>, _>("candidate_ms") {
        let Ok(windows) = crate::stt::openai::windows(
            &[],
            ms as f64 / 1000.,
            config.view.segment_max_seconds as f64,
        ) else {
            return Ok(false);
        };
        needed = needed.max(windows.len() as i64);
    }
    Ok(original > 0 && r.get::<i64, _>("extra_stt") + needed <= 3 * original)
}

async fn plan(
    c: &mut SqliteConnection,
    r: &SqliteRow,
    a: &Approval,
    v: i64,
    retry: bool,
) -> Result<bool, ApiError> {
    let id: &str = r.get("job_id");
    if r.get::<&str, _>("status") != "paused"
        || a.section_revision_id != r.get::<&str, _>("section_revision_id")
        || a.generation != r.get::<i64, _>("generation")
        || a.requests != r.get::<i64, _>("requests")
        || a.extra_tts != r.get::<i64, _>("extra_tts")
        || Some(a.provider_version) != r.get::<Option<i64>, _>("provider_version")
        || !a.confirm_tts_charges
        || !matches!(a.defect.as_str(), "missing" | "repeat")
    {
        return Err(invalid());
    }
    let historical = r.get::<Option<&str>, _>("check_source").is_some();
    if historical
        && (!local::repairable(c, id).await.map_err(internal)?
            || (!retry && r.get::<Option<&str>, _>("listened_digest") != Some(&a.digest)))
    {
        return Err(invalid());
    }
    let parent = sqlx::query(
        "SELECT s.*, j.planner_json, p.kind, m.capabilities_json, r.text FROM tts_quality_segments s JOIN
             tts_jobs j ON j.id=s.job_id JOIN tts_providers p ON p.id=j.provider_id JOIN
             tts_models m ON m.provider_id=p.id AND m.model_key=j.model_key JOIN section_revisions
             r ON r.id=j.section_revision_id WHERE s.job_id=? AND s.safe_cut AND s.start_char=? AND s.end_char=?",
    )
    .bind(id)
    .bind(a.start_char)
    .bind(a.end_char)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(invalid)?;
    if historical && !retry {
        let d: Value =
            serde_json::from_str(r.get::<Option<&str>, _>("diagnostic").ok_or_else(invalid)?)
                .map_err(internal)?;
        let (begin, end) = quality::scalar_range(
            parent.get("text"),
            d["start_utf16"].as_u64().ok_or_else(invalid)?,
            d["end_utf16"].as_u64().ok_or_else(invalid)?,
        )
        .ok_or_else(invalid)?;
        let (left, right) = (a.start_char as usize, a.end_char as usize);
        if begin > right || end < left || (begin != end && (begin == right || end == left)) {
            return Err(invalid());
        }
    }
    if retry {
        if (r.get::<Option<i64>, _>("inflight").is_none()
            && r.get::<Option<&str>, _>("error_code") != Some("QUALITY_UNCERTAIN"))
            || !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_quality_rounds WHERE job_id=? AND generation=? AND
             digest=? AND defect=? AND start_char=?)",
            )
            .bind(id)
            .bind(a.generation)
            .bind(&a.digest)
            .bind(&a.defect)
            .bind(a.start_char)
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?
        {
            return Err(invalid());
        }
        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tts_job_chunks WHERE job_id=? AND status='pending'",
        )
        .bind(id)
        .fetch_one(&mut *c)
        .await
        .map_err(internal)?;
        if remaining + a.extra_tts > 6 || !recheck_fits(c, r).await? {
            return Ok(false);
        }
        // Only this validated retry may unlock an authorization pause.
        sqlx::query("UPDATE tts_jobs SET error_code=NULL,error_message=NULL WHERE id=? AND error_code='QUALITY_UNCERTAIN'")
            .bind(id).execute(&mut *c).await.map_err(internal)?;
        sqlx::query("UPDATE tts_quality SET inflight=NULL,stt_version=? WHERE job_id=?")
            .bind(v)
            .bind(id)
            .execute(c)
            .await
            .map_err(internal)?;
        return Ok(true);
    }
    if r.get::<&str, _>("state") != "review"
        || Some(a.digest.as_str()) != r.get::<Option<&str>, _>("digest")
    {
        return Err(invalid());
    }
    let text: String = parent
        .get::<&str, _>("text")
        .chars()
        .skip(a.start_char as usize)
        .take((a.end_char - a.start_char) as usize)
        .collect();
    if !crate::tts::chunker::readable(&text) {
        return Err(invalid());
    }
    use crate::tts::adapters::voicestudio as vs;
    let native = vs::native(parent.get("kind"), r.get("model_key"));
    let narration = parent
        .get::<Option<&str>, _>("planner_json")
        .and_then(|raw| serde_json::from_str::<crate::tts::planner::Policy>(raw).ok())
        .filter(|p| {
            parent.get::<&str, _>("kind") == "voicestudio"
                && p.supports(r.get("model_key"))
                && p.narration_seed()
        });
    let opts: Value = serde_json::from_str(r.get("options_json")).map_err(internal)?;
    let mut seed = opts["seed"].as_i64().filter(|_| native).or_else(|| {
        narration
            .as_ref()
            .and_then(|p| p.seed_for(a.start_char as usize, a.end_char as usize))
    });
    let mut steps = opts["num_step"].as_i64().filter(|_| native);
    let previous = sqlx::query(
        "SELECT strategy,seed,steps,generation FROM tts_quality_rounds WHERE job_id=?1 AND start_char=?2
         UNION ALL SELECT h.value->>'strategy',h.value->>'seed',h.value->>'steps',-100+h.key
         FROM tts_quality q,json_each(q.prior_rounds) h WHERE q.job_id=?1
         AND h.value->>'start'<?3 AND h.value->>'end'>?2 ORDER BY generation DESC",
    )
    .bind(id)
    .bind(a.start_char)
    .bind(a.end_char)
    .fetch_all(&mut *c)
    .await
    .map_err(internal)?;
    let last = previous.first().map(|t| {
        seed = t.get("seed");
        steps = t.get("steps");
        t.get::<&str, _>("strategy")
    });
    let mut ranges = vec![(a.start_char, a.end_char)];
    // The first user-approved seeded repair can resample a whole phrase,
    // even when it is too short to split. Only OmniVoice supports steps.
    let strategy = if (native || narration.is_some()) && last.is_none() {
        let n = (uuid::Uuid::new_v4().as_u128() & i32::MAX as u128) as i64;
        seed = Some(if Some(n) == seed { n ^ 1 } else { n });
        "seed"
    } else if native && last == Some("seed") && steps.is_none_or(|s| s < 32) {
        steps = Some(32);
        "steps"
    } else if last != Some("split") {
        ranges = split(&text, a.start_char);
        if parent.get::<Option<&str>, _>("planner_json").is_some() {
            crate::tts::planner::protect_repair(&text, a.start_char, &mut ranges);
        }
        if ranges.len() > 1 {
            "split"
        } else {
            "exhausted"
        }
    } else {
        "exhausted"
    };
    if parent.get::<&str, _>("kind") == "voicestudio"
        && vs::engine(r.get("model_key")) == vs::Engine::Vox
        && vs::unsafe_ranges(
            &text,
            ranges
                .iter()
                .map(|(s, e)| ((s - a.start_char) as usize, (e - a.start_char) as usize)),
        )
    {
        return Err(crate::library::fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            vs::VOX_ERROR,
        ));
    }
    let n = ranges.len() as i64;
    sqlx::query("UPDATE tts_quality SET confirmed_start=?,confirmed_defect=? WHERE job_id=?")
        .bind(a.start_char)
        .bind(&a.defect)
        .bind(id)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    if strategy == "exhausted"
        || previous.len() >= 3
        || a.extra_tts + n > 6
        || !recheck_fits(c, r).await?
    {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO tts_quality_rounds(job_id, generation, start_char, defect, strategy,
             digest, seed, steps, leaves) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(a.generation + 1)
    .bind(a.start_char)
    .bind(&a.defect)
    .bind(strategy)
    .bind(&a.digest)
    .bind(seed)
    .bind(steps)
    .bind(n)
    .execute(&mut *c)
    .await
    .map_err(internal)?;
    let ordinal: i64 = sqlx::query_scalar(
        "SELECT ordinal FROM tts_job_chunks WHERE job_id=? AND start_char=? AND end_char=? AND
             status='done' AND (file_path IS NOT NULL OR source_start IS NOT NULL)",
    )
    .bind(id)
    .bind(a.start_char)
    .bind(a.end_char)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(invalid)?;
    sqlx::query(
        "UPDATE tts_quality SET generation=generation+1, state='pending', preview_path=NULL,
             listened_digest=NULL,digest=NULL, windows_done=0, matched_units=0, last_anchor=0, last_end=0,
             anchor_run=0, trailing_units=0, stt_version=? WHERE job_id=?",
    )
    .bind(v)
    .bind(id)
    .execute(&mut *c)
    .await
    .map_err(internal)?;
    // Move the suffix clear of both ordinal ranges before opening the gap.
    if n > 1 {
        let total: i64 = sqlx::query_scalar("SELECT chunks_total FROM tts_jobs WHERE id=?")
            .bind(id)
            .fetch_one(&mut *c)
            .await
            .map_err(internal)?;
        sqlx::query("UPDATE tts_job_chunks SET ordinal=ordinal+? WHERE job_id=? AND ordinal>?")
            .bind(total + n)
            .bind(id)
            .bind(ordinal)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
        sqlx::query("UPDATE tts_job_chunks SET ordinal=ordinal-? WHERE job_id=? AND ordinal>=?")
            .bind(total + 1)
            .bind(id)
            .bind(total + n)
            .execute(&mut *c)
            .await
            .map_err(internal)?;
    }
    sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=? AND ordinal=?")
        .bind(id)
        .bind(ordinal)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    for (i, (from, to)) in ranges.into_iter().enumerate() {
        sqlx::query(
            "INSERT INTO tts_job_chunks(job_id, ordinal, start_char, end_char, status,
             repair_seed, repair_steps) VALUES(?, ?, ?, ?, 'pending', ?, ?)",
        )
        .bind(id)
        .bind(ordinal + i as i64)
        .bind(from)
        .bind(to)
        .bind(seed)
        .bind(steps)
        .execute(&mut *c)
        .await
        .map_err(internal)?;
    }
    let caps: Capabilities =
        serde_json::from_str(parent.get("capabilities_json")).map_err(internal)?;
    sqlx::query(
        "UPDATE tts_jobs SET chunks_total=chunks_total+?-1, chunks_done=chunks_done-1,
             chars_done=chars_done-?, attempts=0 WHERE id=?",
    )
    .bind(n)
    .bind(if parent.get::<Option<&str>, _>("planner_json").is_some() {
        text.chars().count()
    } else {
        crate::tts::chunker::count(&text, &caps.count_rule)
    } as i64)
    .bind(id)
    .execute(c)
    .await
    .map_err(internal)?;
    Ok(true)
}

pub(crate) async fn exhaust(c: &mut SqliteConnection, id: &str) -> Result<(), sqlx::Error> {
    let now = crate::auth::now_ms();
    sqlx::query("UPDATE tts_quality SET exhausted=1 WHERE job_id=?")
        .bind(id)
        .execute(&mut *c)
        .await?;
    sqlx::query(
        "UPDATE tts_jobs SET status='failed', lease_owner=NULL, lease_expires_at_ms=NULL,
             control=NULL, error_code='QUALITY_EXHAUSTED', error_message='质量修复已达上限，未发布',
             finished_at_ms=?, updated_at_ms=? WHERE id=?",
    )
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(&mut *c)
    .await?;
    // Either neighbor can finish last. Never infer adjacency from queue rank.
    sqlx::query(
        "WITH peers AS (
 SELECT j.id,j.started_at_ms,j.status,j.batch_ordinal-f.batch_ordinal AS distance,q.exhausted
 FROM tts_jobs f JOIN tts_jobs j ON j.batch_id=f.batch_id AND j.owner_id=f.owner_id
 AND j.provider_id=f.provider_id AND j.model_key=f.model_key AND j.voice_key=f.voice_key
 AND j.reference_voice_id IS f.reference_voice_id AND j.reference_version IS f.reference_version
 JOIN tts_quality q ON q.job_id=j.id WHERE f.id=?)
 UPDATE tts_quality SET batch_hold=1 WHERE job_id IN
 (SELECT id FROM peers WHERE started_at_ms IS NULL AND status IN ('queued','paused','retry_wait'))
 AND EXISTS(SELECT 1 FROM peers WHERE abs(distance)=1 AND exhausted)",
    )
    .bind(id)
    .execute(&mut *c)
    .await?;
    sqlx::query("UPDATE tts_jobs SET status='paused', error_code='QUALITY_BATCH_HOLD',
             error_message='连续两节修复耗尽，需明确解除暂停', updated_at_ms=? WHERE batch_id=(SELECT batch_id
             FROM tts_jobs WHERE id=?) AND status IN ('paused', 'queued', 'retry_wait') AND id IN
             (SELECT job_id FROM tts_quality WHERE batch_hold)").bind(now).bind(id).execute(c).await?;
    Ok(())
}

#[test]
fn vox_repair_split_detects_new_inline_controls_at_absolute_offsets() {
    let text = "甲。 (remark)乙。";
    let parts = split(text, 20);
    assert!(!crate::tts::adapters::voicestudio::inline_control(text));
    assert!(crate::tts::adapters::voicestudio::unsafe_ranges(
        text,
        parts
            .iter()
            .map(|(s, e)| ((s - 20) as usize, (e - 20) as usize))
    ));
}
