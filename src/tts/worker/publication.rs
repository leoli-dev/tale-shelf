use super::*;
use crate::audio::merge::{measure, merge_stream, Cancellation, OperationBudget, Part, DELAY};

// Only timing and report coordinates survive the page. No SQLite row, audio
// buffer, file handle or per-part source string is retained for the next page.
struct Marker {
    start: i64,
    end: i64,
    audible: bool,
    new: bool,
    seed: Option<i64>,
    steps: Option<i64>,
}

impl Worker {
    async fn feed(
        &self,
        id: &str,
        tx: tokio::sync::mpsc::Sender<Part>,
        source: Option<&[char]>,
        pcm: Option<&crate::files::Stage>,
        length: Option<i64>,
        total: i64,
    ) -> Result<Vec<Marker>> {
        let mut marks = Vec::new();
        let mut end = 0;
        loop {
            let rows=sqlx::query("SELECT c.*,a.checked AS auto_count,
                (SELECT fingerprint FROM tts_auto_calls t WHERE t.job_id=c.job_id AND t.ordinal=c.ordinal AND t.kind='decision') AS accepted_hash
                FROM tts_job_chunks c LEFT JOIN tts_auto_jobs a ON a.job_id=c.job_id
                WHERE c.job_id=? AND c.ordinal>=? ORDER BY c.ordinal LIMIT 32")
                .bind(id).bind(marks.len() as i64).fetch_all(&self.pool).await?;
            if rows.is_empty() {
                break;
            }
            for c in rows {
                let start = c.get::<i64, _>("start_char");
                if c.get::<i64, _>("ordinal") != marks.len() as i64
                    || c.get::<&str, _>("status") != "done"
                    || (length.is_some() && start != end)
                {
                    return Err("incomplete plan".into());
                }
                end = c.get("end_char");
                let path = c.get::<Option<&str>, _>("file_path");
                let audible = c.get::<i64, _>("duration_ms") > 0;
                marks.push(Marker {
                    start,
                    end,
                    audible,
                    new: path.is_some(),
                    seed: c.get("repair_seed"),
                    steps: c.get("repair_steps"),
                });
                if !audible {
                    if path.is_some() {
                        return Err("invalid recording duration".into());
                    }
                    continue;
                }
                let part = if let Some(path) = path {
                    let file = self.files.media_input(path, 16 * 1024 * 1024)?;
                    let hash = if c.get::<Option<i64>, _>("auto_count").is_some() {
                        Some(
                            c.get::<Option<String>, _>("accepted_hash")
                                .ok_or_else(automatic::changed)?,
                        )
                    } else {
                        c.get::<Option<String>, _>("recording_hash")
                    };
                    let file = if let Some(expected) = hash {
                        tokio::task::spawn_blocking(move || -> Result<_> {
                            use sha2::Digest;
                            use std::io::Seek;
                            let mut f = file;
                            let mut h = sha2::Sha256::new();
                            std::io::copy(&mut f, &mut h)?;
                            if format!("{:x}", h.finalize()) != expected {
                                return Err(automatic::changed());
                            }
                            f.rewind()?;
                            Ok(f)
                        })
                        .await??
                    } else {
                        file
                    };
                    if let Some(chars) = source {
                        Part::Narration(
                            file,
                            chars
                                .get(start as usize..end as usize)
                                .ok_or("invalid range")?
                                .iter()
                                .collect(),
                        )
                    } else {
                        Part::Mp3(file)
                    }
                } else {
                    let stage = pcm.ok_or("missing recording")?;
                    let a = c.get::<i64, _>("source_start");
                    let b = c.get::<i64, _>("source_end");
                    if a < 0 || b <= a {
                        return Err("invalid sample range".into());
                    }
                    Part::Pcm(std::fs::File::open(&stage.path)?, a as u64, b as u64)
                };
                if tx.send(part).await.is_err() {
                    return Err("encoder stopped".into());
                }
            }
        }
        if marks.len() as i64 != total || length.is_some_and(|n| n != end) {
            return Err("incomplete source".into());
        }
        Ok(marks)
    }

    async fn watch_publication(&self, id: &str, planned: bool, auto: bool) -> Result<()> {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut tx = self.pool.begin().await?;
            let Some(j) = self.owned(&mut tx, id).await? else {
                return Ok(());
            };
            if j.get::<Option<&str>, _>("effective_control").is_some()
                || (j.get::<bool, _>("user_paused") && j.get::<&str, _>("kind") != "demo")
                || (planned
                    && crate::tts::queue::quality::invalid_snapshot(&mut tx, id)
                        .await?
                        .is_some())
                || (auto && !crate::tts::reading_ai::automatic::authorized(&mut tx, id).await?)
            {
                return Ok(());
            }
        }
    }

