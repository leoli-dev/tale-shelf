//! 按需在共用克隆来源上缓存和注册账号私有声音。
//! 绑定键为 `(reference_voice_id, provider_id, content_hash)`，
//! 其中 `content_hash = sha256(file_sha256 || ":" || language || ":" || transcript)`。
//! 替换录音、语言或逐字稿后会注册新配置。进程内按键加锁，串行处理并发首次使用。
//! 跨进程依靠数据库唯一约束和冲突后重读保证幂等。
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;

// The worker module aliases `Result` to a boxed-error result for lease plumbing;
// reference sync reports adapter errors so `execute` can fail the job properly.
type RefResult<T> = std::result::Result<T, AdapterError>;

/// 进程内按绑定串行注册。即使两个工作槽分别处理共用同一声音的不同任务，也只上传一次。
/// 每个注册槽包含对应键的互斥锁和仍持有该槽的等待者计数。最后一个持有者离开时移除条目，
/// 避免长期运行时映射持续增长。
type RegistrationLock = (Arc<tokio::sync::Mutex<()>>, u32);

static REGISTRATION_LOCKS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<String, RegistrationLock>>,
> = std::sync::LazyLock::new(Default::default);

/// 持有一个注册槽。没有等待者时移除映射条目。
struct RegistrationSlot {
    key: String,
}
impl RegistrationSlot {
    async fn acquire(key: String) -> RefResult<(Self, tokio::sync::OwnedMutexGuard<()>)> {
        let lock = {
            let mut locks = REGISTRATION_LOCKS
                .lock()
                .map_err(|_| AdapterError::Unavailable(String::new()))?;
            let (mutex, count) = locks.entry(key.clone()).or_insert_with(Default::default);
            *count += 1;
            mutex.clone()
        };
        let slot = Self { key };
        let guard = lock.lock_owned().await;

        Ok((slot, guard))
    }
}
impl Drop for RegistrationSlot {
    fn drop(&mut self) {
        if let Ok(mut locks) = REGISTRATION_LOCKS.lock() {
            if let Some((_, count)) = locks.get_mut(&self.key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    locks.remove(&self.key);
                }
            }
        }
    }
}

/// 根据规范化录音的字节、语言和逐字稿计算绑定指纹。除生成确定性的远端名称外，
/// 不记录或公开指纹。
pub(crate) fn content_hash(file_sha256: &str, language: &str, transcript: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{file_sha256}:{language}:{transcript}"))
    )
}

/// 后台任务读取到的当前任务所用参考声音。
struct ReferenceSource {
    file_path: String,
    language: String,
    transcript: String,
    duration_ms: i64,
    hash: String,
}

/// 实际发送到合成服务的注册标识。服务商重置后，新的注册甚至可能沿用同一远端标识。
#[derive(Clone, PartialEq)]
pub(in crate::tts) struct Binding {
    pub(super) id: String,
    pub(super) hash: String,
    pub(super) remote: String,
}

fn unavailable(_: sqlx::Error) -> AdapterError {
    AdapterError::Unavailable(String::new())
}

