use super::*;
use crate::tts::queue::{
    quality::{invalid_snapshot, invalidate},
    recovery::exhaust,
};
use sqlx::SqliteConnection;

impl Worker {
    // Recheck cached reference identity under the writer lock. A repair never
    // invokes lazy registration, even if the provider forgot the binding.
    pub(super) async fn repair_gate(
        &self,
        c: &mut SqliteConnection,
        j: &sqlx::sqlite::SqliteRow,
        generation: i64,
        binding: Option<&reference::Binding>,
    ) -> Result<bool> {
        let id: &str = j.get("id");
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=? AND generation=? AND
             state='pending' AND NOT exhausted)",
        )
        .bind(id)
        .bind(generation)
        .fetch_one(&mut *c)
        .await?
        {
            return Ok(false);
        }
        if let Some(reason) = invalid_snapshot(c, id).await? {
            invalidate(c, id, reason).await?;
            return Ok(false);
        }
        if let Some(ref_id) = j.get::<Option<&str>, _>("reference_voice_id") {
            let cached = Self::read_binding(
                c,
                ref_id,
                j.get("provider_id"),
                j.get::<Option<&str>, _>("reference_hash").unwrap_or(""),
                j.get("model_key"),
            )
            .await;
            if !matches!(cached,Ok(Some(ref current)) if Some(current)==binding) {
                invalidate(c, id, ("QUALITY_STALE", "参考音绑定已失效")).await?;
                return Ok(false);
            }
        }
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM manual_stt s JOIN tts_quality q ON
             q.stt_version=s.version WHERE q.job_id=? AND s.enabled AND s.generation_quality AND
             s.health_status!='auth_failed')",
        )
        .bind(id)
        .fetch_one(&mut *c)
        .await?
        {
            Self::uncertain(c, id).await?;
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) async fn uncertain(c: &mut SqliteConnection, id: &str) -> Result<()> {
        sqlx::query("UPDATE tts_jobs SET status='paused', control=NULL, lease_owner=NULL, lease_expires_at_ms=NULL,
             error_code='QUALITY_UNCERTAIN', error_message='请检查授权并确认修复费用', updated_at_ms=? WHERE
             id=?").bind(crate::auth::now_ms()).bind(id).execute(c).await?;
        Ok(())
    }

    pub(super) async fn reserve_repair(
        &self,
        j: &sqlx::sqlite::SqliteRow,
        generation: i64,
        ordinal: i64,
        binding: Option<&reference::Binding>,
    ) -> Result<Option<i64>> {
        let id: &str = j.get("id");
        if let Some(source) = j.get::<Option<&str>, _>("check_source") {
            let expected: Option<String> = sqlx::query_scalar(
                "SELECT source_digest FROM tts_quality WHERE job_id=? AND generation=?",
            )
            .bind(id)
            .bind(generation)
            .fetch_optional(&self.pool)
            .await?;
            if !matches!(self.source_copy(source).await,Ok((_,ref actual)) if Some(actual)==expected.as_ref())
            {
                self.fail_source(id).await?;
                return Ok(None);
            }
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !self.boundary_in(&mut tx, id).await?
            || !self.repair_gate(&mut tx, j, generation, binding).await?
        {
            tx.commit().await?;
            return Ok(None);
        }
        let q = sqlx::query(
            "SELECT extra_tts, inflight, (SELECT count(*) FROM tts_job_chunks WHERE job_id=?1 AND
             status='pending') AS remaining, (SELECT min(ordinal) FROM tts_job_chunks WHERE
             job_id=?1 AND status='pending') AS first FROM tts_quality WHERE job_id=?1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let sent: i64 = q.get("extra_tts");
        if q.get::<Option<i64>, _>("first") != Some(ordinal) {
            return Ok(None);
        }
        if q.get::<Option<i64>, _>("inflight").is_some() {
            Self::uncertain(&mut tx, id).await?;
        } else if sent + q.get::<i64, _>("remaining") > 6 {
            exhaust(&mut tx, id).await?;
        } else {
            sqlx::query(
                "INSERT INTO tts_quality_sends(job_id,generation,request,ordinal) VALUES(?,?,?,?)",
            )
            .bind(id)
            .bind(generation)
            .bind(sent + 1)
            .bind(ordinal)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE tts_quality SET extra_tts=extra_tts+1,inflight=extra_tts+1 WHERE job_id=?",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(Some(sent + 1));
        }
        tx.commit().await?;
        Ok(None)
    }

    pub(super) async fn settle(
        c: &mut SqliteConnection,
        id: &str,
        generation: i64,
        request: i64,
        outcome: &str,
    ) -> Result<()> {
        let n = sqlx::query(
            "UPDATE tts_quality SET inflight=NULL WHERE job_id=? AND generation=? AND inflight=?",
        )
        .bind(id)
        .bind(generation)
        .bind(request)
        .execute(&mut *c)
        .await?
        .rows_affected();
        if n != 1 {
            return Err("lost repair reservation".into());
        }
        sqlx::query("UPDATE tts_quality_sends SET outcome=? WHERE job_id=? AND request=?")
            .bind(outcome)
            .bind(id)
            .bind(request)
            .execute(c)
            .await?;
        Ok(())
    }
}
