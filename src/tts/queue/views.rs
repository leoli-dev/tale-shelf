use super::*;
pub(super) const PROJECTION:&str="SELECT coalesce(j.provider_id,'archived') AS provider_snapshot, CASE WHEN j.check_source IS NOT NULL AND q.generation=0 THEN NULL ELSE j.provider_id END AS schedule_slot,j.*,s.current_revision_id AS current_revision_id,q.state AS quality_state,q.batch_hold,q.exhausted,q.replacement,q.inflight,b.id AS current_book_id,c.id AS chapter_id,s.position AS section_position,c.position AS chapter_position,b.title AS book_title,b.cover_path,b.cover_updated_at_ms,c.title AS chapter_title,s.title AS section_title,r.number AS revision_number,coalesce(a.provider_label,p.label,'历史音频') AS provider_label,coalesce(a.model_display_name,m.display_name,j.model_key) AS model_display_name,coalesce(a.voice_display_name,(SELECT v.display_name FROM tts_voices v WHERE v.provider_id=j.provider_id AND v.voice_key=j.voice_key AND (v.model_key=j.model_key OR v.model_key='') AND v.present=1 ORDER BY v.model_key DESC LIMIT 1),j.voice_key) AS voice_display_name,a.id AS playable_rendition_id,a.duration_ms,CASE WHEN j.check_source IS NULL OR q.generation>0 THEN sp.chars_per_sec END AS chars_per_sec,p.max_concurrency,fa.attempt_no AS factory_attempt_no,fa.phase AS factory_attempt_phase,fa.remote_phase AS factory_remote_phase,fa.percent AS factory_percent,fa.failure_preview AS factory_failure_preview,fa.reuse_until_ms AS factory_reuse_until_ms,fa.failure_code AS factory_failure_code,fa.request_sha256 AS factory_request_sha256,fr.verdict AS factory_verdict,fr.summary_json AS factory_summary,fr.warning_count AS factory_warning_count,CASE WHEN fa.task_id IS NOT NULL AND EXISTS(SELECT 1 FROM tts_factory_deletions d JOIN tts_factory_attempts da ON da.task_id=d.task_id WHERE da.job_id=j.id AND d.holds_slot=1) THEN 1 ELSE 0 END AS factory_deletion_holds_slot FROM tts_jobs j LEFT JOIN tts_providers p ON p.id=j.provider_id LEFT JOIN tts_quality q ON q.job_id=j.id LEFT JOIN sections s ON s.id=j.section_id LEFT JOIN chapters c ON c.id=s.chapter_id LEFT JOIN books b ON b.id=c.book_id AND b.owner_id=j.owner_id LEFT JOIN section_revisions r ON r.id=j.section_revision_id LEFT JOIN tts_models m ON m.provider_id=j.provider_id AND m.model_key=j.model_key LEFT JOIN audio_renditions a ON a.id=j.result_rendition_id AND a.book_id=b.id AND b.owner_id=j.owner_id AND b.trashed_at_ms IS NULL LEFT JOIN tts_factory_attempts fa ON fa.job_id=j.id AND fa.current=1 LEFT JOIN tts_factory_reports fr ON fr.rendition_id=a.id LEFT JOIN tts_model_speed sp ON sp.provider_id=j.provider_id AND sp.model_key=j.model_key";
pub(crate) fn voice_label(r: &sqlx::sqlite::SqliteRow) -> &str {
    reference_label(r).unwrap_or_else(|| r.get("voice_display_name"))
}
pub(crate) fn reference_label(r: &sqlx::sqlite::SqliteRow) -> Option<&str> {
    let name = r.get::<Option<&str>, _>("reference_voice_name");
    if name.is_some() || r.get::<Option<&str>, _>("reference_voice_id").is_some() {
        Some(name.filter(|s| !s.trim().is_empty()).unwrap_or("参考声音"))
    } else {
        None
    }
}
pub(crate) async fn job(c: &mut SqliteConnection, u: &str, id: &str) -> Result<Value, ApiError> {
    job_with_schedule(c, u, id, None).await
}

pub(crate) async fn job_without_schedule(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
) -> Result<Value, ApiError> {
    job_with_schedule(c, u, id, Some(&Schedule::new())).await
}

