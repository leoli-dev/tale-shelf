//! 两阶段任务领取：先在只读连接预选，仅在确认存在候选时进入短写事务按主键复核并抢占。
use super::{Result, Worker};
use crate::worker_ops::Shutdown;
use sqlx::{Acquire as _, SqliteConnection};
use std::time::Duration;

const MAX_CLAIM_ATTEMPTS: usize = 16;
const MAX_REORDER_RETRIES: usize = 2;
const IDLE_WAIT_MS: i64 = 2_000;
const MIN_DUE_WAIT_MS: i64 = 50;

macro_rules! shared_ctes {
    () => {
        "\
factory_slot_live AS MATERIALIZED (
    SELECT f.provider_id, a.job_id
    FROM tts_factory_attempts a
    JOIN tts_factory_jobs f ON f.job_id = a.job_id
    WHERE a.phase IN ('uncertain', 'resend', 'poll')
),
factory_slot_deletions AS MATERIALIZED (
    SELECT DISTINCT provider_id
    FROM tts_factory_deletions
    WHERE holds_slot != 0
),
running_slots AS MATERIALIZED (
    SELECT slot, count(*) AS cnt
    FROM tts_slots
    WHERE status = 'running'
    GROUP BY slot
),
running_factory_slots AS MATERIALIZED (
    SELECT r.provider_id, count(*) AS cnt
    FROM tts_jobs r
    LEFT JOIN tts_factory_attempts ra ON ra.job_id = r.id AND ra.current = 1
    WHERE r.status = 'running' AND coalesce(ra.phase, '') != 'ready'
    GROUP BY r.provider_id
)"
    };
}

macro_rules! job_joins {
    () => {
        "\
LEFT JOIN tts_quality q ON q.job_id = j.id
LEFT JOIN tts_providers p
  ON p.id = (CASE WHEN j.check_source IS NOT NULL AND q.generation = 0 THEN NULL ELSE j.provider_id END)
LEFT JOIN user_queue_state u ON u.user_id = j.owner_id
LEFT JOIN tts_factory_attempts fa ON fa.job_id = j.id AND fa.current = 1"
    };
}

// Full claim eligibility predicate evaluated at clock ?1 (unix epoch ms).
// The remote slot outlives an individual HTTP request (and a pause).
// A ready resource owns no GPU slot and awaits the publisher.
macro_rules! eligible_predicate {
    () => {
        "\
(q.job_id IS NULL OR NOT (coalesce(q.batch_hold, 0) != 0 OR q.inflight IS NOT NULL OR coalesce(j.error_code, '') = 'QUALITY_UNCERTAIN'))
AND (j.batch_id IS NULL OR NOT EXISTS(SELECT 1 FROM tts_batches b WHERE b.id = j.batch_id AND b.pending_control IN ('cancel', 'pause')))
AND ((p.enabled = 1 AND p.health_status IN ('ok', 'unknown'))
     OR (CASE WHEN j.check_source IS NOT NULL AND q.generation = 0 THEN NULL ELSE j.provider_id END) IS NULL)
AND (
    (
        coalesce(p.kind, '') != 'factory'
        AND (j.status = 'queued' OR (j.status = 'retry_wait' AND j.next_attempt_at_ms <= ?1))
        AND (j.kind = 'demo' OR coalesce(u.paused, 0) = 0)
        AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms <= ?1)
        AND coalesce((SELECT rs.cnt FROM running_slots rs
             WHERE rs.slot IS (CASE WHEN j.check_source IS NOT NULL AND q.generation = 0 THEN NULL ELSE j.provider_id END)), 0)
            < coalesce(p.max_concurrency, 1)
    )
    OR (
        p.kind = 'factory'
        AND (
            (
                fa.phase = 'ready' AND fa.failure_code IS NULL
                AND fa.resource_id IS NOT NULL AND fa.request_sha256 IS NOT NULL
                AND j.status IN ('queued', 'retry_wait') AND j.control IS NULL
                AND coalesce(u.paused, 0) = 0
                AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms <= ?1)
            )
            OR (
                -- Only work that may occupy a remote Factory slot is fenced by
                -- its outstanding cleanup. A ready local publication owns no GPU slot.
                NOT EXISTS(SELECT 1 FROM factory_slot_deletions d WHERE d.provider_id = p.id)
                AND fa.phase IN ('pending', 'uncertain', 'resend', 'poll')
                AND (
                    (j.status IN ('queued', 'retry_wait', 'paused')
                        AND EXISTS(SELECT 1 FROM factory_slot_live f WHERE f.job_id = j.id)
                        AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms <= ?1))
                    OR (j.status IN ('queued', 'retry_wait') AND coalesce(u.paused, 0) = 0
                        AND (j.next_attempt_at_ms IS NULL OR j.next_attempt_at_ms <= ?1))
                )
                AND NOT EXISTS(SELECT 1 FROM factory_slot_live f WHERE f.provider_id = p.id AND f.job_id != j.id)
                AND coalesce((SELECT rf.cnt FROM running_factory_slots rf WHERE rf.provider_id = p.id), 0)
                    < coalesce(p.max_concurrency, 1)
            )
        )
    )
)"
    };
}