impl Worker {
    async fn reference_source(
        conn: &mut sqlx::SqliteConnection,
        reference_voice_id: &str,
        owner: &str,
    ) -> RefResult<Option<ReferenceSource>> {
        let row = sqlx::query(
            "SELECT file_path,language,transcript,duration_ms,file_sha256 FROM reference_voices WHERE id=? AND owner_id=?",
        )
        .bind(reference_voice_id)
        .bind(owner)
        .fetch_optional(conn)
        .await
        .map_err(|_| AdapterError::Unavailable(String::new()))?;
        Ok(row.map(|r| ReferenceSource {
            file_path: r.get("file_path"),
            language: r.get("language"),
            transcript: r.get("transcript"),
            duration_ms: r.get("duration_ms"),
            hash: content_hash(r.get("file_sha256"), r.get("language"), r.get("transcript")),
        }))
    }
    pub(in crate::tts) async fn read_binding(
        conn: &mut sqlx::SqliteConnection,
        reference_voice_id: &str,
        provider_id: &str,
        hash: &str,
        model: &str,
    ) -> RefResult<Option<Binding>> {
        let cached =
            sqlx::query("SELECT id,remote_voice_id,engines_json FROM reference_voice_bindings WHERE reference_voice_id=? AND provider_id=? AND content_hash=?")
                .bind(reference_voice_id)
                .bind(provider_id)
                .bind(hash)
                .fetch_optional(conn)
                .await
                .map_err(|_| AdapterError::Unavailable(String::new()))?;
        let Some(row) = cached else { return Ok(None) };
        if let Some(engines) = row.get::<Option<&str>, _>("engines_json") {
            let engines: Vec<String> = serde_json::from_str(engines)
                .map_err(|_| AdapterError::BadResponse(String::new()))?;
            adapters::voicestudio::validate_engines(model, &engines)
                .map_err(|s| AdapterError::InvalidRequest(s.into()))?;
        }
        Ok(Some(Binding {
            id: row.get("id"),
            hash: hash.to_owned(),
            remote: row.get("remote_voice_id"),
        }))
    }
    pub(super) async fn current_binding(
        conn: &mut sqlx::SqliteConnection,
        job: &sqlx::sqlite::SqliteRow,
        binding: Option<&Binding>,
    ) -> bool {
        let Some(bound) = binding else { return true };
        let Some(voice) = job.get::<Option<&str>, _>("reference_voice_id") else {
            return false;
        };
        crate::tts::queue::cloning::job_allowed(conn, job, Some(&bound.hash))
            .await
            .is_ok()
            && Self::read_binding(
                conn,
                voice,
                job.get("provider_id"),
                &bound.hash,
                job.get("model_key"),
            )
            .await
            .is_ok_and(|cached| cached.as_ref() == Some(bound))
    }
    /// 返回此声音在指定来源的远端标识。缓存未命中时只注册一次。此处按来源策略再次检查时长，
    /// 防止入队后的修改把不符合条件的样本送往远端。
    pub(in crate::tts) async fn ensure_reference_binding(
        &self,
        job: &sqlx::sqlite::SqliteRow,
        adapter: &Adapter,
        ctx: &ProviderCtx<'_>,
        reference_voice_id: &str,
        failed: Option<&Binding>,
        planner_source: Option<&sqlx::sqlite::SqliteRow>,
    ) -> RefResult<Binding> {
        let provider_id: &str = job.get("provider_id");
        let owner = job.get("owner_id");
        let model = job.get("model_key");
        let mut source = Self::reference_source(
            &mut *self.pool.acquire().await.map_err(unavailable)?,
            reference_voice_id,
            owner,
        )
        .await?
        .ok_or_else(|| AdapterError::InvalidRequest(String::new()))?;
        let (source, _slot, _guard) = loop {
            let key = format!("{reference_voice_id}:{provider_id}:{}", source.hash);
            let (slot, guard) = RegistrationSlot::acquire(key).await?;
            // The owner or fingerprint could have changed while waiting. Never
            // invalidate a row using a fingerprint inferred from the latest edit.
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(unavailable)?;
            // Authorization may change while waiting for another registration.
            crate::tts::queue::cloning::job_allowed(&mut tx, job, None)
                .await
                .map_err(crate::tts::queue::cloning::worker_error)?;
            let current = Self::reference_source(&mut tx, reference_voice_id, owner)
                .await?
                .ok_or_else(|| AdapterError::InvalidRequest(String::new()))?;
            if current.hash != source.hash {
                source = current;
                continue;
            }
            let source = current;
            if adapter.info().kind == ProviderKind::VoiceStudio {
                adapters::voicestudio::validate_reference(model, &source.transcript, None)
                    .map_err(|s| AdapterError::InvalidRequest(s.into()))?;
            }
            let Some((min, max)) = adapter.info().reference_voice_policy.duration_window() else {
                return Err(AdapterError::InvalidRequest(String::new()));
            };
            let duration = source.duration_ms.max(0) as u64;
            if duration < min || duration > max {
                return Err(AdapterError::InvalidRequest(String::new()));
            }

            if let Some(binding) = Self::read_binding(
                &mut tx,
                reference_voice_id,
                provider_id,
                &source.hash,
                model,
            )
            .await?
            {
                if failed == Some(&binding) {
                    sqlx::query("DELETE FROM reference_voice_bindings
                            WHERE id=? AND reference_voice_id=? AND provider_id=? AND content_hash=? AND remote_voice_id=?")
                            .bind(&binding.id)
                            .bind(reference_voice_id)
                            .bind(provider_id)
                            .bind(&binding.hash)
                            .bind(&binding.remote)
                            .execute(&mut *tx)
                            .await.map_err(unavailable)?;
                } else {
                    sqlx::query("UPDATE reference_voice_bindings SET last_used_at_ms=? WHERE id=?")
                        .bind(crate::auth::now_ms())
                        .bind(&binding.id)
                        .execute(&mut *tx)
                        .await
                        .map_err(unavailable)?;
                    tx.commit().await.map_err(unavailable)?;
                    return Ok(binding);
                }
            }
            tx.commit().await.map_err(unavailable)?;
            break (source, slot, guard);
        };
        let path = self
            .files
            .resolve(&source.file_path)
            .map_err(|_| AdapterError::Unavailable(String::new()))?;
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|_| AdapterError::Unavailable(String::new()))?;
        // The upload pipeline caps normalized references at 32 MB; a larger
        // file means something unexpected, and reading it first would spend
        // the memory before the provider limit could reject it.
        if meta.len() > 32_000_000 {
            return Err(AdapterError::BadResponse(String::new()));
        }
        let audio = tokio::fs::read(&path)
            .await
            .map_err(|_| AdapterError::Unavailable(String::new()))?;
        let payload = ReferenceVoicePayload {
            audio: &audio,
            language: &source.language,
            transcript: &source.transcript,
            duration_ms: source.duration_ms as u64,
            content_hash: &source.hash,
        };
        if let Some(provider) = planner_source {
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(unavailable)?;
            let id = job.get("id");
            if !self
                .boundary_in(&mut tx, id)
                .await
                .map_err(|_| AdapterError::Unavailable(String::new()))?
                || !self
                    .planner_allowed(&mut tx, id)
                    .await
                    .map_err(|_| AdapterError::Unavailable(String::new()))?
                || (sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=?)",
                )
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(unavailable)?
                    && !crate::tts::reading_ai::automatic::authorized(&mut tx, id)
                        .await
                        .map_err(unavailable)?)
                || !Self::same_planner_source(&mut tx, provider)
                    .await
                    .map_err(|_| AdapterError::Unavailable(String::new()))?
            {
                tx.commit().await.map_err(unavailable)?;
                return Err(AdapterError::InvalidRequest(String::new()));
            }
            tx.commit().await.map_err(unavailable)?;
        } else if !self
            .boundary(job.get("id"))
            .await
            .map_err(|_| AdapterError::Unavailable(String::new()))?
        {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
        let binding = adapter.ensure_reference_voice(ctx, &payload).await?;
        if binding.remote_voice_id.is_empty() || binding.remote_voice_id.chars().count() > 200 {
            return Err(AdapterError::BadResponse(String::new()));
        }
        if adapter.info().kind == ProviderKind::VoiceStudio {
            // Commit the exclusion before trying to bind. The reference can
            // disappear during the POST, or another process can win the binding.
            // Finish recording an observed ID even if the job loses its lease.
            let pool = self.pool.clone();
            let provider = provider_id.to_owned();
            let remote = binding.remote_voice_id.trim().to_owned();
            tokio::spawn(async move {
                // A deleted provider has already relinquished its catalog.
                sqlx::query(
                    "INSERT INTO tts_private_voice_ids(provider_id,remote_voice_id)
                    SELECT id,? FROM tts_providers WHERE id=? AND kind='voicestudio'
                    ON CONFLICT DO NOTHING",
                )
                .bind(remote)
                .bind(provider)
                .execute(&pool)
                .await
            })
            .await
            .map_err(|_| AdapterError::Unavailable(String::new()))?
            .map_err(unavailable)?;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let now = crate::auth::now_ms();
        sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,remote_file_id,engines_json,created_at_ms,last_used_at_ms) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(reference_voice_id,provider_id,content_hash) DO NOTHING")
            .bind(&id)
            .bind(reference_voice_id)
            .bind(provider_id)
            .bind(&source.hash)
            .bind(&binding.remote_voice_id)
            .bind(binding.remote_file_id.as_deref())
            .bind(binding.engines.map(|v| serde_json::json!(v).to_string()))
            .bind(now)
            .bind(now)
            .execute(&self.pool)
            .await
            .map_err(|_| AdapterError::Unavailable(String::new()))?;
        // Read the winning row. An insert here has already set its last-used
        // time, and a competing binding already has its own timestamp.
        Self::read_binding(
            &mut *self.pool.acquire().await.map_err(unavailable)?,
            reference_voice_id,
            provider_id,
            &source.hash,
            model,
        )
        .await?
        .ok_or(AdapterError::BadResponse(String::new()))
    }
}