async fn job_with_schedule(
    c: &mut SqliteConnection,
    u: &str,
    id: &str,
    cached: Option<&Schedule>,
) -> Result<Value, ApiError> {
    let row = sqlx::query(&format!(
        "{PROJECTION} WHERE j.owner_id=? AND j.id=? AND j.kind='section'"
    ))
    .bind(u)
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    project(c, &row, cached).await
}
/// 只展示已知的策略标识。冻结策略可能包含私有读音规则，不能进入队列或音频列表。
pub(crate) fn planner_label(v: &mut Value, row: &sqlx::sqlite::SqliteRow) {
    use crate::tts::planner::{Policy, VERSION};
    if let Some(policy) = row
        .get::<Option<&str>, _>("planner_json")
        .and_then(|raw| serde_json::from_str::<Policy>(raw).ok())
    {
        if policy.version == VERSION || policy.narration() {
            v["planner_version"] = Value::String(policy.version);
        }
    }
}
pub(super) async fn project(
    c: &mut SqliteConnection,
    r: &sqlx::sqlite::SqliteRow,
    cached: Option<&Schedule>,
) -> Result<Value, ApiError> {
    let mut v = json!({"provider_id":r.get::<&str,_>("provider_snapshot")});
    planner_label(&mut v, r);
    if v["planner_version"]
        .as_str()
        .is_some_and(crate::tts::planner::narration_version)
    {
        if let Some(summary) = automatic_review::summary(c, r.get("owner_id"), r.get("id")).await? {
            v["automatic"] = summary
        }
    }
    if let Some(state) = r.get::<Option<&str>, _>("quality_state") {
        v["quality"] = json!({
            "current_revision":r.get::<Option<&str>,_>("current_revision_id").is_some_and(|rev|Some(rev)==r.get::<Option<&str>,_>("section_revision_id")),
            "state":state,"batch_hold":r.get::<bool,_>("batch_hold"),
            "exhausted":r.get::<bool,_>("exhausted"),
            "replacement":r.get::<Option<&str>,_>("replacement"),
            "needs_reauthorization":r.get::<&str,_>("status")=="paused" &&
                (r.get::<Option<i64>,_>("inflight").is_some() ||
                r.get::<Option<&str>,_>("error_code")==Some("QUALITY_UNCERTAIN"))
        });
    }
    for key in [
        "id",
        "kind",
        "status",
        "model_display_name",
        "voice_display_name",
        "provider_label",
    ] {
        v[key] = json!(r.get::<String, _>(key));
    }
    for key in [
        "preset_id",
        "preset_name",
        "control",
        "batch_id",
        "book_id",
        "book_title",
        "chapter_title",
        "chapter_id",
        "section_id",
        "section_title",
        "error_code",
        "error_message",
    ] {
        v[key] = json!(r.get::<Option<String>, _>(key));
    }
    if let Some(label) = reference_label(r) {
        v["voice_display_name"] = json!(label);
        v["preset_name"] = Value::Null;
    }
    v["result_rendition_id"] = json!(r.get::<Option<String>, _>("playable_rendition_id"));
    for key in [
        "chunks_total",
        "chunks_done",
        "chars_total",
        "chars_done",
        "attempts",
        "priority",
        "created_at_ms",
        "updated_at_ms",
    ] {
        v[key] = json!(r.get::<i64, _>(key));
    }
    for key in [
        "revision_number",
        "duration_ms",
        "next_attempt_at_ms",
        "started_at_ms",
        "finished_at_ms",
        "section_position",
        "chapter_position",
    ] {
        v[key] = json!(r.get::<Option<i64>, _>(key));
    }
    v["options"] = serde_json::from_str(r.get("options_json")).map_err(internal)?;
    v["book_id"] = json!(r.get::<Option<String>, _>("current_book_id"));
    v["book_cover_url"] = if r.get::<Option<String>, _>("cover_path").is_some() {
        json!(format!(
            "/api/v1/books/{}/cover?v={}",
            r.get::<String, _>("current_book_id"),
            r.get::<i64, _>("cover_updated_at_ms")
        ))
    } else {
        Value::Null
    };
    // Preserve section semantics; only claim-eligible demos wait ahead.
    // Running jobs always retain their occupied provider slots.
    let fetched;
    let scheduled = if let Some(rows) = cached {
        rows
    } else {
        fetched = schedule(c, r.get("schedule_slot")).await?;
        &fetched
    };
    let at = scheduled.get(r.get::<&str, _>("id"));
    let position = at.and_then(|(position, _)| *position);
    let eta = at.and_then(|(_, ahead)| {
        r.get::<Option<f64>, _>("chars_per_sec").map(|speed| {
            ((*ahead as f64 / r.get::<i64, _>("max_concurrency") as f64
                + (r.get::<i64, _>("chars_total") - r.get::<i64, _>("chars_done")).max(0) as f64)
                / speed)
                .ceil() as i64
        })
    });
    v["position"] = json!(position);
    v["eta_seconds"] = json!(eta);
    if let Some(attempt_no) = r.get::<Option<i64>, _>("factory_attempt_no") {
        let attempt_phase = r.get::<Option<&str>, _>("factory_attempt_phase");
        let phase = r
            .get::<Option<&str>, _>("factory_remote_phase")
            .or(attempt_phase);
        v["attempt_no"] = json!(attempt_no);
        if let Some(phase) = phase {
            v["phase"] = json!(phase);
        }
        v["percent"] = json!(r.get::<Option<i64>, _>("factory_percent").unwrap_or(0));
        v["failure_preview"] = r
            .get::<Option<&str>, _>("factory_failure_preview")
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .unwrap_or(Value::Null);
        v["reuse_until_ms"] = json!(r.get::<Option<i64>, _>("factory_reuse_until_ms"));
        let remote_hold = matches!(attempt_phase, Some("uncertain" | "resend" | "poll"));
        let deletion_hold = r.get::<Option<i64>, _>("factory_deletion_holds_slot") == Some(1);
        v["holds_slot"] = json!(remote_hold || deletion_hold);
        v["needs_disposal"] =
            json!(attempt_phase == Some("ready") && r.get::<&str, _>("status") == "failed");
        v["unconfirmed"] = json!(
            matches!(attempt_phase, Some("uncertain" | "resend"))
                && r.get::<Option<&str>, _>("factory_request_sha256").is_none()
        );
        v["quality_verdict"] = json!(r.get::<Option<&str>, _>("factory_verdict"));
        v["quality_summary"] = r
            .get::<Option<&str>, _>("factory_summary")
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .unwrap_or(Value::Null);
        v["warning_count"] = json!(r.get::<Option<i64>, _>("factory_warning_count"));
    }
    Ok(v)
}
type Schedule = std::collections::HashMap<String, (Option<usize>, i64)>;
async fn schedule(c: &mut SqliteConnection, provider: Option<&str>) -> Result<Schedule, ApiError> {
    let now = crate::auth::now_ms();
    let rows = sqlx::query("WITH running AS (SELECT owner_id,count(*) AS n FROM tts_jobs WHERE status='running' GROUP BY owner_id) SELECT j.id,j.chars_total-j.chars_done AS remaining,j.status FROM tts_slots j LEFT JOIN user_queue_state u ON u.user_id=j.owner_id LEFT JOIN running r ON r.owner_id=j.owner_id WHERE j.slot IS ? AND (j.status='running' OR (j.status IN ('queued','retry_wait') AND (j.kind='demo' OR coalesce(u.paused,0)=0) AND (j.kind<>'demo' OR ((j.status='queued' OR j.next_attempt_at_ms<=?) AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms<=?))))) ORDER BY (j.status='running') DESC,j.priority DESC,coalesce(r.n,0),j.queue_rank,j.created_at_ms,j.id").bind(provider).bind(now).bind(now).fetch_all(&mut *c).await.map_err(internal)?;
    let mut result = Schedule::new();
    let (mut position, mut ahead) = (0, 0);
    for row in rows {
        let running = row.get::<&str, _>("status") == "running";
        if !running {
            position += 1;
        }
        result.insert(
            row.get("id"),
            (if running { None } else { Some(position) }, ahead),
        );
        ahead += row.get::<i64, _>("remaining").max(0);
    }
    Ok(result)
}
pub(super) async fn order_version(
    c: &mut SqliteConnection,
    owner: &str,
) -> Result<String, ApiError> {
    use sha2::{Digest, Sha256};
    let rows=sqlx::query("SELECT id,owner_id,kind,batch_id,batch_ordinal,status,control,priority,queue_rank,created_at_ms FROM tts_jobs WHERE owner_id=? AND kind='section' AND status IN ('queued','retry_wait','paused','running') ORDER BY queue_rank,created_at_ms,id").bind(owner).fetch_all(c).await.map_err(internal)?;
    let values: Vec<_> = rows
        .iter()
        .map(|r| {
            json!([
                r.get::<String, _>("id"),
                r.get::<String, _>("owner_id"),
                r.get::<String, _>("kind"),
                r.get::<Option<String>, _>("batch_id"),
                r.get::<Option<i64>, _>("batch_ordinal"),
                r.get::<String, _>("status"),
                r.get::<Option<String>, _>("control"),
                r.get::<i64, _>("priority"),
                r.get::<i64, _>("created_at_ms")
            ])
        })
        .collect();
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&json!([owner, values])).map_err(internal)?)
    ))
}
pub(crate) async fn queue(c: &mut SqliteConnection, u: &str) -> Result<Value, ApiError> {
    let paused: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT paused FROM user_queue_state WHERE user_id=?),0)",
    )
    .bind(u)
    .fetch_one(&mut *c)
    .await
    .map_err(internal)?;
    let providers=sqlx::query("SELECT p.id AS provider_id,p.label,p.health_status,p.max_concurrency,(SELECT count(*) FROM tts_slots j WHERE j.slot=p.id AND status='running') AS running FROM tts_providers p WHERE p.kind!='factory' AND (p.enabled=1 OR EXISTS(SELECT 1 FROM tts_jobs j WHERE j.provider_id=p.id AND j.owner_id=?)) ORDER BY p.label,p.id").bind(u).fetch_all(&mut *c).await.map_err(internal)?;
    let providers:Vec<_>=providers.iter().map(|p|json!({"provider_id":p.get::<String,_>("provider_id"),"label":p.get::<String,_>("label"),"health_status":p.get::<String,_>("health_status"),"running":p.get::<i64,_>("running"),"max_concurrency":p.get::<i64,_>("max_concurrency")})).collect();
    // Seek active/recent IDs first. Historical terminal members are read only
    // for groups that are currently visible, through the batch index.
    let cutoff = crate::auth::now_ms() - 86_400_000;
    let projection = PROJECTION.replacen(
        "FROM tts_jobs j LEFT JOIN",
        "FROM visible_jobs ids CROSS JOIN tts_jobs j ON j.id=ids.id LEFT JOIN",
        1,
    );
    let rows = sqlx::query(&format!("WITH visible_batches AS (SELECT batch_id FROM tts_jobs WHERE owner_id=? AND batch_id IS NOT NULL AND status IN ('running','queued','retry_wait','paused') UNION SELECT batch_id FROM tts_jobs WHERE owner_id=? AND batch_id IS NOT NULL AND finished_at_ms>=?), visible_jobs AS (SELECT id FROM tts_jobs WHERE owner_id=? AND status IN ('running','queued','retry_wait','paused') UNION SELECT id FROM tts_jobs WHERE owner_id=? AND finished_at_ms>=? UNION SELECT j.id FROM visible_batches b JOIN tts_jobs j ON j.batch_id=b.batch_id) {projection} WHERE j.owner_id=? AND j.kind='section' ORDER BY j.priority DESC,j.queue_rank,j.created_at_ms,j.id"))
        .bind(u).bind(u).bind(cutoff).bind(u).bind(u).bind(cutoff).bind(u)
        .fetch_all(&mut *c).await.map_err(internal)?;
    let mut jobs = Vec::with_capacity(rows.len());
    let mut schedules = std::collections::HashMap::new();
    let mut members: std::collections::HashMap<String, Vec<(i64, usize)>> =
        std::collections::HashMap::new();
    let mut rates = std::collections::HashMap::new();
    for r in rows {
        let provider = r.get::<Option<String>, _>("schedule_slot");
        if !schedules.contains_key(&provider) {
            schedules.insert(provider.clone(), schedule(c, provider.as_deref()).await?);
        }
        let job = project(c, &r, schedules.get(&provider)).await?;
        if let Some(batch) = r.get::<Option<String>, _>("batch_id") {
            rates.entry(batch.clone()).or_insert_with(|| {
                r.get::<Option<f64>, _>("chars_per_sec")
                    .map(|speed| speed * r.get::<i64, _>("max_concurrency") as f64)
            });
            members.entry(batch).or_default().push((
                r.get::<Option<i64>, _>("batch_ordinal").unwrap_or(0),
                jobs.len(),
            ));
        }
        jobs.push(job);
    }
    let visible: Vec<_> = members.keys().collect();
    let batch_rows = sqlx::query("SELECT b.id,b.label,b.created_at_ms FROM json_each(?) visible CROSS JOIN tts_batches b ON b.id=visible.value WHERE b.owner_id=? ORDER BY b.created_at_ms,b.id")
        .bind(serde_json::to_string(&visible).map_err(internal)?).bind(u)
        .fetch_all(&mut *c).await.map_err(internal)?;
    let mut batches = Vec::new();
    for row in batch_rows {
        let id: &str = row.get("id");
        let mut ordered = members.remove(id).unwrap_or_default();
        ordered.sort_by_key(|(ordinal, _)| *ordinal);
        let group: Vec<_> = ordered.iter().map(|(_, index)| &jobs[*index]).collect();
        let active: Vec<_> = group.iter().filter(|j| is_active(j)).collect();
        let count = |status: &str| group.iter().filter(|j| j["status"] == status).count();
        let completed = count("completed");
        let failed = count("failed");
        let canceled = count("canceled");
        let remaining: i64 = active
            .iter()
            .map(|j| {
                (j["chars_total"].as_i64().unwrap_or(0) - j["chars_done"].as_i64().unwrap_or(0))
                    .max(0)
            })
            .sum();
        let status = if active.is_empty() {
            if completed == group.len() {
                "completed"
            } else if failed > 0 {
                "ended"
            } else {
                "canceled"
            }
        } else if active.iter().all(|j| j["control"] == "cancel") {
            "canceling"
        } else if active
            .iter()
            .all(|j| j["status"] == "paused" || j["control"] == "pause")
        {
            "paused"
        } else if active.iter().any(|j| j["status"] == "running") {
            "running"
        } else {
            "queued"
        };
        let rate = rates.get(id).copied().flatten();
        let eta = rate.map(|rate| (remaining as f64 / rate).ceil() as i64);
        let finished = group
            .iter()
            .filter_map(|j| j["finished_at_ms"].as_i64())
            .max();
        let ids: Vec<_> = group.iter().map(|j| &j["id"]).collect();
        batches.push(json!({"id":id,"label":row.get::<String,_>("label"),"created_at_ms":row.get::<i64,_>("created_at_ms"),
            "job_ids":ids,"total":group.len(),"completed":completed,"failed":failed,"canceled":canceled,
            "active_count":active.len(),"remaining_chars":remaining,"status":status,"finished_at_ms":finished,"eta_seconds":eta,"chars_per_second":rate}));
    }
    batches.sort_by_key(|b| b["active_count"].as_u64() == Some(0));
    // Preserve the pre-batch active/recent meanings. Older retained group
    // members live only in batch_history; every full Job is encoded once.
    let (mut active, mut recent, mut history) = (Vec::new(), Vec::new(), Vec::new());
    for job in jobs {
        if is_active(&job) {
            active.push(job);
        } else if job["finished_at_ms"]
            .as_i64()
            .is_some_and(|at| at >= cutoff)
        {
            recent.push(job);
        } else {
            history.push(job);
        }
    }
    recent.sort_by_key(|j| std::cmp::Reverse(j["finished_at_ms"].as_i64()));
    // Move projected Jobs into the envelope; json! would serialize each Value
    // into another tree, including while returning a committed control view.
    Ok(Value::Object(serde_json::Map::from_iter([
        ("paused".into(), Value::Bool(paused)),
        ("order_version".into(), json!(order_version(c, u).await?)),
        ("providers".into(), Value::Array(providers)),
        ("active".into(), Value::Array(active)),
        ("recent".into(), Value::Array(recent)),
        ("batches".into(), Value::Array(batches)),
        ("batch_history".into(), Value::Array(history)),
    ])))
}

fn is_active(job: &Value) -> bool {
    matches!(
        job["status"].as_str(),
        Some("running" | "queued" | "retry_wait" | "paused")
    )
}