macro_rules! candidate_rowids {
    () => {
        "\
candidate_rowids AS (
    SELECT rowid AS rid FROM tts_jobs WHERE status IN ('queued', 'retry_wait')
    UNION ALL
    SELECT DISTINCT j.rowid AS rid
    FROM factory_slot_live f
    CROSS JOIN tts_jobs j ON j.id = f.job_id
    WHERE j.status = 'paused'
)"
    };
}

pub(crate) const SELECT_CANDIDATE_SQL: &str = concat!(
    "WITH ",
    shared_ctes!(),
    ",\n\
running_by_owner AS MATERIALIZED (
    SELECT owner_id, count(*) AS cnt
    FROM tts_jobs
    WHERE status = 'running'
    GROUP BY owner_id
),\n",
    candidate_rowids!(),
    "\n\
SELECT j.id
FROM candidate_rowids c
CROSS JOIN tts_jobs j ON j.rowid = c.rid
",
    job_joins!(),
    "\nWHERE ",
    eligible_predicate!(),
    "\nORDER BY j.priority DESC,
    (CASE WHEN fa.phase = 'ready' AND fa.failure_code IS NULL
          AND fa.resource_id IS NOT NULL AND fa.request_sha256 IS NOT NULL
          THEN 1 ELSE 0 END),
    coalesce((SELECT ro.cnt FROM running_by_owner ro WHERE ro.owner_id = j.owner_id), 0),
    j.queue_rank, j.created_at_ms, j.id
LIMIT 1"
);

pub(crate) const RECHECK_CANDIDATE_SQL: &str = concat!(
    "WITH ",
    shared_ctes!(),
    "\nSELECT j.id
FROM tts_jobs j
",
    job_joins!(),
    "\nWHERE j.id = ?2
  AND j.status IN ('queued', 'retry_wait', 'paused')
  AND ",
    eligible_predicate!()
);

// 用窗口上界 ?1 复核资格，只有尚未到期且没有其他阻挡的任务才需要提前唤醒。
pub(in crate::tts) const NEXT_DUE_SQL: &str = concat!(
    "WITH ",
    shared_ctes!(),
    ",\n",
    candidate_rowids!(),
    "\nSELECT min(j.next_attempt_at_ms)
FROM candidate_rowids c
CROSS JOIN tts_jobs j ON j.rowid = c.rid
",
    job_joins!(),
    "\nWHERE j.next_attempt_at_ms > ?2 AND j.next_attempt_at_ms <= ?1
  AND ",
    eligible_predicate!()
);

