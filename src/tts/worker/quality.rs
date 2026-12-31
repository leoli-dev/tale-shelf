//! 已预留的窗口不会自动重发。即使没有收到响应，后台任务在预留后中断也可能已经产生费用。
use super::*;
use crate::{
    audio::{
        align::quality::{inspect_window, Outcome, Progress},
        merge::Cancellation,
        speech::SpeechTimestamper,
        speech_text,
    },
    files::Stage,
    stt::{self, openai, Config, OpenAiCompatibleTimestamper},
    tts::queue::quality::{invalid_snapshot, invalidate},
};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use std::os::unix::fs::MetadataExt;

type Stamp = (u64, u64, i64, i64);
pub(crate) struct Reservation {
    worker: Worker,
    job: String,
    digest: String,
    version: i64,
    request: i64,
    window: i64,
    windows: i64,
    duration_ms: i64,
    generation: i64,
    file: std::path::PathBuf,
    stamp: Stamp,
}

impl Reservation {
    // The HTTP client calls this after DNS, secret and header preparation.
    // The compare-and-set must commit before any potentially billable send.
    pub(crate) async fn reserve(&self) -> stt::Result<()> {
        self.try_reserve().await.map_err(|_| "stt revoked")
    }
    async fn try_reserve(&self) -> Result<()> {
        let mut tx = self.worker.pool.begin_with("BEGIN IMMEDIATE").await?;
        if stamp(&self.file)? != self.stamp
            || !self
                .worker
                .can_send(&mut tx, &self.job, self.version)
                .await?
        {
            return Err("stt revoked".into());
        }
        if self.generation > 0
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=? AND generation=? AND
             state='pending' AND requests=? AND extra_stt+?>original_windows*3)",
            )
            .bind(&self.job)
            .bind(self.generation)
            .bind(self.request - 1)
            .bind(self.windows - self.window)
            .fetch_one(&mut *tx)
            .await?
        {
            crate::tts::queue::recovery::exhaust(&mut tx, &self.job).await?;
            tx.commit().await?;
            return Err("stt revoked".into());
        }
        let n=sqlx::query("UPDATE tts_quality SET state='reserved',requests=requests+1,digest=?,extra_stt=extra_stt+(generation>0),original_windows=coalesce(original_windows,?),candidate_ms=?
            WHERE job_id=? AND state='pending' AND stt_version=? AND (digest IS NULL OR digest=?) AND windows_done=? AND requests=? AND generation=?")
            .bind(&self.digest).bind(self.windows).bind(self.duration_ms).bind(&self.job).bind(self.version).bind(&self.digest).bind(self.window).bind(self.request-1).bind(self.generation)
            .execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err("stt revoked".into());
        }
        tx.commit().await?;
        Ok(())
    }
}

pub(super) struct Candidate {
    generation: i64,
    digest: String,
    version: i64,
    stamp: Stamp,
    reason: &'static str,
}
fn stamp(path: &std::path::Path) -> std::io::Result<Stamp> {
    let m = path.symlink_metadata()?;
    Ok((m.ino(), m.len(), m.ctime(), m.ctime_nsec()))
}
struct Stop(Cancellation);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

// Quality processes one overlapping upload and one response at a time.
// Integer millisecond coordinates avoid drift across very long recordings.
fn quality_windows(
    ms: u64,
    seconds: u64,
) -> Result<impl ExactSizeIterator<Item = (f64, f64, f64, f64)>> {
    if ms == 0 || !(10..=300).contains(&seconds) {
        return Err("invalid audio window".into());
    }
    let max = seconds * 1000;
    let step = if ms <= max { ms } else { max - 400 };
    let n = usize::try_from(ms.div_ceil(step))?;
    Ok((0..n).map(move |i| {
        let lo = (i as u64) * step;
        let hi = lo.saturating_add(step).min(ms);
        (
            lo.saturating_sub(200) as f64 / 1000.,
            hi.saturating_add(200).min(ms) as f64 / 1000.,
            lo as f64 / 1000.,
            hi as f64 / 1000.,
        )
    }))
}

#[test]
fn streaming_quality_crosses_six_hours_and_three_thousand_windows() {
    let mut w = quality_windows(40_000_000, 10).unwrap();
    assert!(w.len() > 3000);
    assert_eq!(w.next().unwrap(), (0., 9.8, 0., 9.6));
    assert_eq!(w.last().unwrap().3, 40000.);
}

