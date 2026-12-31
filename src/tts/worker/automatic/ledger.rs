//! 请求离开进程前先持久化。暂停时仍可接收已付费的结果，但失去租约、
//! 输入变化或授权撤回时不得接收。
use super::*;
use crate::tts::reading_ai::Connection;
use serde::de::DeserializeOwned;
use sqlx::SqliteConnection;

#[derive(Clone, Copy)]
pub(super) struct Call<'a> {
    pub task: Task<'a>,
    pub attempt: i64,
    pub kind: &'static str,
    pub fingerprint: &'a str,
}

pub(super) enum Claim<T> {
    Done(T, Option<String>),
    Send(Option<Box<Connection>>),
    Stt(Box<crate::stt::Config>),
}

impl Task<'_> {
    pub(super) async fn gate(&self, c: &mut SqliteConnection, settling: bool) -> Result<()> {
        let Some(job) = self.worker.owned(c, self.id).await? else {
            return Err(Stop::Lost.into());
        };
        // A pause may settle a paid check, a cancellation may not. While
        // the original is out, only its writer can release the provider slot.
        let control = job.get::<Option<&str>, _>("effective_control");
        let cancel = control == Some("cancel");
        let paused = control == Some("pause") || job.get::<bool, _>("user_paused");
        if (cancel || (!settling && paused))
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_job_chunks WHERE job_id=? AND sending=1)",
            )
            .bind(self.id)
            .fetch_one(&mut *c)
            .await?
        {
            return Err(Stop::Lost.into());
        }
        if (!settling || cancel) && !self.worker.boundary_in(c, self.id).await? {
            return Err(Stop::Lost.into());
        }
        if !automatic::authorized(c, self.id).await? {
            return Err(Stop::Revoked.into());
        }
        if let Some(bound) = self.binding {
            let voice = job
                .get::<Option<&str>, _>("reference_voice_id")
                .ok_or(Stop::Changed)?;
            let cached = Worker::read_binding(
                c,
                voice,
                job.get("provider_id"),
                &bound.hash,
                job.get("model_key"),
            )
            .await
            .map_err(|_| Stop::Revoked)?;
            if cached.as_ref() != Some(bound) {
                return Err(Stop::Revoked.into());
            }
        }
        Ok(())
    }
    pub(super) fn call<'a>(
        &'a self,
        attempt: i64,
        kind: &'static str,
        fingerprint: &'a str,
    ) -> Call<'a> {
        Call {
            task: *self,
            attempt,
            kind,
            fingerprint,
        }
    }
}

