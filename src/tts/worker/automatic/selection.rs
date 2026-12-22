//! 对所有可用录音做一次比较。请求只含文字和检测摘要，不包含听审音频。
//! 超时或失去租约后即使模型未选出结果，也不重复发送。
use super::*;
use crate::tts::reading_ai::detection;
use existing::Held;

fn opinion(t: &Held, column: &str) -> Result<Option<Value>> {
    let v = t
        .row
        .get::<Option<&str>, _>(column)
        .map(serde_json::from_str::<listening::Finding>)
        .transpose()?;
    Ok(v.map(|f| json!({"fault":f.fault,"confidence":f.confidence})))
}

impl Task<'_> {
    pub(super) async fn uses_text(self) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tts_auto_jobs a WHERE a.job_id=?1
            AND ((a.finish_mode='text' AND a.checked=?2) OR EXISTS(SELECT 1 FROM tts_finish_parts f
             WHERE f.job_id=?1 AND f.ordinal=?2 AND f.use_text)))",
        )
        .bind(self.id)
        .bind(self.ordinal)
        .fetch_one(&self.worker.pool)
        .await?)
    }

    pub(super) async fn choose_text<'a>(
        self,
        passage: &str,
        takes: &[&'a Held],
    ) -> Result<Option<&'a Held>> {
        let mut versions = Vec::with_capacity(takes.len());
        for (i, t) in takes.iter().enumerate() {
            let info: Value = serde_json::from_str(t.row.get("result"))?;
            let difference = t
                .row
                .get::<Option<&str>, _>("asr")
                .map(serde_json::from_str::<decision::Transcript>)
                .transpose()?
                .and_then(decision::Transcript::counts);
            versions.push(json!({
                "version":i+1, "transcript":t.evidence["transcript"],"difference":difference,"tones":t.evidence["tones"],
                "signal":t.clip.metrics(),"analysis":opinion(t,"analysis")?,
                "prior_listening":opinion(t,"opinion")?, "issue":info["issue"],
                "reading_method":info["reading_method"],"split":info["split"]
            }));
        }
        let data = json!({"passage":passage,"versions":versions});
        let ids = takes
            .iter()
            .map(|t| (t.attempt, &t.clip.hash))
            .collect::<Vec<_>>();
        let hash = digest(serde_json::to_vec(&(&ids, &data))?);
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        let state:Option<(Option<String>,Option<i64>)>=sqlx::query_as(
            "SELECT comparison_hash,winner FROM tts_finish_parts WHERE job_id=? AND ordinal=? AND use_text")
            .bind(self.id).bind(self.ordinal).fetch_optional(&mut *tx).await?;
        if let (Some(prior), winner) = state.ok_or(Stop::Revoked)? {
            if prior != hash {
                return Err(Stop::Changed.into());
            }
            return Ok(takes.iter().copied().find(|t| Some(t.attempt) == winner));
        }
        let site = Site::load(&mut tx).await.map_err(|_| Stop::Revoked)?;
        let conn = site
            .judge()
            .ok_or(Stop::Revoked)?
            .connection(&mut tx)
            .await
            .map_err(|_| Stop::Revoked)?;
        let updated = sqlx::query(
            "UPDATE tts_finish_parts SET comparison_hash=?
            WHERE job_id=? AND ordinal=? AND use_text AND comparison_hash IS NULL",
        )
        .bind(&hash)
        .bind(self.id)
        .bind(self.ordinal)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(Stop::Lost.into());
        }
        tx.commit().await?;
        let Ok(index) = detection::choose(conn, data, takes.len()).await else {
            // The owner approved completion. An unavailable or inconclusive
            // text service falls back to the same local ranking, never Astra.
            return Ok(None);
        };
        let picked = *takes.get(index).ok_or(Stop::Changed)?;
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = self.gate(&mut tx, true).await {
            tx.commit().await?;
            return Err(e);
        }
        let updated = sqlx::query(
            "UPDATE tts_finish_parts SET winner=?
            WHERE job_id=? AND ordinal=? AND use_text AND comparison_hash=? AND winner IS NULL",
        )
        .bind(picked.attempt)
        .bind(self.id)
        .bind(self.ordinal)
        .bind(hash)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(Stop::Lost.into());
        }
        tx.commit().await?;
        Ok(Some(picked))
    }
}