impl Worker {
    async fn can_send(&self, c: &mut SqliteConnection, id: &str, version: i64) -> Result<bool> {
        self.quality_granted(c, id, version, false).await
    }
    // A pause gates the next request. Finish an outstanding reservation
    // while consent and the lease remain live, including the final window.
    async fn quality_granted(
        &self,
        c: &mut SqliteConnection,
        id: &str,
        version: i64,
        settling: bool,
    ) -> Result<bool> {
        let Some(j) = self.owned(c, id).await? else {
            return Ok(false);
        };
        let control = j.get::<Option<&str>, _>("effective_control");
        if control == Some("cancel")
            || (!settling && (control.is_some() || j.get::<bool, _>("user_paused")))
            || invalid_snapshot(c, id).await?.is_some()
        {
            return Ok(false);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM manual_stt WHERE singleton=1 AND generation_quality=1 AND enabled=1 AND version=? AND health_status!='auth_failed')")
            .bind(version).fetch_one(c).await?)
    }

    pub(super) async fn check_quality(
        &self,
        id: &str,
        stage: &Stage,
        duration: u64,
    ) -> Result<Option<Candidate>> {
        let Some(row)=sqlx::query("SELECT q.*,r.text,j.options_json,j.planner_json,
            coalesce((SELECT coalesce(v.language_override,v.language) FROM tts_voices v WHERE v.provider_id=j.provider_id AND v.voice_key=j.voice_key
            AND v.model_key IN ('',j.model_key) ORDER BY v.model_key DESC LIMIT 1),'') AS language FROM tts_quality q JOIN tts_jobs j ON j.id=q.job_id JOIN section_revisions r ON r.id=j.section_revision_id WHERE job_id=?")
            .bind(id).fetch_optional(&self.pool).await? else{return Ok(None)};
        let path = stage.path.clone();
        let before = stamp(&stage.path)?;
        let digest = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            let mut h = Sha256::new();
            std::io::copy(&mut std::fs::File::open(path)?, &mut h)?;
            Ok(format!("{:x}", h.finalize()))
        })
        .await??;
        let mut candidate = Candidate {
            generation: row.get("generation"),
            reason: "质检暂不可用，请检查识别配置和授权",
            digest,
            version: row.get("stt_version"),
            stamp: before,
        };
        if row.get::<&str, _>("state") == "pending"
            && row
                .get::<Option<&str>, _>("digest")
                .is_none_or(|d| d == candidate.digest)
        {
            let stop = Stop(Cancellation::new());
            let check = self.recognize(id, stage, duration, &candidate, &row, stop.0.clone());
            let revoked = async {
                loop {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    let mut tx = self.pool.begin().await?;
                    if !self
                        .quality_granted(&mut tx, id, candidate.version, true)
                        .await?
                    {
                        break Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
                    }
                }
            };
            // Fail closed, including timeout, cancellation, empty windows,
            // lost responses and malformed or unprocessable media.
            tokio::select! {
                result=check=>{
                    candidate.reason=match result{
                        Err(e)=>match e.to_string().as_str(){
                            "stt timeout"=>"质检暂不可用，识别超时",
                            "stt auth failed"|"stt key unavailable"=>"质检暂不可用，识别认证失败",
                            "stt offline"=>"质检暂不可用，识别服务离线",
                            "empty recognition"=>"质检暂不可用，未识别到有效语音",
                            "invalid stt response"|"stt response limit"=>"质检暂不可用，识别响应无效",
                            _=>candidate.reason,
                        },
                        _=>candidate.reason,
                    };
                },
                r=revoked=>r?,
            }
        }
        Ok(Some(candidate))
    }

    async fn recognize(
        &self,
        id: &str,
        stage: &Stage,
        duration: u64,
        candidate: &Candidate,
        row: &sqlx::sqlite::SqliteRow,
        cancel: Cancellation,
    ) -> Result<()> {
        let version = candidate.version;
        let config = Config::routed(&mut *self.pool.acquire().await?, "manual").await?;
        if config.view.version != version
            || !config.view.generation_quality
            || !stt::transcribe_available(&config.view)
        {
            return Ok(());
        }
        let windows = quality_windows(duration, config.view.segment_max_seconds as u64)?;
        let window_count = windows.len();
        let text: String = row.get("text");
        let language =
            crate::audio::speech::asset_language(row.get("options_json"), row.get("language"));
        let locale = crate::audio::speech::locale(&language, &text);
        let refs =
            tokio::task::spawn_blocking(move || Arc::new(speech_text::units(&text, None))).await?;
        if refs.is_empty() {
            return Ok(());
        }
        let narration = row
            .get::<Option<&str>, _>("planner_json")
            .and_then(|raw| serde_json::from_str::<planner::Policy>(raw).ok())
            .is_some_and(|policy| policy.narration());
        let mut progress = Progress {
            cursor: row.get::<i64, _>("matched_units") as usize,
            last: row.get("last_anchor"),
            last_end: row.get("last_end"),
            run: row.get::<i64, _>("anchor_run") as usize,
            trailing: row.get::<i64, _>("trailing_units") as usize,
        };
        let mut request: i64 = row.get("requests");
        let mut client = OpenAiCompatibleTimestamper::new(config);
        for (i, (start, end, lo, hi)) in windows
            .enumerate()
            .skip(row.get::<i64, _>("windows_done") as usize)
        {
            if !self
                .can_send(&mut *self.pool.acquire().await?, id, version)
                .await?
            {
                return Ok(());
            }
            let wav = openai::wav(std::fs::File::open(&stage.path)?, start, end - start).await?;
            let actual = openai::pcm_duration(&wav)?;
            request += 1;
            client.quality = Some(Reservation {
                worker: self.clone(),
                job: id.into(),
                digest: candidate.digest.clone(),
                version,
                request,
                window: i as i64,
                windows: window_count as i64,
                duration_ms: duration as i64,
                generation: candidate.generation,
                file: stage.path.clone(),
                stamp: candidate.stamp,
            });
            let mut allowance = openai::JobAllowance::new(actual);
            let response = client.window(wav, locale, actual, &mut allowance).await;
            if let Some(observation) = client.observation() {
                let health = match &response {
                    Ok(_) => "ok",
                    Err("stt auth failed") => "auth_failed",
                    Err("stt offline") => "offline",
                    Err("stt revoked") => return Err("stt revoked".into()),
                    Err(_) => "error",
                };
                let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
                if !self.quality_granted(&mut tx, id, version, true).await? {
                    return Err("stt revoked".into());
                }
                if !client.config.official() {
                    stt::observe(
                        &mut tx,
                        version,
                        observation.started_at_ms,
                        health,
                        observation.latency_ms,
                        false,
                    )
                    .await?;
                }
                tx.commit().await?;
            }
            let mut tokens = response?;
            let units = refs.clone();
            let final_window = i + 1 == window_count;
            own_tokens(&mut tokens, start, lo, hi, final_window);
            let flag = cancel.clone();
            let result = tokio::task::spawn_blocking(move || {
                inspect_window(
                    &units,
                    progress,
                    &tokens,
                    final_window,
                    hi,
                    narration,
                    || flag.is_cancelled(),
                )
            })
            .await?;
            let Some(result) = result else {
                return Err("empty recognition".into());
            };
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            if stamp(&stage.path)? != candidate.stamp
                || !self.quality_granted(&mut tx, id, version, true).await?
            {
                return Ok(());
            }
            let (state, diagnostic, path) = match result {
                Outcome::Match(p) => {
                    progress = p;
                    (if final_window { "passed" } else { "pending" }, None, None)
                }
                Outcome::Review(diagnostic) => {
                    let path = format!("audio/quality/{id}/{}.mp3", uuid::Uuid::new_v4());
                    ("review", Some(diagnostic.to_string()), Some(path))
                }
            };
            let n=sqlx::query("UPDATE tts_quality SET state=?,windows_done=windows_done+1,matched_units=?,last_anchor=?,last_end=?,anchor_run=?,trailing_units=?,diagnostic=?,preview_path=?
                WHERE job_id=? AND state='reserved' AND requests=? AND stt_version=? AND digest=? AND generation=?")
                .bind(state).bind(progress.cursor as i64).bind(progress.last).bind(progress.last_end).bind(progress.run as i64).bind(progress.trailing as i64).bind(diagnostic).bind(&path).bind(id).bind(request).bind(version).bind(&candidate.digest).bind(candidate.generation)
                .execute(&mut *tx).await?.rows_affected();
            if n != 1 {
                return Ok(());
            }
            if let Some(path) = path {
                self.files.publish(stage, &path)?;
                pause(&mut tx, id, None).await?;
                tx.commit().await?;
                return Ok(());
            }
            tx.commit().await?;
        }
        Ok(())
    }

    pub(super) async fn quality_passed(
        &self,
        c: &mut SqliteConnection,
        id: &str,
        stage: &Stage,
        candidate: Option<&Candidate>,
    ) -> Result<bool> {
        let row = sqlx::query("SELECT * FROM tts_quality WHERE job_id=?")
            .bind(id)
            .fetch_optional(&mut *c)
            .await?;
        let Some(r) = row else {
            return Ok(candidate.is_none());
        };
        if let Some(reason) = invalid_snapshot(c, id).await? {
            invalidate(c, id, reason).await?;
            return Ok(false);
        }
        let Some(candidate) = candidate else {
            invalidate(c, id, ("QUALITY_CHANGED", "待发布音频不可用，请重新生成")).await?;
            return Ok(false);
        };
        if candidate.generation != r.get::<i64, _>("generation")
            || candidate.version != r.get::<i64, _>("stt_version")
        {
            return Ok(false);
        }
        let digest = r.get::<Option<&str>, _>("digest");
        if digest.is_some_and(|d| d != candidate.digest) || stamp(&stage.path)? != candidate.stamp {
            invalidate(c, id, ("QUALITY_CHANGED", "待发布音频已变化，请重新生成")).await?;
            return Ok(false);
        }
        if matches!(r.get::<&str, _>("state"), "approved" | "passed") && digest.is_some() {
            // A settled original pass applies to this exact digest. The
            // recognition grant authorizes sends. A repair also requires a
            // live generation grant at publication.
            if candidate.generation > 0 && r.get::<&str, _>("state") == "passed"
                && !sqlx::query_scalar::<_,bool>(
                    "SELECT EXISTS(SELECT 1 FROM manual_stt WHERE singleton=1 AND generation_quality=1 AND enabled=1 AND version=?)"
                ).bind(candidate.version).fetch_one(&mut *c).await?
            {
                sqlx::query("UPDATE tts_quality SET state='unavailable' WHERE job_id=?")
                    .bind(id)
                    .execute(&mut *c)
                    .await?;
                pause(c, id, Some(candidate.reason)).await?;
                return Ok(false);
            }
            return Ok(true);
        }
        sqlx::query(
            "UPDATE tts_quality SET state='unavailable', digest=coalesce(digest, ?) WHERE job_id=?
             AND state IN ('pending', 'reserved')",
        )
        .bind(&candidate.digest)
        .bind(id)
        .execute(&mut *c)
        .await?;
        pause(c, id, Some(candidate.reason)).await?;
        Ok(false)
    }
}