impl Call<'_> {
    pub(super) async fn claim<T: DeserializeOwned>(&self) -> Result<Claim<T>> {
        let task = self.task;
        let mut tx = task.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = task.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        let claim = self.reserve(&mut tx).await?;
        tx.commit().await?;
        Ok(claim)
    }

    // Reserve both local checks or neither. No detector waits on a writer
    // transaction, and a pause can still settle both in-flight results.
    pub(super) async fn paired(
        &self,
    ) -> Result<(
        Claim<decision::Transcript>,
        Claim<crate::tts::reading_ai::detection::ToneReport>,
    )> {
        let task = self.task;
        let mut tx = task.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = task.gate(&mut tx, false).await {
            tx.commit().await?;
            return Err(e);
        }
        // Eligibility was first evaluated before waiting for CPU capacity.
        // Recheck it in the same transaction that reserves both services.
        let quick: bool =
            sqlx::query_scalar("SELECT quick FROM tts_auto_jobs WHERE job_id=? AND checked=?")
                .bind(task.id)
                .bind(task.ordinal)
                .fetch_one(&mut *tx)
                .await?;
        if self.kind != "asr" || self.attempt >= 3 || (!quick && self.attempt != 0) {
            return Err(Stop::Changed.into());
        }
        if !task
            .worker
            .pipeline
            .eligible(&mut *tx, task.id, quick)
            .await?
        {
            return Err(Stop::SerialRequired.into());
        }
        let asr = self.reserve(&mut tx).await?;
        let tone = Call {
            kind: "tone",
            ..*self
        }
        .reserve(&mut tx)
        .await?;
        tx.commit().await?;
        Ok((asr, tone))
    }

    async fn reserve<T: DeserializeOwned>(&self, tx: &mut SqliteConnection) -> Result<Claim<T>> {
        let task = self.task;
        let existing:Option<(String,Option<String>,Option<String>)>=sqlx::query_as(
            "SELECT fingerprint,result,file_path FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND attempt=? AND kind=?")
            .bind(task.id).bind(task.ordinal).bind(self.attempt).bind(self.kind).fetch_optional(&mut *tx).await?;
        if let Some((hash, answer, path)) = existing {
            if hash != self.fingerprint {
                return Err(Stop::Changed.into());
            }
            let answer = answer.ok_or(Stop::Uncertain)?;
            return Ok(Claim::Done(serde_json::from_str(&answer)?, path));
        }
        let synthesis = matches!(self.kind, "synthesis" | "second");
        let (profile, listen_allowed, local_retry, quick): (String, bool, bool, bool) =
            sqlx::query_as(
                "SELECT profile_id,listen_allowed,?3>0 AND
                ((finish_mode IS 'local' AND checked=?2) OR EXISTS(
                    SELECT 1 FROM tts_finish_parts f WHERE f.job_id=?1 AND f.ordinal=?2
                    AND ?3>=f.first_try AND ?3<f.first_try+f.tries)),quick AND checked=?2
                FROM tts_auto_jobs WHERE job_id=?1",
            )
            .bind(task.id)
            .bind(task.ordinal)
            .bind(self.attempt)
            .fetch_one(&mut *tx)
            .await?;
        // Enforce the local-only grant at dispatch, independently of the
        // assessment path. A retake cannot inherit the original's consent.
        // A follow-up analysis requires a use_text grant in the atomic
        // reservation below. Audio can only go to the local detectors.
        let detector =
            matches!(self.kind, "asr" | "tone") || self.kind == "analysis" && self.attempt >= 3;
        if local_retry && (!(synthesis || detector) || profile != workflow::SITE) {
            return Err(Stop::Revoked.into());
        }
        if quick && (self.attempt > 1 || !matches!(self.kind, "synthesis" | "asr" | "tone")) {
            return Err(Stop::Revoked.into());
        }
        let connection = if synthesis {
            Claim::Send(None)
        } else if profile == workflow::SITE {
            let cfg = Site::load(tx).await.map_err(|_| Stop::Revoked)?.settings;
            let text = match self.kind {
                "reading" => cfg.segment.as_ref(),
                "annotation" => cfg.annotate.as_ref(),
                "analysis" => cfg.analyze.as_ref(),
                _ => None,
            };
            if let Some(target) = text {
                Claim::Send(Some(Box::new(
                    target.connection(tx).await.map_err(|_| Stop::Revoked)?,
                )))
            } else if self.kind == "asr" && cfg.transcribe {
                let config = crate::stt::Config::routed(tx, "automatic").await?;
                if (quick || local_retry || self.attempt >= 3) && config.official() {
                    return Err(Stop::Revoked.into());
                }
                if !crate::stt::transcribe_available(&config.view) {
                    return Err(Stop::Model.into());
                }
                Claim::Stt(Box::new(config))
            } else {
                let service = match self.kind {
                    "tone" if cfg.tones => "hanziflow",
                    "listen" | "ab" | "ba" if listen_allowed && cfg.listen != Listen::Off => {
                        "openai"
                    }
                    _ => return Err(Stop::Revoked.into()),
                };
                Claim::Send(Some(Box::new(
                    Connection::service(tx, service)
                        .await
                        .map_err(|_| Stop::Revoked)?,
                )))
            }
        } else {
            Claim::Send(Some(Box::new(
                Connection::load(tx, &profile)
                    .await
                    .map_err(|_| Stop::Revoked)?,
            )))
        };
        let n=sqlx::query("UPDATE tts_auto_jobs SET phase=CASE WHEN ?6>=3 AND ?1 IN ('synthesis','asr','tone','analysis')
          AND manual_part IS NULL THEN 'finishing' ELSE ?1 END,current_part=?2,extra_tts=extra_tts+?3
          WHERE job_id=?4 AND extra_tts+?3<=repair_limit*retake_enabled AND (checked=?5 OR (?5<0 AND ?1 IN ('reading','annotation') AND effective_plan IS NULL) OR (manual_part=?5 AND manual_attempt=?6)
          OR (?1 IN ('synthesis','asr','tone','analysis') AND retake_enabled AND manual_part IS NULL AND EXISTS(
              SELECT 1 FROM tts_finish_parts f WHERE f.job_id=?4 AND f.ordinal=?5
               AND (?1!='analysis' OR f.use_text)
               AND ?6>=f.first_try AND ?6<f.first_try+f.tries
               AND NOT EXISTS (SELECT 1 FROM tts_auto_calls d WHERE d.job_id=?4 AND d.ordinal=?5 AND d.kind='decision')))
          OR (?1 IN ('listen','ab','ba') AND EXISTS(
            SELECT 1 FROM tts_review_listens l WHERE l.job_id=?4 AND l.ordinal=?5 AND l.outcome='pending'
              AND l.workflow_version=profile_version AND l.last_attempt>=?6)))")
            .bind(self.kind).bind((task.ordinal>=0).then_some(task.ordinal+1)).bind(i64::from(synthesis && self.attempt<=2))
            .bind(task.id).bind(task.ordinal).bind(self.attempt).execute(&mut *tx).await?;
        if n.rows_affected() != 1 {
            return Err(Stop::Exhausted.into());
        }
        sqlx::query(
            "INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint) VALUES(?,?,?,?,?)",
        )
        .bind(task.id)
        .bind(task.ordinal)
        .bind(self.attempt)
        .bind(self.kind)
        .bind(self.fingerprint)
        .execute(&mut *tx)
        .await?;
        if task.worker.owned(tx, task.id).await?.is_none() {
            return Err(Stop::Lost.into());
        }
        Ok(connection)
    }
    pub(super) async fn save(
        &self,
        value: &impl Serialize,
        stage: Option<&crate::files::Stage>,
    ) -> Result<Option<String>> {
        let task = self.task;
        let mut tx = task.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Err(e) = task.gate(&mut tx, true).await {
            tx.commit().await?;
            return Err(e);
        }
        let path =
            stage.map(|_| format!("audio/tmp-jobs/{}/{}.mp3", task.id, uuid::Uuid::new_v4()));
        let n=sqlx::query("UPDATE tts_auto_calls SET result=?,file_path=?
            WHERE job_id=? AND ordinal=? AND attempt=? AND kind=? AND fingerprint=? AND result IS NULL")
            .bind(serde_json::to_string(value)?).bind(&path)
            .bind(task.id).bind(task.ordinal).bind(self.attempt).bind(self.kind).bind(self.fingerprint)
            .execute(&mut *tx).await?;
        if n.rows_affected() != 1 {
            return Err(Stop::Lost.into());
        }
        if let Some((stage, path)) = stage.zip(path.as_ref()) {
            task.worker.files.publish(stage, path)?;
        }
        let commit: Result<()> = async {
            if task.worker.owned(&mut tx, task.id).await?.is_none() {
                return Err(Stop::Lost.into());
            }
            tx.commit().await?;
            Ok(())
        }
        .await;
        if let Err(e) = commit {
            if let Some(path) = &path {
                let _ = std::fs::remove_file(task.worker.files.resolve(path)?);
            }
            return Err(e);
        }
        Ok(path)
    }

    pub(super) async fn run<T, F>(&self, dispatch: impl FnOnce(Connection) -> F) -> Result<T>
    where
        T: DeserializeOwned + Serialize,
        F: std::future::Future<Output = std::result::Result<T, crate::http::ApiError>>,
    {
        match self.claim().await? {
            Claim::Done(result, _) => Ok(result),
            Claim::Send(Some(connection)) => self.settle(dispatch(*connection).await).await,
            _ => Err(Stop::Revoked.into()),
        }
    }

    pub(super) async fn settle<T: Serialize>(
        &self,
        result: std::result::Result<T, crate::http::ApiError>,
    ) -> Result<T> {
        match result {
            Ok(value) => {
                self.save(&value, None).await?;
                Ok(value)
            }
            Err(e) => {
                let stop = match e.code() {
                    "WORKFLOW_CONNECT" => Stop::Connect,
                    "READING_AI_AUTH" | "READING_AI_REQUEST" => Stop::Model,
                    "READING_AI_LIMIT" => Stop::RateLimit,
                    "READING_AI_TIMEOUT" => Stop::Uncertain,
                    _ => Stop::Offline,
                };
                if matches!(stop, Stop::Connect) {
                    let mut tx = self.task.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
                    let gate = self.task.gate(&mut tx, true).await;
                    if gate.is_ok() {
                        sqlx::query("DELETE FROM tts_auto_calls WHERE job_id=? AND ordinal=? AND attempt=? AND kind=? AND result IS NULL")
                            .bind(self.task.id).bind(self.task.ordinal).bind(self.attempt).bind(self.kind).execute(&mut *tx).await?;
                    }
                    tx.commit().await?;
                    gate?;
                }
                Err(stop.into())
            }
        }
    }
}

pub(super) async fn remaining_sends(task: Task<'_>, attempt: i64) -> Result<i64> {
    // Include this attempt's already settled calls for deterministic resume
    // after a pause between the two halves of a split.
    Ok(sqlx::query_scalar(
        "SELECT min(repair_limit-extra_tts+(SELECT count(*) FROM tts_auto_calls
        WHERE job_id=?1 AND ordinal=?2 AND attempt=?3 AND kind IN ('synthesis','second')),
        CASE WHEN quick THEN 1 WHEN finish_mode IN ('local','text') THEN (SELECT max(0,2-count(*)) FROM tts_auto_calls
        WHERE job_id=?1 AND ordinal=?2 AND attempt<?3 AND kind IN ('synthesis','second')) ELSE 6 END)
        FROM tts_auto_jobs WHERE job_id=?1",
    )
    .bind(task.id)
    .bind(task.ordinal)
    .bind(attempt)
    .fetch_one(&task.worker.pool)
    .await?)
}