    pub(super) async fn hold_media(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if self.boundary_in(&mut tx, id).await? {
            sqlx::query("UPDATE tts_jobs SET status='paused',lease_owner=NULL,lease_expires_at_ms=NULL,error_code='MEDIA_STAGE',error_message='音频校验或写入失败，请检查存储空间和片段文件后继续。',updated_at_ms=? WHERE id=?")
                .bind(crate::auth::now_ms()).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn complete(&self, id: &str) -> Result<()> {
        let (total, count, auto): (i64, i64, bool) = sqlx::query_as(
            "SELECT chunks_total,
             (SELECT count(*) FROM tts_job_chunks WHERE job_id=j.id AND duration_ms>0),
             EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=j.id)
             FROM tts_jobs j WHERE j.id=? AND chunks_total>0 AND chunks_total=chunks_done",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        // Bound simultaneous planned encoders and decoders
        // independently of the configured worker slots (up to 64).
        static PLANNER_MERGES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let frozen: Option<String> =
            sqlx::query_scalar("SELECT planner_json FROM tts_jobs WHERE id=?")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        let policy = frozen
            .as_deref()
            .map(serde_json::from_str::<planner::Policy>)
            .transpose()?;
        let permit = if policy.is_some() {
            let permit = PLANNER_MERGES.acquire().await?;
            if !self.boundary(id).await? {
                return Ok(());
            }
            Some(permit)
        } else {
            None
        };
        if auto {
            let marked = sqlx::query("UPDATE tts_auto_jobs SET phase='merging',current_part=NULL
                WHERE job_id=? AND EXISTS(SELECT 1 FROM tts_jobs j WHERE j.id=tts_auto_jobs.job_id
                AND j.status='running' AND j.lease_owner=? AND j.lease_expires_at_ms>CAST(unixepoch('subsec')*1000 AS INTEGER))")
                .bind(id).bind(&self.id).execute(&self.pool).await?;
            if marked.rows_affected() != 1 {
                return Ok(());
            }
        }
        // A repair plan must still cover the whole revision, in ordinal order.
        let revision_length: Option<i64> = sqlx::query_scalar(
            "SELECT r.char_count FROM tts_jobs j LEFT JOIN tts_quality q ON j.id=q.job_id
             JOIN section_revisions r ON r.id=j.section_revision_id
             WHERE j.id=? AND (j.planner_json IS NOT NULL OR q.generation>0)",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let pcm = match self.repair_pcm(id).await {
            Ok(p) => p,
            Err(_) => return self.fail_source(id).await,
        };
        let config=sqlx::query("SELECT j.model_key,j.options_json,p.kind,r.text FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id LEFT JOIN section_revisions r ON r.id=j.section_revision_id WHERE j.id=?").bind(id).fetch_one(&self.pool).await?;
        let options: Value = serde_json::from_str(config.get("options_json"))?;
        let native = adapters::voicestudio::native(config.get("kind"), config.get("model_key"));
        let reference = config.get::<Option<String>, _>("text").unwrap_or_default();
        let narration = policy
            .as_ref()
            .filter(|p| p.narration())
            .map(|_| reference.chars().collect::<Vec<_>>());
        let bounds = OperationBudget::publication(usize::try_from(count)?)?;
        let (stage, file) = match self.files.stage_file() {
            Ok(pair) => pair,
            Err(_) => return self.hold_media(id).await,
        };
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let cancel = Cancellation::new();
        let operation = async {
            let mut output = tokio::fs::File::from_std(file);
            let (feed, merge) = tokio::join!(
                self.feed(
                    id,
                    send,
                    narration.as_deref(),
                    pcm.as_ref(),
                    revision_length,
                    total
                ),
                merge_stream(receive, &mut output, bounds, cancel.clone())
            );
            let chunks = feed?;
            let merged = merge?;
            output.sync_all().await?;
            drop(output);
            let (samples, duration) =
                measure(std::fs::File::open(&stage.path)?, bounds, cancel.clone()).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((chunks, merged, samples, duration))
        };
        tokio::pin!(operation);
        let result = tokio::select! {
            result=&mut operation=>result,
            signal=self.watch_publication(id,policy.is_some(),auto)=>{
                cancel.cancel();
                let _=operation.await;
                signal?;
                let mut tx=self.pool.begin_with("BEGIN IMMEDIATE").await?;
                if self.boundary_in(&mut tx,id).await? && policy.is_some() && self.planner_allowed(&mut tx,id).await? && auto && !crate::tts::reading_ai::automatic::authorized(&mut tx,id).await? {
                    tx.commit().await?;
                    return self.auto_error(id,automatic::revoked()).await
                }
                tx.commit().await?;
                return Ok(())
            }
        };
        drop(permit);
        let (chunks, merged, samples, duration) = match result {
            Ok(r) => r,
            Err(e) if auto && automatic::is_changed(e.as_ref()) => {
                return self.auto_error(id, e).await
            }
            Err(_) if pcm.is_some() => return self.fail_source(id).await,
            Err(_) => return self.hold_media(id).await,
        };
        let offset = local::offset(&std::fs::File::open(&stage.path)?, samples);
        let verified = offset == Some(DELAY)
            && self.calibrated().await
            && samples
                .checked_sub(DELAY + merged.lengths.iter().sum::<u64>())
                .is_some_and(|padding| (47..623).contains(&padding));
        if pcm.is_some() && !verified {
            return self.fail_source(id).await;
        }
        let delay = if verified { DELAY } else { 0 };
        let mut elapsed = delay;
        let mut lengths = merged.lengths.iter();
        // Emit compact JSON once. Keeping a Value tree for every packet
        // would multiply the resident size of a dense timing map.
        let mapper = policy.as_ref().map(|_| planner::packet_mapper(&reference));
        let mut map = vec![b'['];
        let mut leaves = vec![b'['];
        let mut seams = vec![];
        let mut previous_new = false;
        for c in &chunks {
            // Preserve silent intervals in the timing map.
            let start = elapsed;
            if c.audible {
                let new = c.new;
                if start > delay && (new || previous_new) {
                    seams.push(start)
                }
                previous_new = new;
                elapsed += lengths.next().ok_or("missing sample count")?;
            }
            let mut entry = serde_json::json!({"start_char":c.start,"end_char":c.end,
 "start_ms":if start==delay{0}else{start/24},"end_ms":if elapsed==delay{0}else{elapsed/24}});
            if verified {
                entry["start_sample"] = Value::from(start);
                entry["end_sample"] = Value::from(elapsed);
            }
            if let Some(mapper) = &mapper {
                mapper(&mut entry);
            }
            let mut leaf = serde_json::json!({"start_char":c.start,"end_char":c.end,"upstream_confirmed":false});
            if narration.is_some() {
                if let Some(n) = c.seed {
                    leaf["seed"] = Value::from(n)
                }
            }
            if native {
                for (key, column) in [("seed", c.seed), ("num_step", c.steps)] {
                    if let Some(n) = column.or_else(|| options[key].as_i64()) {
                        leaf[key] = Value::from(n)
                    }
                }
            }
            if map.len() > 1 {
                map.push(b',');
                leaves.push(b',');
            }
            serde_json::to_writer(&mut map, &entry)?;
            serde_json::to_writer(&mut leaves, &leaf)?;
        }
        drop(mapper);
        map.push(b']');
        leaves.push(b']');
        let map = String::from_utf8(map)?;
        let leaves = String::from_utf8(leaves)?;
        if pcm.is_some() {
            let (decoded, n) = self.pcm(&stage).await?;
            if n != samples || !local::seams(&std::fs::File::open(&decoded.path)?, &seams) {
                return self.fail_source(id).await;
            }
        }
        let candidate = self.check_quality(id, &stage, duration).await?;
        let (reference, map, timings) = tokio::task::spawn_blocking(move || {
            let timings = crate::audio::alignment::seed(&reference, &map);
            (reference, map, timings)
        })
        .await?;
        // Serialize the final control check, durable rename and rendition insertion.
        #[cfg(test)]
        if let Some(checkpoint) = &self.publication_checkpoints {
            checkpoint.before.notify_one();
            checkpoint.enter.notified().await;
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        #[cfg(test)]
        if let Some(checkpoint) = &self.publication_checkpoints {
            // A deterministic check/apply interleaving: resume must wait for
            // this writer to either pause atomically or publish atomically.
            let _observed = self.owned(&mut tx, id).await?;
            checkpoint.locked.notify_one();
            checkpoint.apply.notified().await;
        }
        if !self.boundary_in(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(());
        }
        let Some(j) = self.owned(&mut tx, id).await? else {
            return Ok(());
        };
        if j.get::<Option<&str>, _>("planner_json").is_some()
            && !self.planner_allowed(&mut tx, id).await?
        {
            tx.commit().await?;
            return Ok(());
        }
        if !self
            .quality_passed(&mut tx, id, &stage, candidate.as_ref())
            .await?
        {
            tx.commit().await?;
            return Ok(());
        }
        if !automatic::publishable(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(());
        }
        if let Err(e) = crate::tts::queue::cloning::job_allowed(&mut tx, &j, None).await {
            tx.rollback().await?;
            self.fail(id, None, None, crate::tts::queue::cloning::worker_error(e))
                .await?;
            return Ok(());
        }
        // A previously ordinary voice may have become private during the
        // final HTTP call, merge, or a lease restart with all chunks done.
        if j.get::<Option<&str>, _>("reference_voice_id").is_none()
            && sqlx::query_scalar::<_, bool>(
                "SELECT kind='voicestudio' FROM tts_providers WHERE id=?",
            )
            .bind(j.get::<&str, _>("provider_id"))
            .fetch_one(&mut *tx)
            .await?
            && catalog::private_voice(&mut tx, j.get("provider_id"), j.get("voice_key")).await?
        {
            tx.rollback().await?;
            self.fail(
                id,
                None,
                None,
                AdapterError::InvalidRequest(catalog::PRIVATE_VOICE.into()),
            )
            .await?;
            return Ok(());
        }
        if j.get::<&str, _>("kind") == "demo" {
            let clip = j.get::<&str, _>("demo_clip_id");
            let rel = format!("demo/{}/{clip}.mp3", j.get::<&str, _>("provider_id"));
            self.files.publish(&stage, &rel)?;
            let save=async {
                let now=crate::auth::now_ms();
                let n=sqlx::query("UPDATE tts_demo_clips SET status='ready',file_path=?,duration_ms=?,error_message=NULL,updated_at_ms=? WHERE id=? AND job_id=? AND status='pending'").bind(&rel).bind(duration as i64).bind(now).bind(clip).bind(id).execute(&mut *tx).await?.rows_affected();
                if n!=1 {return Err(sqlx::Error::RowNotFound);}
            sqlx::query("UPDATE tts_jobs SET status='completed',error_code=NULL,error_message=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,finished_at_ms=?,updated_at_ms=? WHERE id=?").bind(now).bind(now).bind(id).execute(&mut *tx).await?;
                sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?").bind(id).execute(&mut *tx).await?;
                tx.commit().await
            }.await;
            if let Err(e) = save {
                let _ = std::fs::remove_file(self.files.resolve(&rel)?);
                return Err(e.into());
            }
            return Ok(());
        }
        let revision_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM section_revisions WHERE id=?)")
                .bind(j.get::<&str, _>("section_revision_id"))
                .fetch_one(&mut *tx)
                .await?;
        if !revision_exists {
            return Ok(());
        }
        let snapshot=sqlx::query("SELECT p.kind,p.label,m.display_name,(SELECT v.display_name FROM tts_voices v WHERE v.provider_id=p.id AND v.voice_key=? AND v.present=1 AND (v.model_key='' OR v.model_key=m.model_key) ORDER BY v.model_key DESC LIMIT 1) AS voice_display_name FROM tts_providers p LEFT JOIN tts_models m ON m.provider_id=p.id AND m.model_key=? WHERE p.id=?").bind(j.get::<&str,_>("voice_key")).bind(j.get::<&str,_>("model_key")).bind(j.get::<&str,_>("provider_id")).fetch_one(&mut *tx).await?;
        let rendition = uuid::Uuid::new_v4().to_string();
        let rel = format!(
            "audio/{}/{}/{rendition}.mp3",
            j.get::<&str, _>("book_id"),
            j.get::<&str, _>("section_id")
        );
        let language = match snapshot.get::<&str, _>("kind") {
            "voicestudio" => options["language"].as_str().unwrap_or(""),
            "minimax" => match options["language_boost"].as_str() {
                Some("Chinese") => "zh",
                Some("Chinese,Yue") => "yue",
                Some("English") => "en",
                Some("Japanese") => "ja",
                Some("Korean") => "ko",
                _ => "",
            },
            _ => "",
        };
        let identity = crate::tts::queue::local::snapshot(&mut tx, id).await?;
        // An interrupted original can span catalog changes. Never grant
        // repairs from a publication-time guess about those earlier sends.
        let dispatched = serde_json::json!([
            identity["hash"],
            identity["version"],
            identity["binding"],
            identity["remote_hash"],
            identity["reference_hash"]
        ])
        .to_string();
        let proven=verified && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM tts_job_chunks WHERE job_id=? AND file_path IS NOT NULL AND dispatch_identity IS NOT ?)").bind(id).bind(&dispatched).fetch_one(&mut *tx).await?;
        let digest = merged
            .sha256
            .iter()
            .map(|n| format!("{n:02x}"))
            .collect::<String>();
        self.files.publish(&stage, &rel)?;
        let save=async {
            sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_id,provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)").bind(&rendition).bind(j.get::<&str,_>("book_id")).bind(j.get::<&str,_>("section_id")).bind(j.get::<&str,_>("section_revision_id")).bind(j.get::<&str,_>("provider_id")).bind(snapshot.get::<&str,_>("kind")).bind(snapshot.get::<&str,_>("label")).bind(j.get::<&str,_>("model_key")).bind(snapshot.get::<Option<&str>,_>("display_name").unwrap_or(j.get("model_key"))).bind(j.get::<&str,_>("voice_key")).bind(crate::tts::queue::views::reference_label(&j).unwrap_or_else(||snapshot.get::<Option<&str>,_>("voice_display_name").unwrap_or(j.get("voice_key")))).bind(j.get::<&str,_>("options_json")).bind(&rel).bind(merged.bytes as i64).bind(duration as i64).bind(&map).bind(j.get::<&str,_>("owner_id")).bind(crate::auth::now_ms()).execute(&mut *tx).await?;
            sqlx::query("UPDATE audio_renditions SET planner_json=coalesce((SELECT effective_plan FROM tts_auto_jobs WHERE job_id=?),?),media_sha256=?,synthesis_identity=?,repair_of=?,synthesis_report=?,preset_id=?,preset_name=?,reference_voice_id=?,reference_voice_name=? WHERE id=?").bind(id).bind(j.get::<Option<&str>,_>("planner_json")).bind(&digest).bind(proven.then(||identity.to_string())).bind(j.get::<Option<&str>,_>("check_source")).bind(leaves).bind(j.get::<Option<&str>,_>("preset_id")).bind(j.get::<Option<&str>,_>("preset_name")).bind(j.get::<Option<&str>,_>("reference_voice_id")).bind(j.get::<Option<&str>,_>("reference_voice_name")).bind(&rendition).execute(&mut *tx).await?;
            sqlx::query("UPDATE audio_renditions SET media_check=(SELECT json_object('digest',digest,'state',state,'stt_version',stt_version,'requests',requests,'diagnostic',json(diagnostic),'extra_tts',extra_tts) FROM tts_quality WHERE job_id=? AND digest=?) WHERE id=?")
            .bind(id).bind(&digest).bind(&rendition).execute(&mut *tx).await?;
            if let Some(source)=j.get::<Option<&str>,_>("check_source"){
                sqlx::query("UPDATE audio_renditions SET (repair_root,repair_budget)=(SELECT coalesce(repair_root,id),repair_budget FROM audio_renditions WHERE id=?) WHERE id=?")
                .bind(source).bind(&rendition).execute(&mut *tx).await?;
            } else {
                sqlx::query("UPDATE audio_renditions SET repair_budget=json_object('tts',q.extra_tts,'stt',q.extra_stt,'windows',q.original_windows,'rounds',
                (SELECT json_group_array(json_object('start',t.start_char,'end',s.end_char,'strategy',t.strategy,'seed',t.seed,'steps',t.steps) ORDER BY generation)
                 FROM tts_quality_rounds t JOIN tts_quality_segments s USING(job_id,start_char) WHERE t.job_id=q.job_id))
                FROM tts_quality q WHERE q.job_id=? AND audio_renditions.id=?").bind(id).bind(&rendition).execute(&mut *tx).await?;
            }
            if crate::tts::queue::views::reference_label(&j).is_some(){
                sqlx::query("UPDATE rendition_alignments SET speech_language=? WHERE rendition_id=?").bind(language).bind(&rendition).execute(&mut *tx).await?;
            }else{
            sqlx::query("UPDATE rendition_alignments SET speech_language=coalesce((SELECT coalesce(v.language_override,v.language,'') FROM tts_voices v WHERE v.provider_id=? AND v.voice_key=? AND (v.model_key='' OR v.model_key=?) ORDER BY (v.model_key=?) DESC LIMIT 1),'') WHERE rendition_id=?").bind(j.get::<&str,_>("provider_id")).bind(j.get::<&str,_>("voice_key")).bind(j.get::<&str,_>("model_key")).bind(j.get::<&str,_>("model_key")).bind(&rendition).execute(&mut *tx).await?;
            }

            if crate::audio::alignment::write_artifacts(&self.files,&rel,&reference,&timings).is_err() {
                if pcm.is_some() {
                    return Err(sqlx::Error::Protocol("repair artifacts failed".into()))
                }
                // Media publication remains usable; the persisted alignment job
                // repairs the triple before attempting recognition.
                crate::worker_ops::log_raw("initial alignment artifacts deferred");
            } else {
                sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1,status=CASE WHEN ? THEN 'done' ELSE status END WHERE rendition_id=?").bind(pcm.is_some()).bind(&rendition).execute(&mut *tx).await?;
            }
            // Artifact writes and releasing a long plan can outlive our lease.
            let published = sqlx::query("UPDATE tts_jobs SET status='completed',error_code=NULL,error_message=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,result_rendition_id=?,finished_at_ms=?,updated_at_ms=?
                WHERE id=? AND status='running' AND lease_owner=? AND lease_expires_at_ms>CAST(unixepoch('subsec')*1000 AS INTEGER)")
                .bind(&rendition).bind(crate::auth::now_ms()).bind(crate::auth::now_ms()).bind(id).bind(&self.id).execute(&mut *tx).await?;
            if published.rows_affected() != 1 {
                return Err(sqlx::Error::RowNotFound);
            }
            sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?").bind(id).execute(&mut *tx).await?;
            if j.get::<i64,_>("lease_expires_at_ms") <= crate::auth::now_ms() {
                return Err(sqlx::Error::RowNotFound);
            }
            tx.commit().await
        }.await;
        if let Err(e) = save {
            let _ = std::fs::remove_file(self.files.resolve(&rel)?);
            for suffix in crate::audio::alignment::SUFFIXES {
                let _ = std::fs::remove_file(self.files.resolve(&format!("{rel}{suffix}"))?);
            }
            return Err(e.into());
        }
        Ok(())
    }
}