// Assign each overlap by midpoint. On the final edge accept the client's
// bounded rounding tolerance and clamp to the measured MP3 duration.
fn own_tokens(
    tokens: &mut Vec<crate::audio::align::RecToken>,
    start: f64,
    lo: f64,
    hi: f64,
    final_window: bool,
) {
    tokens.retain_mut(|t| {
        t.start += start;
        t.end += start;
        let mid = (t.start + t.end) / 2.;
        if mid < lo || (!final_window && mid >= hi) {
            return false;
        }
        t.start = t.start.clamp(lo, hi);
        t.end = t.end.max(t.start);
        if final_window {
            t.end = t.end.min(hi);
        }
        true
    });
}

async fn pause(c: &mut SqliteConnection, id: &str, reason: Option<&str>) -> Result<()> {
    let (code, message) = if let Some(reason) = reason {
        ("QUALITY_UNAVAILABLE", reason)
    } else {
        ("QUALITY_REVIEW", "请试听并确认是否放行")
    };
    sqlx::query("UPDATE tts_jobs SET status='paused',lease_owner=NULL,lease_expires_at_ms=NULL,error_code=?,error_message=?,updated_at_ms=? WHERE id=?")
        .bind(code).bind(message).bind(crate::auth::now_ms()).bind(id).execute(c).await?;
    Ok(())
}

#[test]
fn overlap_ownership_and_rounded_final_word() {
    use crate::audio::align::RecToken;
    let token = |start, end| RecToken {
        text: "风".into(),
        start,
        end,
    };
    let mut first = vec![token(9.4, 9.6), token(9.55, 9.75)];
    let mut last = vec![token(0., 0.2), token(0.15, 0.35), token(1.61, 1.61)];
    own_tokens(&mut first, 0., 0., 9.6, false);
    own_tokens(&mut last, 9.4, 9.6, 11., true);
    assert_eq!(first.len(), 1);
    assert_eq!(last.len(), 2);
    assert!(first[0].end <= last[0].start);
    assert_eq!(last[1].start, 11.);
    assert_eq!(last[1].end, 11.);
}
