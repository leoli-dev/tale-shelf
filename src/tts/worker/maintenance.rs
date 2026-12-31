use super::*;
use crate::worker_ops::{begin_immediate_cancellable, Shutdown, WorkerOpError};
impl Worker {
    pub async fn recover(&self) -> Result<()> {
        self.recover_until(&Shutdown::never()).await
    }
    pub(crate) async fn recover_until(&self, shutdown: &Shutdown) -> Result<()> {
        // Preserve pending controls across a crash, including a cancel during a request.
        let Some(mut tx) = begin_immediate_cancellable(&self.pool, shutdown).await? else {
            return Ok(());
        };
        let now = crate::auth::now_ms();
        // Includes paused and unpublished work. Do not retire a failed
        // parent while the fate of its replacement is still unknown.
        sqlx::query(
            "DELETE FROM tts_factory_live WHERE NOT EXISTS
            (SELECT 1 FROM tts_factory_authorized f WHERE f.job_id=tts_factory_live.job_id)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE tts_factory_attempts AS parent SET phase='retired'
            WHERE phase='reusable' AND reuse_until_ms<=?1 AND reclaim_after_ms<=?1 AND NOT EXISTS
              (SELECT 1 FROM tts_factory_attempts child WHERE child.job_id=parent.job_id
               AND child.retry_of=parent.task_id AND child.phase IN ('uncertain','resend'))",
        )
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM tts_job_chunks WHERE job_id IN (SELECT id FROM tts_jobs WHERE status='running' AND lease_expires_at_ms<=? AND control='cancel')").bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE tts_jobs SET status=CASE control WHEN 'cancel' THEN 'canceled' WHEN 'pause' THEN 'paused' ELSE 'queued' END,finished_at_ms=CASE WHEN control='cancel' THEN ? ELSE NULL END,chunks_total=CASE WHEN control='cancel' THEN 0 ELSE chunks_total END,chunks_done=CASE WHEN control='cancel' THEN 0 ELSE chunks_done END,chars_total=CASE WHEN control='cancel' THEN 0 ELSE chars_total END,chars_done=CASE WHEN control='cancel' THEN 0 ELSE chars_done END,control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,updated_at_ms=? WHERE status='running' AND lease_expires_at_ms<=?").bind(now).bind(now).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE tts_jobs SET status='paused',error_code='QUALITY_UNCERTAIN',error_message='请重新确认修复费用' WHERE status IN ('queued','retry_wait') AND EXISTS(SELECT 1 FROM tts_quality WHERE job_id=tts_jobs.id AND (inflight IS NOT NULL OR tts_jobs.error_code='QUALITY_UNCERTAIN'))").execute(&mut *tx).await?;
        tx.commit().await?;
        if shutdown.is_triggered() {
            return Ok(());
        }
        crate::tts::queue::batches::drain_pending_controls(&self.pool, &self.files)
            .await
            .map_err(|e| WorkerOpError::BatchControl { code: e.code() })?;
        Ok(())
    }
    pub async fn health(&self) -> Result<()> {
        let providers=sqlx::query("SELECT p.* FROM tts_providers p WHERE p.enabled=1 AND p.health_status IN ('offline','error','unknown') AND EXISTS(SELECT 1 FROM tts_jobs j WHERE j.provider_id=p.id AND j.check_source IS NULL AND j.status IN ('queued','retry_wait','paused'))").fetch_all(&self.pool).await?;
        for p in providers {
            let kind: ProviderKind = serde_json::from_value(Value::String(p.get("kind")))?;
            if kind == ProviderKind::Factory {
                self.factory_health(&p).await?;
                continue;
            }
            let Some(adapter) = registry::adapter_with_enabled(kind, self.fake_enabled) else {
                continue;
            };
            let base = Url::parse(p.get("base_url"))?;
            let settings: Value = serde_json::from_str(p.get("settings_json"))?;
            let http = registry::http_client(p.get::<i64, _>("request_timeout_s") as u64)?;
            let secret = if let Some(bytes) = p.get::<Option<Vec<u8>>, _>("secret_envelope") {
                let Some(key) = std::env::var_os("TALESHELF_MASTER_KEYRING_PATH") else {
                    continue;
                };
                let ring = crate::crypto::MasterKeyRing::load(std::path::Path::new(&key))
                    .map_err(|_| WorkerOpError::KeyringUnavailable)?;
                Some(secrets::decrypt(
                    &ring,
                    uuid::Uuid::parse_str(p.get("id"))?,
                    kind.key(),
                    &bytes,
                )?)
            } else {
                None
            };
            let ctx = ProviderCtx {
                base_url: &base,
                secret: secret.as_ref(),
                settings: &settings,
                http: &http,
            };
            if matches!(
                tokio::time::timeout(
                    Duration::from_secs(p.get::<i64, _>("request_timeout_s") as u64),
                    adapter.health(&ctx)
                )
                .await,
                Ok(Ok(()))
            ) {
                // Do not overwrite an administrator's newer configuration or health test.
                sqlx::query("UPDATE tts_providers SET health_status='ok',health_message=NULL,health_checked_at_ms=? WHERE id=? AND version=? AND health_checked_at_ms IS ? AND health_status=?").bind(crate::auth::now_ms()).bind(p.get::<&str,_>("id")).bind(p.get::<i64,_>("version")).bind(p.get::<Option<i64>,_>("health_checked_at_ms")).bind(p.get::<&str,_>("health_status")).execute(&self.pool).await?;
            }
        }
        Ok(())
    }
    pub async fn cleanup(&self) -> Result<()> {
        self.cleanup_until(&Shutdown::never()).await
    }
    pub(crate) async fn cleanup_until(&self, shutdown: &Shutdown) -> Result<()> {
        if shutdown.is_triggered() {
            return Ok(());
        }
        let now = crate::auth::now_ms();
        crate::import::expire(&self.pool, now).await?;
        // Keep section history and entire inactive batches for thirty days.
        // Non-section jobs retain their original seven-day policy.
        let Some(mut retention) = begin_immediate_cancellable(&self.pool, shutdown).await? else {
            return Ok(());
        };
        // Settle crashed admitting batches older than 24 hours so they release
        // book admission locks, idempotency keys, frozen plans and reserved queue ranks.
        sqlx::query(
            "UPDATE tts_batches
             SET admission_state='committed', idempotency_key=NULL, reserved_rank_end=NULL,
                 frozen_plan_json=NULL, updated_at_ms=?1
             WHERE admission_state='admitting' AND coalesce(updated_at_ms, created_at_ms)<?2",
        )
        .bind(now)
        .bind(now - 86_400_000)
        .execute(&mut *retention)
        .await?;
        // A local receive limit can leave a failed job with an unpublished
        // resource. Keep that job (and its batch) until explicit disposal.
        sqlx::query(
            "WITH unpublished AS (
                SELECT j.id,j.batch_id FROM tts_jobs j JOIN tts_factory_attempts a ON a.job_id=j.id
                WHERE a.phase='ready'
            )
            DELETE FROM tts_jobs WHERE status IN ('completed','failed','canceled')
              AND finished_at_ms<CASE WHEN kind='section' THEN ?1 ELSE ?2 END
              AND id NOT IN (SELECT id FROM unpublished)
              AND (batch_id IS NULL OR batch_id IN (
                  SELECT j2.batch_id FROM tts_jobs j2
                  JOIN tts_batches b ON b.id=j2.batch_id
                  WHERE j2.batch_id IS NOT NULL AND b.admission_state<>'admitting'
                  GROUP BY j2.batch_id HAVING sum(j2.status IN ('queued','running','paused','retry_wait'))=0
                  AND max(j2.finished_at_ms)<?1 AND j2.batch_id NOT IN (
                      SELECT batch_id FROM unpublished WHERE batch_id IS NOT NULL)))",
        )
        .bind(now - 30 * 86_400_000)
        .bind(now - 7 * 86_400_000)
        .execute(&mut *retention)
        .await?;
        sqlx::query(
            "DELETE FROM tts_batches
             WHERE admission_state<>'admitting'
               AND NOT EXISTS(SELECT 1 FROM tts_jobs WHERE batch_id=tts_batches.id)",
        )
        .execute(&mut *retention)
        .await?;
        // A pause or resumed admission can extend the checkpoint past the
        // original key TTL. Settle and expire under the same writer lock.
        sqlx::query(
            "DELETE FROM idempotency_keys WHERE created_at_ms<? AND NOT EXISTS(
                SELECT 1 FROM tts_batches b WHERE b.owner_id=idempotency_keys.user_id
                  AND b.idempotency_key=idempotency_keys.key AND b.admission_state='admitting')",
        )
        .bind(now - 86_400_000)
        .execute(&mut *retention)
        .await?;
        retention.commit().await?;
        if shutdown.is_triggered() {
            return Ok(());
        }
        let report = self
            .files
            .drain_deletions_until(&self.pool, shutdown)
            .await?;
        // surface the drain report. A queue row is only acked
        // after its physical deletion succeeds, so `failed > 0` means some
        // rendition/sidecar files are still on disk; without this the pass
        // looked identical to a fully successful cleanup ("looks all clear").
        if report.failed > 0 {
            crate::worker_ops::log_raw(&format!(
                "file cleanup deferred: {} removed, {} failed and will retry",
                report.removed, report.failed
            ));
        }
        if shutdown.is_triggered() {
            return Ok(());
        }
        // A crash between durable rename and SQL commit leaves an unreferenced file.
        let Some(_guard) = self.files.deletion_guard()? else {
            return Ok(());
        };
        // The writer transaction excludes all chunk and rendition publishers while scanning.
        let Some(mut tx) = begin_immediate_cancellable(&self.pool, shutdown).await? else {
            return Ok(());
        };
        let paths:Vec<String>=sqlx::query_scalar("SELECT file_path FROM tts_job_chunks WHERE file_path IS NOT NULL UNION SELECT file_path FROM tts_auto_calls WHERE file_path IS NOT NULL UNION SELECT preview_path FROM tts_quality WHERE preview_path IS NOT NULL UNION SELECT rel_path FROM file_deletions UNION SELECT file_path FROM reference_voices UNION SELECT file_path FROM audio_renditions UNION SELECT file_path FROM tts_demo_clips WHERE file_path IS NOT NULL").fetch_all(&mut *tx).await?;
        let mut live: std::collections::HashSet<_> = paths.into_iter().collect();
        let renditions: Vec<String> = sqlx::query_scalar("SELECT file_path FROM audio_renditions")
            .fetch_all(&mut *tx)
            .await?;
        for path in renditions {
            for suffix in crate::audio::alignment::SUFFIXES {
                live.insert(format!("{path}{suffix}"));
            }
        }
        let root = self.files.resolve("audio")?;
        let mut publications = Vec::new();
        if root.exists() {
            self.reap_audio(&root, "audio", &live, &mut publications)?;
        }
        let root = self.files.resolve("demo")?;
        if root.exists() {
            self.reap_audio(&root, "demo", &live, &mut publications)?;
        }
        // Reuse the directory walk, inspecting bytes only for outstanding
        // publications. The writer and media guard fence force and backup.
        for path in publications {
            let row = sqlx::query("SELECT a.id,r.text,j.completed_generation,j.generation,j.status,j.artifacts_ready FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id JOIN rendition_alignments j ON j.rendition_id=a.id WHERE a.file_path=?")
                .bind(&path).fetch_optional(&mut *tx).await?;
            if let Some(row) = row {
                let id: &str = row.get("id");
                let generation: Option<i64> = row.get("completed_generation");
                match crate::audio::alignment::artifacts::cleanup_rollback_after(
                    &self.files,
                    &path,
                    generation.map(|g| (id, g)),
                ) {
                    Ok(false) => {}
                    Ok(true) | Err(_) => continue,
                }
                if row.get::<&str, _>("status") == "failed" {
                    let claim = crate::audio::alignment::Claim {
                        id: id.into(),
                        generation: row.get("generation"),
                        owner: String::new(),
                    };
                    match crate::audio::alignment::artifacts::cleanup_failed(
                        &self.files,
                        &path,
                        row.get("text"),
                        &claim,
                        generation,
                    ) {
                        Ok(Some(granularity)) => {
                            sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1,granularity=? WHERE rendition_id=?")
                                .bind(if granularity == crate::audio::audio_timings::Granularity::Word { "word" } else { "chunk" }).bind(id).execute(&mut *tx).await?;
                            continue;
                        }
                        Err(_) => continue,
                        Ok(None) => {}
                    }
                }
                match crate::audio::alignment::artifacts::cleanup_staging(
                    &self.files,
                    &path,
                    row.get("text"),
                ) {
                    Ok(Some(granularity)) => {
                        sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1,granularity=? WHERE rendition_id=?")
                            .bind(if granularity == crate::audio::audio_timings::Granularity::Word { "word" } else { "chunk" }).bind(id).execute(&mut *tx).await?;
                        continue;
                    }
                    Err(_) => continue,
                    Ok(None) => {}
                }
                let Some(generation) = generation.filter(|_| row.get::<bool, _>("artifacts_ready"))
                else {
                    continue;
                };
                let claim = crate::audio::alignment::Claim {
                    id: row.get("id"),
                    generation,
                    owner: String::new(),
                };
                if crate::audio::alignment::artifacts::load_completed(
                    &self.files,
                    &path,
                    row.get("text"),
                    &claim,
                )
                .is_ok()
                {
                    // A permissions failure stays eligible for the next pass;
                    // independent receipts and normal playback remain usable.
                    let _ = crate::audio::alignment::artifacts::discard(&self.files, &path);
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }
    fn reap_audio(
        &self,
        path: &std::path::Path,
        rel: &str,
        live: &std::collections::HashSet<String>,
        publications: &mut Vec<String>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(path)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let name = entry.file_name();
            let name = name.to_str().ok_or(WorkerOpError::InvalidAudioEntry)?;
            let child = format!("{rel}/{name}");
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if kind.is_dir() {
                if let Some(audio) = child.strip_suffix(".alignment-txn") {
                    if live.contains(audio) {
                        publications.push(audio.to_owned());
                        continue;
                    }
                    if owned_audio_path(audio) && !live.contains(audio) {
                        crate::audio::alignment::artifacts::delete_with_sync(
                            &self.files,
                            audio,
                            |parent| std::fs::File::open(parent)?.sync_all(),
                        )?;
                        continue;
                    }
                }
                self.reap_audio(&self.files.resolve(&child)?, &child, live, publications)?;
            } else if kind.is_file() && owned_audio_path(&child) && !live.contains(&child) {
                match std::fs::remove_file(self.files.resolve(&child)?) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
                std::fs::File::open(path)?.sync_all()?;
            }
        }
        Ok(())
    }
}
// Only reclaim this worker's two publication layouts, preserving unknown media.
fn owned_audio_path(path: &str) -> bool {
    let path = crate::audio::alignment::SUFFIXES
        .iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .unwrap_or(path);
    let parts: Vec<_> = path.split('/').collect();
    let canonical = |s: &str| uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s);
    if parts.len() == 3 && parts[0] == "demo" {
        return canonical(parts[1]) && parts[2].strip_suffix(".mp3").is_some_and(canonical);
    }
    if parts.len() != 4 || parts[0] != "audio" {
        return false;
    }
    let Some(stem) = parts[3].strip_suffix(".mp3") else {
        return false;
    };
    if parts[1] == "quality" {
        return canonical(parts[2]) && canonical(stem);
    }
    if parts[1] == "tmp-jobs" {
        canonical(parts[2]) && (canonical(stem) || stem.parse::<u64>().is_ok())
    } else {
        canonical(parts[1]) && canonical(parts[2]) && canonical(stem)
    }
}