const CLAIM_UPDATE_SQL: &str = "\
UPDATE tts_jobs
SET status = 'running',
    control = CASE WHEN status = 'paused' THEN 'pause' END,
    lease_owner = ?1,
    lease_expires_at_ms = ?2,
    started_at_ms = coalesce(started_at_ms, ?3),
    updated_at_ms = ?3
WHERE id = ?4 AND status IN ('queued', 'retry_wait', 'paused')";

enum Phase2Outcome {
    Claimed,
    Reorder,
    Retry,
    Shutdown,
}

async fn read_candidate(
    conn: &mut SqliteConnection,
    now: i64,
    horizon: i64,
) -> std::result::Result<(Option<String>, i64, Option<i64>), sqlx::Error> {
    let mut tx = conn.begin().await?;
    let candidate: Option<String> = sqlx::query_scalar(SELECT_CANDIDATE_SQL)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
    let (version, next_due) = if candidate.is_some() {
        let version: i64 = sqlx::query_scalar("PRAGMA data_version")
            .fetch_one(&mut *tx)
            .await?;
        (version, None)
    } else {
        let next_due: Option<i64> = sqlx::query_scalar(NEXT_DUE_SQL)
            .bind(horizon)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
        (0, next_due)
    };
    tx.rollback().await?;
    Ok((candidate, version, next_due))
}

