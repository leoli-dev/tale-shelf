use super::*;
use sqlx::sqlite::SqliteRow;

impl Worker {
    // Only completed and currently dispatched ordinals are observable. New
    // children can queue at the tail. Swap the next source range into its
    // final position before reserving a send, without rewriting the suffix.
    pub(super) async fn next_qwen(&self, id: &str) -> Result<Option<SqliteRow>> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Err("lost chunk lease".into());
        };
        let next:Option<i64>=sqlx::query_scalar("SELECT ordinal FROM tts_job_chunks WHERE job_id=? AND status='pending' ORDER BY start_char LIMIT 1").bind(id).fetch_optional(&mut *tx).await?;
        let Some(next) = next else { return Ok(None) };
        let expected: i64 = job.get("chunks_done");
        if next != expected {
            let scratch: i64 = job.get("chunks_total");
            for (from, to) in [(expected, scratch), (next, expected), (scratch, next)] {
                if sqlx::query("UPDATE tts_job_chunks SET ordinal=? WHERE job_id=? AND ordinal=? AND status='pending' AND sending=0").bind(to).bind(id).bind(from).execute(&mut *tx).await?.rows_affected()!=1 {
                    return Err("invalid pending order".into())
                }
            }
        }
        let row = sqlx::query(
            "SELECT * FROM tts_job_chunks WHERE job_id=? AND ordinal=? AND status='pending'",
        )
        .bind(id)
        .bind(expected)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(row))
    }

    /// 仅替换 Qwen 尚待处理的区间。初始安全上限也适用于旧版进程保存的超长待处理片段。
    /// 达到生成上限时，每个已限制长度的片段最多再细分一次，租约更换不重置此限制。
    pub(super) async fn subdivide_qwen(
        &self,
        chunk: &SqliteRow,
        spans: &[(usize, usize)],
        after_limit: bool,
    ) -> Result<bool> {
        let id: &str = chunk.get("job_id");
        let ordinal: i64 = chunk.get("ordinal");
        let start: i64 = chunk.get("start_char");
        let end: i64 = chunk.get("end_char");
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(job) = self.owned(&mut tx, id).await? else {
            return Ok(false);
        };
        let total: i64 = job.get("chunks_total");
        let extra = spans.len() as i64 - 1;
        // v1 reserves one send for each child and counts the failed parent.
        if extra < 1 || total.checked_add(extra).is_none() {
            return Ok(false);
        }
        let changed = sqlx::query(
            "UPDATE tts_job_chunks SET end_char=?,qwen_split=?,planner_sends=0,sending=0
            WHERE job_id=? AND ordinal=? AND status='pending' AND start_char=? AND end_char=?
            AND qwen_split=0 AND planner_sends<=1",
        )
        .bind(start + spans[0].1 as i64)
        .bind(after_limit)
        .bind(id)
        .bind(ordinal)
        .bind(start)
        .bind(end)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Ok(false);
        }
        let planned = job.get::<Option<&str>, _>("planner_json").is_some();
        if !planned {
            // SQLite checks the composite primary key row by row. Move the
            // suffix beyond the old and new ordinal ranges before shifting back.
            let scratch = total + extra;
            sqlx::query("UPDATE tts_job_chunks SET ordinal=ordinal+? WHERE job_id=? AND ordinal>?")
                .bind(scratch)
                .bind(id)
                .bind(ordinal)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE tts_job_chunks SET ordinal=ordinal-? WHERE job_id=? AND ordinal>=?",
            )
            .bind(total)
            .bind(id)
            .bind(scratch)
            .execute(&mut *tx)
            .await?;
        }
        // The insert trigger records new quality segments. Shorten the
        // existing first one in the same transaction to avoid overlapping it.
        sqlx::query("UPDATE tts_quality_segments SET end_char=? WHERE job_id=? AND start_char=?")
            .bind(start + spans[0].1 as i64)
            .bind(id)
            .bind(start)
            .execute(&mut *tx)
            .await?;
        for (i, &(a, b)) in spans.iter().enumerate().skip(1) {
            sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,qwen_split) VALUES(?,?,?,?,'pending',?)")
                .bind(id).bind(if planned {total+i as i64-1}else{ordinal+i as i64}).bind(start+a as i64).bind(start+b as i64)
                .bind(after_limit).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE tts_jobs SET chunks_total=chunks_total+?,updated_at_ms=? WHERE id=?")
            .bind(extra)
            .bind(crate::auth::now_ms())
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if self.owned(&mut tx, id).await?.is_none() {
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }
}
