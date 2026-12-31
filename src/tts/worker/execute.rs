use super::*;
use std::io::Write;

enum SendOutcome {
    Audio(Result<Option<Prepared>>),
    Adapter(AdapterError),
    Timeout,
}

struct Prepared {
    stage: crate::files::Stage,
    duration: i64,
    hash: String,
}

impl Worker {
    // Invalid media follows the provider's bad-response path. I/O failures
    // propagate separately so disk-full and uncertain sends remain recoverable.
    async fn prepare_audio(
        &self,
        id: &str,
        ordinal: i64,
        attempt: i64,
        mp3: Vec<u8>,
    ) -> Result<Option<Prepared>> {
        if mp3.len() > 16 * 1024 * 1024 {
            return Ok(None);
        }
        let files = self.files.clone();
        let staging = self.pipeline.stage(id, ordinal, attempt, "stage_sync_hash");
        let (stage, file, hash) = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            let (stage, mut file) = files.stage_file()?;
            file.write_all(&mp3)?;
            file.sync_all()?;
            let hash = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&mp3));
            Ok((stage, file, hash))
        })
        .await??;
        drop(staging);
        let _measure = self.pipeline.stage(id, ordinal, attempt, "measure");
        let Ok(duration) = media::measure(file).await else {
            return Ok(None);
        };
        #[cfg(test)]
        if ordinal == 1 {
            if let Some(ready) = &self.pipeline.measured {
                ready.notify_one();
            }
        }
        Ok(Some(Prepared {
            stage,
            duration,
            hash,
        }))
    }

    // A label or concurrency edit bumps version too. Compare the inputs
    // actually used to construct the adapter, without logging credentials.
    pub(super) async fn same_planner_source(
        c: &mut sqlx::SqliteConnection,
        p: &sqlx::sqlite::SqliteRow,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tts_providers WHERE id=? AND enabled=1 AND kind='voicestudio' AND chunk_chars>=? AND base_url=? AND secret_envelope IS ? AND settings_json=? AND request_timeout_s=?)")
            .bind(p.get::<&str,_>("id")).bind(p.get::<i64,_>("chunk_chars")).bind(p.get::<&str,_>("base_url")).bind(p.get::<Option<&[u8]>,_>("secret_envelope"))
            .bind(p.get::<&str,_>("settings_json")).bind(p.get::<i64,_>("request_timeout_s")).fetch_one(c).await?)
    }

    async fn reference_allowed(
        &self,
        j: &sqlx::sqlite::SqliteRow,
        version: i64,
        dispatch: Option<&str>,
    ) -> Result<bool> {
        if j.get::<Option<&str>, _>("reference_voice_id").is_none()
            && j.get::<Option<&str>, _>("reference_voice_name").is_none()
        {
            return Ok(true);
        }
        let result =
            crate::tts::queue::cloning::job_allowed(&mut *self.pool.acquire().await?, j, dispatch)
                .await;
        if let Err(e) = result {
            self.fail(
                j.get("id"),
                None,
                Some(version),
                crate::tts::queue::cloning::worker_error(e),
            )
            .await?;
            return Ok(false);
        }
        Ok(true)
    }

    pub(in crate::tts) async fn claim_reference_rebind(
        &self,
        id: &str,
        rejected: Option<(i64, &reference::Binding)>,
    ) -> Result<bool> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        // Evaluate expiry in the write statement, including after any wait
        // for SQLite's writer lock.
        let claimed = sqlx::query(
            "UPDATE tts_jobs SET reference_rebind_count=1
            WHERE id=? AND reference_rebind_count=0 AND status='running' AND lease_owner=?
            AND lease_expires_at_ms>CAST(unixepoch('subsec')*1000 AS INTEGER)",
        )
        .bind(id)
        .bind(&self.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if let (1, Some((ordinal, failed))) = (claimed, rejected) {
            // A sibling check can pause the job before registration. Persist
            // the rejection with the retry limit so resume cannot reuse this voice
            // or mistake the rejected POST for an uncertain send.
            let Some(job) = self.owned(&mut tx, id).await? else {
                return Ok(false);
            };
            let cleared = sqlx::query("UPDATE tts_job_chunks SET sending=0 WHERE job_id=? AND ordinal=? AND status='pending' AND sending=1")
                .bind(id)
                .bind(ordinal)
                .execute(&mut *tx)
                .await?;
            if cleared.rows_affected() != 1 {
                return Ok(false);
            }
            // Preserve a concurrent replacement or a newly denied binding.
            if Self::current_binding(&mut tx, &job, Some(failed)).await {
                sqlx::query("DELETE FROM reference_voice_bindings WHERE id=?")
                    .bind(&failed.id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(claimed == 1)
    }

    pub(super) async fn planner_allowed(
        &self,
        c: &mut sqlx::SqliteConnection,
        id: &str,
    ) -> Result<bool> {
        use crate::tts::queue::quality;
        if let Some(reason) = quality::invalid_snapshot(c, id).await? {
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=?)",
            )
            .bind(id)
            .fetch_one(&mut *c)
            .await?
            {
                quality::invalidate(c, id, reason).await?;
            } else {
                sqlx::query("UPDATE tts_jobs SET status='failed',error_code=?,error_message=?,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=?3,finished_at_ms=?3 WHERE id=?4").bind(reason.0).bind(reason.1).bind(crate::auth::now_ms()).bind(id).execute(c).await?;
            }
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) async fn execute_inner(&self, id: &str) -> Result<()> {
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM tts_factory_jobs WHERE job_id=?)",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?
        {
            return Box::pin(self.execute_factory(id)).await;
        }
        // These recordings are complete. Do not reopen a TTS session or
        // sync a reference voice for an audio-only review.
        if self.review_existing(id).await? {
            return Ok(());
        }
        let auto = match self.prepare_auto(id).await {
            Ok(plan) => plan,
            Err(e) => return self.auto_error(id, e).await,
        };
        if !self.boundary(id).await? {
            return Ok(());
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(j) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if let Some(source) = j.get::<Option<&str>, _>("check_source") {
            // Factory whole-section renditions are immutable verified outputs;
            // reject even a pre-existing check job before any copy, TTS or STT.
            let factory: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM audio_renditions WHERE id=? AND provider_kind='factory')",
            )
            .bind(source)
            .fetch_one(&mut *tx)
            .await?;
            if factory {
                crate::tts::queue::quality::invalidate(
                    &mut tx,
                    id,
                    (
                        "QUALITY_CHANGED",
                        "Factory 整节音频已提供时间轴，不能重复检查",
                    ),
                )
                .await?;
                tx.commit().await?;
                return Ok(());
            }
            let generation: i64 =
                sqlx::query_scalar("SELECT generation FROM tts_quality WHERE job_id=?")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
            if generation == 0 {
                tx.commit().await?;
                if self.detect(id, source).await.is_err() {
                    self.fail_source(id).await?
                }
                return Ok(());
            }
            if j.get::<i64, _>("chunks_total") == 0 {
                return Err("lost repair plan".into());
            }
        }
        // Re-enter publication directly on a completed plan. In particular,
        // resuming recognition must never register a reference voice again.
        if j.get::<i64, _>("chunks_total") > 0
            && j.get::<i64, _>("chunks_total") == j.get::<i64, _>("chunks_done")
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=?)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?
        {
            tx.commit().await?;
            return self.complete(id).await;
        }
        let generation: i64 =
            sqlx::query_scalar("SELECT generation FROM tts_quality WHERE job_id=?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .unwrap_or(0);
        if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=? AND provider_version IS NOT NULL)").bind(id).fetch_one(&mut *tx).await?{
            if let Some(reason)=crate::tts::queue::quality::invalid_snapshot(&mut tx,id).await?{
                crate::tts::queue::quality::invalidate(&mut tx,id,reason).await?;
                tx.commit().await?;
                return Ok(())
            }
        }
        let demo = j.get::<&str, _>("kind") == "demo";
        let mut sample_lang = None;
        let text: String = if demo {
            let lang: String = sqlx::query_scalar(
                "SELECT sample_lang FROM tts_demo_clips WHERE id=? AND job_id=?",
            )
            .bind(j.get::<&str, _>("demo_clip_id"))
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            sample_lang = Some(lang.clone());
            super::super::demo::sample(&lang).into()
        } else {
            sqlx::query_scalar("SELECT text FROM section_revisions WHERE id=?")
                .bind(j.get::<&str, _>("section_revision_id"))
                .fetch_one(&mut *tx)
                .await?
        };
        let submitted = j
            .get::<Option<&str>, _>("planner_json")
            .map(serde_json::from_str::<planner::Policy>)
            .transpose()?;
        let policy = auto.clone().or_else(|| submitted.clone());
        let mut planned = None;
        if let Some(policy) = &policy {
            if !policy.supports(j.get("model_key"))
                || demo
                || serde_json::from_str::<Value>(j.get("options_json"))?["language"] != "zh"
            {
                tx.rollback().await?;
                self.fail(id, None, None, AdapterError::InvalidRequest(String::new()))
                    .await?;
                return Ok(());
            }
            if j.get::<i64, _>("chunks_total") == 0 {
                tx.commit().await?;
                let raw = text.clone();
                let policy = policy.clone();
                let permit = planner::SLOTS.acquire().await?;
                planned = Some(
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        policy.plan(&raw)
                    })
                    .await?,
                );
                tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                let Some(current) = self.owned(&mut tx, id).await? else {
                    return Ok(());
                };
                if current.get::<i64, _>("chunks_total") != 0
                    || current.get::<&str, _>("planner_json") != j.get::<&str, _>("planner_json")
                    || current.get::<&str, _>("section_revision_id")
                        != j.get::<&str, _>("section_revision_id")
                {
                    return Ok(());
                }
            }
            if !self.boundary_in(&mut tx, id).await? || !self.planner_allowed(&mut tx, id).await? {
                tx.commit().await?;
                return Ok(());
            }
        }
        let p = sqlx::query("SELECT * FROM tts_providers WHERE id=?")
            .bind(j.get::<&str, _>("provider_id"))
            .fetch_one(&mut *tx)
            .await?;
        let m = sqlx::query("SELECT * FROM tts_models WHERE provider_id=? AND model_key=?")
            .bind(j.get::<&str, _>("provider_id"))
            .bind(j.get::<&str, _>("model_key"))
            .fetch_one(&mut *tx)
            .await?;
        if policy.is_some() && p.get::<&str, _>("kind") != "voicestudio" {
            tx.rollback().await?;
            self.fail(id, None, None, AdapterError::InvalidRequest(String::new()))
                .await?;
            return Ok(());
        }
        if policy.is_some() && generation == 0 {
            // Migration and a lost lease can both leave the final send marked
            // in flight. Fail before offering a resend or registering a voice.
            let exhausted: Option<i64> = sqlx::query_scalar(
                "SELECT ordinal FROM tts_job_chunks WHERE job_id=?1 AND status='pending'
                 AND planner_sends >= CASE WHEN qwen_split THEN 1 ELSE 3 END
                 AND ordinal IN (SELECT ordinal FROM tts_job_chunks WHERE job_id=?1 AND sending=1
                     UNION ALL SELECT (SELECT ordinal FROM tts_job_chunks
                         WHERE job_id=?1 AND status='pending' ORDER BY start_char LIMIT 1))
                 LIMIT 1",
            )
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(ordinal) = exhausted {
                tx.rollback().await?;
                // fail fences the lease and clears sending in the failure transaction.
                return self
                    .fail(
                        id,
                        Some(ordinal),
                        None,
                        AdapterError::InvalidRequest("中文分句请求次数已用尽".into()),
                    )
                    .await;
            }
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_job_chunks WHERE job_id=? AND sending=1)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?
            {
                Self::hold_send(&mut tx, id).await?;
                tx.commit().await?;
                return Ok(());
            }
        }
        let dispatch_hash = crate::tts::queue::quality::identity(&mut tx, id).await?;
        let caps: Capabilities = serde_json::from_str(m.get("capabilities_json"))?;
        let qwen = !demo
            && generation == 0
            && p.get::<&str, _>("kind") == "voicestudio"
            && j.get::<&str, _>("model_key") == "qwen3-tts";
        let mut limit =
            (p.get::<i64, _>("chunk_chars") as usize).min(caps.max_input_chars as usize);
        if qwen {
            limit = limit.min(planner::QWEN_MAX);
        }
        let progress = |s: &str| {
            if policy.is_some() {
                s.chars().count()
            } else {
                chunker::count(s, &caps.count_rule)
            }
        };
        if j.get::<i64, _>("chunks_total") == 0 {
            let spans = if let Some(plan) = planned {
                plan
            } else if demo {
                Ok(vec![(0, text.chars().count())])
            } else {
                chunker::chunk(&text, limit, &caps.count_rule)
            };
            match spans {
                Err(code) => {
                    sqlx::query("UPDATE tts_jobs SET status='failed',error_code=?,error_message=?,lease_owner=NULL,lease_expires_at_ms=NULL,finished_at_ms=?,updated_at_ms=? WHERE id=?").bind(code).bind(if code=="NOTHING_TO_READ"{"这一节没有可朗读的内容"}else if policy.is_some(){"无法在当前模型的输入限制内完成分句"}else{"文字中有超过每块上限的完整字符"}).bind(crate::auth::now_ms()).bind(crate::auth::now_ms()).bind(id).execute(&mut *tx).await?;
                    tx.commit().await?;
                    return Ok(());
                }
                Ok(spans) => {
                    // chunks_total stays zero until the last page commits. A new
                    // lease recomputes the frozen plan and verifies every staged
                    // row before filling gaps. No dispatch can see a prefix.
                    for (page, batch) in spans.chunks(128).enumerate() {
                        if page > 0 {
                            tx.commit().await?;
                            tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                            if !self.boundary_in(&mut tx, id).await?
                                || (policy.is_some() && !self.planner_allowed(&mut tx, id).await?)
                            {
                                tx.commit().await?;
                                return Ok(());
                            }
                            if auto.is_some()
                                && !crate::tts::reading_ai::automatic::authorized(&mut tx, id)
                                    .await?
                            {
                                tx.commit().await?;
                                return self.auto_error(id, automatic::revoked()).await;
                            }
                        }
                        let mut q=sqlx::QueryBuilder::new("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status) ");
                        q.push_values(batch.iter().enumerate(), |mut row, (i, &(a, b))| {
                            row.push_bind(id)
                                .push_bind((page * 128 + i) as i64)
                                .push_bind(a as i64)
                                .push_bind(b as i64)
                                .push_bind("pending");
                        });
                        q.push(" ON CONFLICT(job_id,ordinal) DO UPDATE SET status='pending' WHERE status='pending' AND start_char=excluded.start_char AND end_char=excluded.end_char AND planner_sends=0");
                        if q.build().execute(&mut *tx).await?.rows_affected() != batch.len() as u64
                        {
                            return Err("staged plan changed".into());
                        }
                    }
                    if sqlx::query_scalar::<_, i64>(
                        "SELECT count(*) FROM tts_job_chunks WHERE job_id=?",
                    )
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?
                        != spans.len() as i64
                    {
                        return Err("inconsistent plan".into());
                    }
                    if policy.is_some() && self.owned(&mut tx, id).await?.is_none() {
                        return Ok(());
                    }
                    sqlx::query("UPDATE tts_jobs SET chunks_total=?,chars_total=? WHERE id=?")
                        .bind(spans.len() as i64)
                        .bind(progress(&text) as i64)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        tx.commit().await?;
        let kind: ProviderKind = serde_json::from_value(Value::String(p.get("kind")))?;
        let Some(adapter) = registry::adapter_with_enabled(kind, self.fake_enabled) else {
            self.fail(id, None, None, AdapterError::InvalidRequest(String::new()))
                .await?;
            return Ok(());
        };
        let base = Url::parse(p.get("base_url"))?;
        let secret = if let Some(bytes) = p.get::<Option<Vec<u8>>, _>("secret_envelope") {
            let key =
                std::env::var_os("TALESHELF_MASTER_KEYRING_PATH").ok_or("keyring unavailable")?;
            let ring = crate::crypto::MasterKeyRing::load(std::path::Path::new(&key))
                .map_err(|_| "keyring unavailable")?;
            Some(secrets::decrypt(
                &ring,
                uuid::Uuid::parse_str(p.get("id"))?,
                kind.key(),
                &bytes,
            )?)
        } else {
            None
        };
        let settings: Value = serde_json::from_str(p.get("settings_json"))?;
        let http = registry::http_client(p.get::<i64, _>("request_timeout_s") as u64)?;
        let ctx = ProviderCtx {
            base_url: &base,
            secret: secret.as_ref(),
            settings: &settings,
            http: &http,
        };
        let legacy = j.get::<i64, _>("studio_policy") == 0;
        if kind == ProviderKind::VoiceStudio {
            use adapters::voicestudio as vs;
            let model = j.get("model_key");
            if !legacy
                && j.get::<Option<&str>, _>("reference_voice_id").is_none()
                && !vs::voice_allowed("voicestudio", model, j.get("voice_key"))
            {
                self.fail(
                    id,
                    None,
                    None,
                    AdapterError::InvalidRequest("请为当前模型选择兼容声音。".into()),
                )
                .await?;
                return Ok(());
            }
            if vs::engine(model) == vs::Engine::Vox {
                // Validate every frozen boundary before any upload or speech call.
                let spans:Vec<(i64,i64)>=sqlx::query_as("SELECT start_char,end_char FROM tts_job_chunks WHERE job_id=? AND status='pending'").bind(id).fetch_all(&self.pool).await?;
                if vs::unsafe_ranges(
                    &text,
                    spans.into_iter().map(|(a, b)| (a as usize, b as usize)),
                ) {
                    self.fail(
                        id,
                        None,
                        None,
                        AdapterError::InvalidRequest(vs::VOX_ERROR.into()),
                    )
                    .await?;
                    return Ok(());
                }
            }
        }
        let options: Map<String, Value> = if kind == ProviderKind::VoiceStudio {
            let raw = serde_json::from_str(j.get("options_json"))?;
            match adapters::voicestudio::validate_options(j.get("model_key"), &raw, legacy) {
                Ok(valid) => valid,
                Err(e) => {
                    self.fail(id, None, Some(p.get("version")), e).await?;
                    return Ok(());
                }
            }
        } else {
            serde_json::from_str(j.get("options_json"))?
        };
        if kind == ProviderKind::VoiceStudio
            && demo
            && sample_lang.as_deref() != options["language"].as_str()
        {
            self.fail(
                id,
                None,
                Some(p.get("version")),
                AdapterError::InvalidRequest(demo::NO_SAMPLE.into()),
            )
            .await?;
            return Ok(());
        }
        // lazily sync the account-private reference voice before the
        // first chunk; every chunk of this job reuses the cached remote voice.
        let reference_voice_id: Option<String> = j.get("reference_voice_id");
        if !self.reference_allowed(&j, p.get("version"), None).await? {
            return Ok(());
        }
        let mut binding = None;
        // The rebind limit persists across lease restarts (migration 0024):
        // a retry_wait re-claim must not regain a second self-heal.
        let mut can_rebind = j.get::<i64, _>("reference_rebind_count") == 0;
        if let Some(ref_id) = reference_voice_id.as_deref() {
            let result = if generation > 0 {
                Self::read_binding(
                    &mut *self.pool.acquire().await?,
                    ref_id,
                    j.get("provider_id"),
                    j.get::<Option<&str>, _>("reference_hash").unwrap_or(""),
                    j.get("model_key"),
                )
                .await
                .and_then(|b| b.ok_or_else(|| AdapterError::InvalidRequest(String::new())))
            } else {
                self.ensure_reference_binding(
                    &j,
                    &adapter,
                    &ctx,
                    ref_id,
                    None,
                    policy.as_ref().map(|_| &p),
                )
                .await
            };
            match result {
                Ok(remote) => binding = Some(remote),
                Err(e) => {
                    // The provider version keeps Auth/Offline health updates
                    // from hitting the stale-source path.
                    self.fail(id, None, Some(p.get("version")), e).await?;
                    return Ok(());
                }
            }
        }
        let script = policy.as_ref().and_then(|p| p.script(&text));
        let quick = auto.is_some()
            && sqlx::query_scalar::<_, bool>("SELECT quick FROM tts_auto_jobs WHERE job_id=?")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        let chars: Vec<char> = text.chars().collect();
        let offsets: Vec<_> = text
            .char_indices()
            .map(|(i, _)| i)
            .chain([text.len()])
            .collect();
        let mut fresh = false;
        'chunks: loop {
            if !self.boundary(id).await? {
                return Ok(());
            }
            let speech = if let Some(plan) = &auto {
                Some(automatic::Speech {
                    ctx: &ctx,
                    source: &text,
                    offsets: &offsets,
                    script: script.as_ref().ok_or("invalid narration")?,
                    policy: plan,
                    voice: j.get("voice_key"),
                    binding: binding.as_ref(),
                    options: &options,
                    timeout: Duration::from_secs(p.get::<i64, _>("request_timeout_s") as u64),
                    legacy,
                    manual: submitted
                        .as_ref()
                        .and_then(|p| p.cosy_readings.as_deref())
                        .unwrap_or(""),
                })
            } else {
                None
            };
            let alongside = match &speech {
                Some(voice) => match self
                    .before_original(id, voice, std::mem::take(&mut fresh))
                    .await
                {
                    Ok(true) => Some(voice),
                    Ok(false) => None,
                    Err(e) => return self.auto_error(id, e).await,
                },
                None => None,
            };
            let chunk = if qwen && policy.is_some() {
                self.next_qwen(id).await?
            } else {
                sqlx::query("SELECT * FROM tts_job_chunks WHERE job_id=? AND status='pending' ORDER BY ordinal LIMIT 1").bind(id).fetch_optional(&self.pool).await?
            };
            let Some(chunk) = chunk else {
                if alongside.is_some() {
                    return self.auto_error(id, automatic::changed()).await;
                }
                if let Some(speech) = &speech {
                    if let Err(e) = self
                        .finish_scheduled(id, &text, &offsets, Some(speech))
                        .await
                    {
                        return self.auto_error(id, e).await;
                    }
                    if let Err(e) = self.check_pending(id).await {
                        return self.auto_error(id, e).await;
                    }
                }
                break;
            };
            let ordinal: i64 = chunk.get("ordinal");
            let span: String = chars[chunk.get::<i64, _>("start_char") as usize
                ..chunk.get::<i64, _>("end_char") as usize]
                .iter()
                .collect();
            if span.trim().is_empty() {
                let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                if self.owned(&mut tx, id).await?.is_none() {
                    return Ok(());
                }
                let changed=sqlx::query("UPDATE tts_job_chunks SET status='done',file_path=NULL,duration_ms=0 WHERE job_id=? AND ordinal=? AND status='pending'").bind(id).bind(ordinal).execute(&mut *tx).await?.rows_affected();
                if changed == 1 {
                    sqlx::query("UPDATE tts_jobs SET chunks_done=chunks_done+1,chars_done=chars_done+?,lease_expires_at_ms=?,updated_at_ms=? WHERE id=?").bind(progress(&span) as i64).bind(crate::auth::now_ms()+60_000).bind(crate::auth::now_ms()).bind(id).execute(&mut *tx).await?;
                }
                tx.commit().await?;
                continue;
            }
            if qwen && policy.is_none() && progress(&span) > limit {
                match chunker::chunk(&span, limit, &caps.count_rule) {
                    Ok(parts) if self.subdivide_qwen(&chunk, &parts, false).await? => continue,
                    _ => {
                        self.fail(
                            id,
                            Some(ordinal),
                            None,
                            AdapterError::InvalidRequest(
                                "Qwen3-TTS 无法按当前上限安全分块，请检查来源设置。".into(),
                            ),
                        )
                        .await?;
                        return Ok(());
                    }
                }
            }
            let packet = if let (Some(policy), Some(script)) = (&policy, &script) {
                policy
                    .synthesis(
                        script,
                        chunk.get::<i64, _>("start_char") as usize,
                        chunk.get::<i64, _>("end_char") as usize,
                    )
                    .ok_or("invalid packet")?
            } else {
                std::borrow::Cow::Borrowed(span.trim())
            };
            let packet = packet.as_ref();
            // No text, options, provider response or credentials belong in worker logs.
            if let Some(valid_id) = crate::worker_ops::canonical_uuid(id) {
                crate::worker_ops::log_raw(&format!(
                    "TTS synthesize: job={valid_id} chunk={ordinal}"
                ));
            } else {
                crate::worker_ops::log_raw(&format!("TTS synthesize: chunk={ordinal}"));
            }
            let mut options = options.clone();
            if generation > 0 && adapters::voicestudio::native(kind.key(), j.get("model_key")) {
                for (key, column) in [("seed", "repair_seed"), ("num_step", "repair_steps")] {
                    if let Some(value) = chunk.get::<Option<i64>, _>(column) {
                        options.insert(key.into(), Value::from(value));
                    }
                }
            }
            let mut request = 0;
            let mut sends_left = true;
            let mut check_error = None;
            let mut attempt: i64 = chunk.get("planner_sends");
            let (
                Prepared {
                    stage,
                    duration,
                    hash,
                },
                elapsed,
            ) = {
                if !self
                    .reference_allowed(
                        &j,
                        p.get("version"),
                        binding.as_ref().map(|b| b.hash.as_str()),
                    )
                    .await?
                {
                    return Ok(());
                }
                let voice_key = binding
                    .as_ref()
                    .map_or_else(|| j.get("voice_key"), |b| b.remote.as_str());
                if kind == ProviderKind::VoiceStudio
                    && binding.is_none()
                    && catalog::private_voice(
                        &mut *self.pool.acquire().await?,
                        p.get("id"),
                        voice_key,
                    )
                    .await?
                {
                    self.fail(
                        id,
                        Some(ordinal),
                        Some(p.get("version")),
                        AdapterError::InvalidRequest(catalog::PRIVATE_VOICE.into()),
                    )
                    .await?;
                    return Ok(());
                }
                #[cfg(test)]
                if let Some(gate) = &self.boundary_gate {
                    gate.pause_async().await;
                }
                // Planner and repair sends have their own transactional
                // reservations below. Plain synthesis needs the same last gate.
                if policy.is_none() && generation == 0 && !self.boundary(id).await? {
                    return Ok(());
                }
                if let Some(policy) = &policy {
                    let mut gate = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                    if !self.boundary_in(&mut gate, id).await?
                        || !self.planner_allowed(&mut gate, id).await?
                    {
                        gate.commit().await?;
                        return Ok(());
                    }
                    if auto.is_some()
                        && !crate::tts::reading_ai::automatic::authorized(&mut gate, id).await?
                    {
                        gate.commit().await?;
                        return self.auto_error(id, automatic::revoked()).await;
                    }
                    let water = if auto.is_some() {
                        let (done,checked):(i64,i64)=sqlx::query_as(
                            "SELECT j.chunks_done,a.checked FROM tts_jobs j JOIN tts_auto_jobs a ON j.id=a.job_id WHERE j.id=?"
                        ).bind(id).fetch_one(&mut *gate).await?;
                        // Only a fresh overlap may have an unfinished audit.
                        let overlap = alongside.is_some();
                        if ordinal != done || checked > done || done - checked > 1 {
                            gate.commit().await?;
                            return self.auto_error(id, automatic::changed()).await;
                        }
                        if (done > checked && !overlap)
                            || (overlap
                                && !quick
                                && (chunk.get::<bool, _>("qwen_split")
                                    || attempt != 0
                                    || !self.pipeline.eligible(&mut *gate, id, false).await?))
                        {
                            gate.commit().await?;
                            continue 'chunks;
                        }
                        Some((done, checked))
                    } else {
                        None
                    };
                    let current=sqlx::query("SELECT p.chunk_chars,m.capabilities_json FROM tts_providers p JOIN tts_models m ON m.provider_id=p.id WHERE p.id=? AND p.kind='voicestudio' AND m.model_key=?").bind(p.get::<&str,_>("id")).bind(j.get::<&str,_>("model_key")).fetch_one(&mut *gate).await?;
                    let live: Capabilities =
                        serde_json::from_str(current.get("capabilities_json"))?;
                    let valid = Self::current_binding(&mut gate, &j, binding.as_ref()).await
                        && policy.fits(packet)
                        && Self::same_planner_source(&mut gate, &p).await?
                        && current.get::<i64, _>("chunk_chars") >= policy.chunk_chars as i64
                        && live.max_input_chars as usize >= policy.max_input_chars
                        && chunker::count(packet, &live.count_rule)
                            <= (current.get::<i64, _>("chunk_chars") as usize)
                                .min(live.max_input_chars as usize);
                    // Count uncertain sends as well as ordinary retries. Only
                    // explicit retry resets this counter. Repairs have their own ledger.
                    let allowed = if valid && generation == 0 {
                        let sends:Option<i64>=sqlx::query_scalar("UPDATE tts_job_chunks SET planner_sends=planner_sends+1,sending=1 WHERE job_id=? AND ordinal=? AND status='pending' AND sending=0 AND planner_sends<(CASE WHEN qwen_split THEN 1 ELSE 3 END) RETURNING planner_sends").bind(id).bind(ordinal).fetch_optional(&mut *gate).await?;
                        if let Some(n) = sends {
                            attempt = n;
                        }
                        sends_left =
                            !chunk.get::<bool, _>("qwen_split") && sends.is_some_and(|n| n < 3);
                        sends.is_some()
                    } else {
                        valid
                    };
                    gate.commit().await?;
                    if let Some((done, checked)) = water.filter(|_| allowed) {
                        self.pipeline.water(id, done, checked, true);
                    }
                    if !allowed {
                        self.fail(
                            id,
                            Some(ordinal),
                            None,
                            AdapterError::InvalidRequest("中文分句超过来源限制或重试次数".into()),
                        )
                        .await?;
                        return Ok(());
                    }
                }
                if generation > 0 {
                    let Some(n) = self
                        .reserve_repair(&j, generation, ordinal, binding.as_ref())
                        .await?
                    else {
                        return Ok(());
                    };
                    request = n;
                }
                let req = SynthRequest {
                    model_key: j.get("model_key"),
                    voice_key,
                    text: packet,
                    options: &options,
                };
                let send = tokio::time::timeout(
                    Duration::from_secs(p.get::<i64, _>("request_timeout_s") as u64),
                    async {
                        if policy.as_ref().is_some_and(planner::Policy::narration_seed) {
                            use adapters::voicestudio::{synthesize_packet, Narration};
                            let seed = if generation > 0 {
                                chunk.get("repair_seed")
                            } else {
                                policy.as_ref().and_then(|p| {
                                    p.seed_for(
                                        chunk.get::<i64, _>("start_char") as usize,
                                        chunk.get::<i64, _>("end_char") as usize,
                                    )
                                })
                            };
                            synthesize_packet(&ctx, req, legacy, Some(Narration { seed })).await
                        } else if legacy && kind == ProviderKind::VoiceStudio {
                            adapters::voicestudio::synthesize_frozen(&ctx, req, true).await
                        } else {
                            adapter.synthesize(&ctx, req).await
                        }
                    },
                );
                let timed_send = async {
                    let timer = self.pipeline.stage(id, ordinal, attempt, "synthesis");
                    let start = std::time::Instant::now();
                    let response = send.await;
                    let elapsed = start.elapsed().as_secs_f64().max(0.001);
                    drop(timer);
                    // The sibling audit cannot publish or reserve another
                    // synthesis. Both futures must settle before handling errors.
                    let response = match response {
                        Ok(Ok(output)) => SendOutcome::Audio(
                            self.prepare_audio(id, ordinal, attempt, output.mp3).await,
                        ),
                        Ok(Err(e)) => SendOutcome::Adapter(e),
                        Err(_) => SendOutcome::Timeout,
                    };
                    (response, elapsed)
                };
                let (response, elapsed) = if let Some(voice) = alongside {
                    let (response, checks) =
                        tokio::join!(timed_send, Box::pin(self.audit_chunk(id, voice, true)));
                    // Valid audio checks cancellation in the commit transaction.
                    // Other outcomes may propagate an I/O error, subdivide or
                    // rebind before reaching that transaction.
                    if !matches!(response.0, SendOutcome::Audio(Ok(Some(_)))) {
                        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                        let Some(current) = self.owned(&mut tx, id).await? else {
                            return Ok(());
                        };
                        if current.get::<Option<&str>, _>("effective_control") == Some("cancel") {
                            self.boundary_in(&mut tx, id).await?;
                            tx.commit().await?;
                            return Ok(());
                        }
                        tx.commit().await?;
                    }
                    check_error = checks.err().filter(|e| !automatic::is_lost(e.as_ref()));
                    response
                } else {
                    timed_send.await
                };
                match response {
                    SendOutcome::Audio(prepared) => {
                        let Some(audio) = prepared? else {
                            self.fail(
                                id,
                                Some(ordinal),
                                None,
                                AdapterError::BadResponse(String::new()),
                            )
                            .await?;
                            return Ok(());
                        };
                        (audio, elapsed)
                    }
                    SendOutcome::Adapter(AdapterError::QwenBudget) if qwen => {
                        if !chunk.get::<bool, _>("qwen_split") {
                            let start = chunk.get::<i64, _>("start_char") as usize;
                            let split = match (&script, &policy) {
                                (Some(s), Some(p)) => {
                                    planner::budget_cut_if(&span, |i| p.can_split(s, start + i))
                                }
                                _ => planner::budget_cut(&span),
                            };
                            if let Some(mid) = split {
                                let parts = [(0, mid), (mid, span.chars().count())];
                                if self.subdivide_qwen(&chunk, &parts, true).await? {
                                    if let Some(e) = check_error {
                                        return self.auto_error(id, e).await;
                                    }
                                    continue 'chunks;
                                }
                            }
                        }
                        self.fail(id, Some(ordinal), None, AdapterError::QwenBudget)
                            .await?;
                        return Ok(());
                    }
                    SendOutcome::Adapter(error @ AdapterError::VoiceNotFound { .. })
                        if generation == 0
                            && reference_voice_id.is_some()
                            && sends_left
                            && can_rebind =>
                    {
                        // The remote dropped the lazy clone (host reinstall or
                        // platform reclamation): claim the persisted once-per-
                        // job re-registration limit first (a crash here must not leave the
                        // next lease another free rebind), invalidate the
                        // cached binding, re-register and retry this chunk.
                        let rejected = policy.as_ref().and(binding.as_ref()).map(|b| (ordinal, b));
                        if !self.claim_reference_rebind(id, rejected).await? {
                            self.fail(id, Some(ordinal), Some(p.get("version")), error)
                                .await?;
                            return Ok(());
                        }
                        if let Some(e) = check_error {
                            return self.auto_error(id, e).await;
                        }
                        can_rebind = false;
                        match self
                            .ensure_reference_binding(
                                &j,
                                &adapter,
                                &ctx,
                                reference_voice_id.as_deref().unwrap_or(""),
                                binding.as_ref(),
                                policy.as_ref().map(|_| &p),
                            )
                            .await
                        {
                            Ok(remote) => binding = Some(remote),
                            Err(e) => {
                                self.fail(id, Some(ordinal), Some(p.get("version")), e)
                                    .await?;
                                return Ok(());
                            }
                        }
                        // Rebuild Speech with the current binding and drain
                        // any pending retake before retrying the original.
                        continue 'chunks;
                    }
                    SendOutcome::Adapter(e) => {
                        // A second voice-not-found (or any other error) after
                        // the single allowed re-registration is terminal; the
                        // sanitized provider code stays in the job error.
                        self.fail(id, Some(ordinal), Some(p.get("version")), e)
                            .await?;
                        return Ok(());
                    }
                    SendOutcome::Timeout => {
                        self.fail(
                            id,
                            Some(ordinal),
                            None,
                            AdapterError::Timeout(String::new()),
                        )
                        .await?;
                        return Ok(());
                    }
                }
            };
            let _commit = self.pipeline.stage(id, ordinal, attempt, "commit");
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            let Some(current) = self.owned(&mut tx, id).await? else {
                return Ok(());
            };
            if policy.is_some() {
                if current.get::<Option<&str>, _>("effective_control") == Some("cancel") {
                    self.boundary_in(&mut tx, id).await?;
                    tx.commit().await?;
                    return Ok(());
                }
                if !self.planner_allowed(&mut tx, id).await? {
                    tx.commit().await?;
                    return Ok(());
                }
                if !Self::current_binding(&mut tx, &current, binding.as_ref()).await {
                    tx.rollback().await?;
                    self.fail(
                        id,
                        Some(ordinal),
                        None,
                        AdapterError::InvalidRequest("参考声音已变更".into()),
                    )
                    .await?;
                    return Ok(());
                }
                if auto.is_some()
                    && !crate::tts::reading_ai::automatic::authorized(&mut tx, id).await?
                {
                    tx.commit().await?;
                    return self.auto_error(id, automatic::revoked()).await;
                }
            }
            if generation > 0 {
                // A pause stops the next dispatch. Settle this paid response
                // before applying it, but never retain a canceled result.
                if current.get::<Option<&str>, _>("effective_control") == Some("cancel") {
                    self.boundary_in(&mut tx, id).await?;
                    tx.commit().await?;
                    return Ok(());
                }
                if !self
                    .repair_gate(&mut tx, &current, generation, binding.as_ref())
                    .await?
                {
                    tx.commit().await?;
                    return Ok(());
                }
                Self::settle(&mut tx, id, generation, request, "done").await?;
            }
            let path = format!("audio/tmp-jobs/{id}/{}.mp3", uuid::Uuid::new_v4());
            self.files.publish(&stage, &path)?;
            let save: Result<bool>=async {
                let changed=sqlx::query("UPDATE tts_job_chunks SET status='done',sending=0,recording_hash=?,dispatch_identity=?,file_path=?,duration_ms=? WHERE job_id=? AND ordinal=? AND status='pending'").bind(hash).bind(serde_json::json!([dispatch_hash,p.get::<i64,_>("version"),binding.as_ref().map(|b|&b.id),binding.as_ref().map(|b|format!("{:x}",<sha2::Sha256 as sha2::Digest>::digest(&b.remote))),binding.as_ref().map(|b|&b.hash)]).to_string()).bind(&path).bind(duration).bind(id).bind(ordinal).execute(&mut *tx).await?;
                if changed.rows_affected()!=1 || self.owned(&mut tx,id).await?.is_none() {
                    return Err("lost chunk lease".into());
                }
                let now=crate::auth::now_ms();
                sqlx::query("UPDATE tts_jobs SET reference_hash=coalesce(reference_hash,?),chunks_done=chunks_done+1,chars_done=chars_done+?,attempts=0,error_code=NULL,error_message=NULL,next_attempt_at_ms=NULL,lease_expires_at_ms=?,updated_at_ms=? WHERE id=?").bind(binding.as_ref().map(|b|b.hash.as_str())).bind(progress(&span) as i64).bind(now+60_000).bind(now).bind(id).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO tts_model_speed(provider_id,model_key,chars_per_sec,samples,updated_at_ms) VALUES(?,?,?,1,?) ON CONFLICT(provider_id,model_key) DO UPDATE SET chars_per_sec=0.3*excluded.chars_per_sec+0.7*tts_model_speed.chars_per_sec,samples=tts_model_speed.samples+1,updated_at_ms=excluded.updated_at_ms").bind(p.get::<&str,_>("id")).bind(j.get::<&str,_>("model_key")).bind(progress(&span) as f64/elapsed).bind(now).execute(&mut *tx).await?;
                let proceed = generation == 0 || self.boundary_in(&mut tx,id).await?;
                tx.commit().await?;
                Ok(proceed)
            }.await;
            match save {
                Ok(true) => fresh = true,
                Ok(false) => return Ok(()),
                Err(e) => {
                    let _ = std::fs::remove_file(self.files.resolve(&path)?);
                    return Err(e);
                }
            }
            // Do not abandon a paid response if the preceding checks failed.
            if let Some(e) = check_error {
                return self.auto_error(id, e).await;
            }
        }
        if self.boundary(id).await? {
            let _publication = self.pipeline.stage(id, -1, 0, "publication");
            self.complete(id).await?;
        }
        Ok(())
    }
    async fn hold_send(c: &mut sqlx::SqliteConnection, id: &str) -> Result<()> {
        sqlx::query("UPDATE tts_jobs SET status='paused',control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,error_code='TTS_UNCERTAIN',error_message='合成结果不明，可能已计费。请检查存储和来源，单独继续此任务将重发该段。',updated_at_ms=? WHERE id=?")
            .bind(crate::auth::now_ms()).bind(id).execute(c).await?;
        Ok(())
    }
    pub(crate) async fn fail(
        &self,
        id: &str,
        ordinal: Option<i64>,
        provider_version: Option<i64>,
        error: AdapterError,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(j) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        let now = crate::auth::now_ms();
        if let Some((generation, request)) = sqlx::query_as::<_, (i64, i64)>(
            "SELECT generation,inflight FROM tts_quality WHERE job_id=? AND inflight IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        {
            if matches!(
                error,
                AdapterError::Timeout(_)
                    | AdapterError::Offline(_)
                    | AdapterError::Unavailable(_)
                    | AdapterError::BadResponse(_)
            ) {
                if self.boundary_in(&mut tx, id).await? {
                    Self::uncertain(&mut tx, id).await?
                }
                tx.commit().await?;
                return Ok(());
            }
            Self::settle(&mut tx, id, generation, request, "rejected").await?;
        }
        if let Some(ord) = ordinal {
            if j.get::<Option<&str>, _>("planner_json").is_some()
                && sqlx::query_scalar::<_, bool>(
                    "SELECT sending FROM tts_job_chunks WHERE job_id=? AND ordinal=?",
                )
                .bind(id)
                .bind(ord)
                .fetch_one(&mut *tx)
                .await?
            {
                if matches!(
                    error,
                    AdapterError::Timeout(_)
                        | AdapterError::Offline(_)
                        | AdapterError::Unavailable(_)
                        | AdapterError::BadResponse(_)
                ) && !sqlx::query_scalar::<_,bool>("SELECT planner_sends>=(CASE WHEN qwen_split THEN 1 ELSE 3 END) FROM tts_job_chunks WHERE job_id=? AND ordinal=?").bind(id).bind(ord).fetch_one(&mut *tx).await?
                 && j.get::<Option<&str>, _>("effective_control") != Some("cancel")
                {
                    Self::hold_send(&mut tx, id).await?;
                    tx.commit().await?;
                    return Ok(());
                }
                sqlx::query("UPDATE tts_job_chunks SET sending=0 WHERE job_id=? AND ordinal=?")
                    .bind(id)
                    .bind(ord)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let mut stale_source = false;
        let mut voice_code: Option<i64> = None;
        let (status, code, next, attempts) = match &error {
            AdapterError::VoiceNotFound { code } => {
                // The single re-registration already failed; retrying the same
                // remote identity cannot help. Fail explicitly, keeping only the
                // numeric provider code (never upstream text or keys).
                voice_code = Some(*code);
                (
                    "failed",
                    "VOICE_NOT_FOUND",
                    None,
                    j.get::<i64, _>("attempts"),
                )
            }
            AdapterError::Offline(_) | AdapterError::Auth(_) => {
                // The adapter context belongs to this configuration, not a later admin PATCH.
                // A lost observation only releases this lease; a fresh claim reloads config.
                stale_source = sqlx::query("UPDATE tts_providers SET health_status=?,health_message=?,health_checked_at_ms=? WHERE id=? AND version=?").bind(error.health_status()).bind(error.safe_message()).bind(now).bind(j.get::<&str,_>("provider_id")).bind(provider_version).execute(&mut *tx).await?.rows_affected() == 0;
                (
                    "queued",
                    if matches!(error, AdapterError::Auth(_)) {
                        "AUTH"
                    } else {
                        "OFFLINE"
                    },
                    None,
                    j.get::<i64, _>("attempts"),
                )
            }
            AdapterError::InvalidRequest(_) | AdapterError::QwenBudget => (
                "failed",
                "INVALID_REQUEST",
                None,
                j.get::<i64, _>("attempts"),
            ),
            _ => {
                let attempt: i64 = if let Some(o) = ordinal {
                    sqlx::query_scalar("UPDATE tts_job_chunks SET attempts=attempts+1 WHERE job_id=? AND ordinal=? RETURNING attempts").bind(id).bind(o).fetch_one(&mut *tx).await?
                } else {
                    j.get::<i64, _>("attempts") + 1
                };
                let (code, max) = match error {
                    AdapterError::BadResponse(_) => ("BAD_RESPONSE", 3),
                    AdapterError::RateLimited { .. } => ("RATE_LIMITED", 8),
                    AdapterError::Timeout(_) => ("TIMEOUT", 8),
                    _ => ("UNAVAILABLE", 8),
                };
                let delay = 15_000i64
                    .saturating_mul(1i64 << ((attempt - 1).clamp(0, 10) as u32))
                    .min(600_000);
                let delay = if let AdapterError::RateLimited {
                    retry_after_s: Some(s),
                    ..
                } = error
                {
                    delay.max(i64::from(s) * 1000)
                } else {
                    delay
                };
                if attempt >= max
                    || (j.get::<Option<&str>, _>("planner_json").is_some() && attempt >= 3)
                {
                    ("failed", code, None, attempt)
                } else {
                    ("retry_wait", code, Some(now + delay), attempt)
                }
            }
        };
        let exhausted = if let Some(o) =
            ordinal.filter(|_| j.get::<Option<&str>, _>("planner_json").is_some())
        {
            sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM tts_job_chunks WHERE job_id=? AND ordinal=? AND planner_sends>=(CASE WHEN qwen_split THEN 1 ELSE 3 END) AND NOT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=? AND generation>0))").bind(id).bind(o).bind(id).fetch_one(&mut *tx).await?
        } else {
            false
        };
        let (status, next) = if exhausted {
            stale_source = false;
            ("failed", None)
        } else {
            (status, next)
        };
        // A control issued during the request wins over retry/provider handling.
        let explicit = j.get::<Option<&str>, _>("effective_control");
        let status = match explicit {
            Some("cancel") => "canceled",
            Some("pause") => "paused",
            _ => status,
        };
        let next = if stale_source {
            j.get("next_attempt_at_ms")
        } else {
            next
        };
        let code = if stale_source {
            j.get::<Option<&str>, _>("error_code")
        } else {
            Some(code)
        };
        let owned_message;
        let safe_message;
        let message: Option<&str> = if stale_source {
            j.get::<Option<&str>, _>("error_message")
        } else if let Some(voice) = voice_code {
            owned_message = format!("远端参考声音已失效（来源业务码 {voice}）");
            Some(&owned_message)
        } else {
            safe_message = error.safe_message();
            Some(&safe_message)
        };
        sqlx::query("UPDATE tts_jobs SET status=?,control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,attempts=?,next_attempt_at_ms=?,error_code=?,error_message=?,finished_at_ms=?,updated_at_ms=? WHERE id=?").bind(status).bind(attempts).bind(next).bind(code).bind(message).bind(if ["failed","canceled"].contains(&status){Some(now)}else{None}).bind(now).bind(id).execute(&mut *tx).await?;
        if status == "canceled" {
            sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE tts_jobs SET chunks_total=0,chunks_done=0,chars_total=0,chars_done=0 WHERE id=?").bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