async fn close_if_in_transaction(conn: sqlx::pool::PoolConnection<sqlx::Sqlite>) {
    if sqlx::Connection::is_in_transaction(&*conn) {
        let _ = conn.close().await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn verify_and_claim(
    conn: &mut SqliteConnection,
    worker_id: &str,
    candidate_id: &str,
    read_version: i64,
    allow_reorder: bool,
    shutdown: &Shutdown,
    #[cfg(test)] before_write_gate: Option<&std::sync::Arc<super::TestGate>>,
    #[cfg(test)] before_commit_gate: Option<&std::sync::Arc<super::TestGate>>,
) -> std::result::Result<Phase2Outcome, sqlx::Error> {
    if shutdown.is_triggered() {
        return Ok(Phase2Outcome::Shutdown);
    }
    let mut tx = tokio::select! {
        biased;
        _ = shutdown.cancelled() => return Ok(Phase2Outcome::Shutdown),
        res = sqlx::Transaction::<sqlx::Sqlite>::begin(
            &mut *conn,
            Some(std::borrow::Cow::Borrowed("BEGIN IMMEDIATE")),
        ) => res?,
    };
    if shutdown.is_triggered() {
        tx.rollback().await?;
        return Ok(Phase2Outcome::Shutdown);
    }
    let now = crate::auth::now_ms();
    let eligible: Option<String> = sqlx::query_scalar(RECHECK_CANDIDATE_SQL)
        .bind(now)
        .bind(candidate_id)
        .fetch_optional(&mut *tx)
        .await?;
    if eligible.is_none() {
        tx.rollback().await?;
        return Ok(Phase2Outcome::Retry);
    }
    if allow_reorder {
        let write_version: i64 = sqlx::query_scalar("PRAGMA data_version")
            .fetch_one(&mut *tx)
            .await?;
        if write_version != read_version {
            tx.rollback().await?;
            return Ok(Phase2Outcome::Reorder);
        }
    }
    #[cfg(test)]
    if let Some(gate) = before_write_gate {
        gate.pause_async().await;
    }
    if shutdown.is_triggered() {
        tx.rollback().await?;
        return Ok(Phase2Outcome::Shutdown);
    }
    // Keep pause intent through a read-only lease, including crash recovery.
    let updated = sqlx::query(CLAIM_UPDATE_SQL)
        .bind(worker_id)
        .bind(now + 60_000)
        .bind(now)
        .bind(candidate_id)
        .execute(&mut *tx)
        .await?;
    if updated.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(Phase2Outcome::Retry);
    }
    #[cfg(test)]
    if let Some(gate) = before_commit_gate {
        gate.pause_async().await;
    }
    if shutdown.is_triggered() {
        tx.rollback().await?;
        return Ok(Phase2Outcome::Shutdown);
    }
    tx.commit().await?;
    Ok(Phase2Outcome::Claimed)
}

impl Worker {
    pub async fn claim(&self) -> Result<Option<String>> {
        let (id, _) = self.claim_with_wait().await?;
        Ok(id)
    }

    pub(in crate::tts) async fn claim_with_wait(&self) -> Result<(Option<String>, Duration)> {
        self.claim_with_wait_until(&Shutdown::never()).await
    }

    pub(crate) async fn claim_with_wait_until(
        &self,
        shutdown: &Shutdown,
    ) -> Result<(Option<String>, Duration)> {
        self.claim_with_read_clock_until(crate::auth::now_ms, shutdown)
            .await
    }

    pub(in crate::tts) async fn claim_with_read_clock(
        &self,
        now_ms: impl FnMut() -> i64,
    ) -> Result<(Option<String>, Duration)> {
        self.claim_with_read_clock_until(now_ms, &Shutdown::never())
            .await
    }

    pub(in crate::tts) async fn claim_with_read_clock_until(
        &self,
        mut now_ms: impl FnMut() -> i64,
        shutdown: &Shutdown,
    ) -> Result<(Option<String>, Duration)> {
        if shutdown.is_triggered() {
            return Ok((None, Duration::ZERO));
        }
        let mut conn = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return Ok((None, Duration::ZERO)),
            res = self.pool.acquire() => res?,
        };
        let mut reorder_retries = 0usize;

        for _ in 0..MAX_CLAIM_ATTEMPTS {
            if shutdown.is_triggered() {
                close_if_in_transaction(conn).await;
                return Ok((None, Duration::ZERO));
            }
            let read_now = now_ms();
            let horizon = read_now.saturating_add(IDLE_WAIT_MS);
            let (candidate, read_version, next_due) = tokio::select! {
                biased;
                _ = shutdown.cancelled() => {
                    close_if_in_transaction(conn).await;
                    return Ok((None, Duration::ZERO));
                }
                res = read_candidate(&mut conn, read_now, horizon) => res?,
            };
            let Some(candidate_id) = candidate else {
                // 回滚后扣除读事务耗时。已到期也退让 50 ms，空闲时最多等 2 秒再检查跨进程写入。
                let remaining = next_due.unwrap_or(horizon).saturating_sub(now_ms());
                let wait_ms = remaining.clamp(MIN_DUE_WAIT_MS, IDLE_WAIT_MS);
                return Ok((None, Duration::from_millis(wait_ms as u64)));
            };

            #[cfg(test)]
            if let Some(gate) = &self.claim_gate {
                gate.pause_async().await;
            }
            if shutdown.is_triggered() {
                close_if_in_transaction(conn).await;
                return Ok((None, Duration::ZERO));
            }

            match verify_and_claim(
                &mut conn,
                &self.id,
                &candidate_id,
                read_version,
                reorder_retries < MAX_REORDER_RETRIES,
                shutdown,
                #[cfg(test)]
                self.claim_before_write_gate.as_ref(),
                #[cfg(test)]
                self.claim_before_commit_gate.as_ref(),
            )
            .await?
            {
                Phase2Outcome::Claimed => return Ok((Some(candidate_id), Duration::ZERO)),
                Phase2Outcome::Reorder => reorder_retries += 1,
                Phase2Outcome::Retry => {}
                Phase2Outcome::Shutdown => {
                    close_if_in_transaction(conn).await;
                    return Ok((None, Duration::ZERO));
                }
            }
        }

        // Bounded contention retries exhausted; yield briefly before trying again.
        Ok((None, Duration::from_millis(MIN_DUE_WAIT_MS as u64)))
    }
}
