use super::*;
use crate::audio::{
    alignment::{self, Worker},
    audio_timings::{AudioTimings, Granularity, Span},
    speech::FakeTimestamper,
};
fn worker(a: &AudioFixture) -> Worker {
    Worker {
        pool: a.f.pool.clone(),
        files: a.f.files.clone(),
        fail_marker_sync: false,
    }
}
#[tokio::test]
async fn authoritative_claim_respects_disable_and_auth_and_recovers_expiry_without_remote() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://synthetic.invalid/v1/audio/transcriptions',model='fixture',health_status='ok'").execute(&a.f.pool).await.unwrap();
    let mut writer = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let pending = tokio::spawn({
        let w = w.clone();
        async move { w.claim_configured().await.unwrap() }
    });
    sqlx::query("UPDATE stt_settings SET enabled=0")
        .execute(&mut *writer)
        .await
        .unwrap();
    writer.commit().await.unwrap();
    assert!(pending.await.unwrap().is_none());
    let claim = w.claim().await.unwrap().unwrap();
    assert_eq!(claim.id, id);
    sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0,last_error='stt offline'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    w.recover_maintenance().await.unwrap();
    assert!(w.claim_configured().await.unwrap().is_none());
    let state: (String, i64, Option<String>) = sqlx::query_as(
        "SELECT status,attempts,last_error FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(state, ("queued".into(), 0, None));
    sqlx::query("UPDATE stt_settings SET enabled=1,health_status='auth_failed'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert!(w.claim_configured().await.unwrap().is_none());
    sqlx::query("UPDATE stt_settings SET health_status='unknown'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (claim, config) = w.claim_configured().await.unwrap().unwrap();
    assert_eq!(config.view.version, 1);
    assert_eq!(claim.id, id);
}
#[tokio::test]
async fn disabled_local_recovery_adopts_committed_words_and_rolls_back_revoked_publication() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let path = format!("audio/{id}.mp3");
    let claim = w.claim().await.unwrap().unwrap();
    let fallback = alignment::seed("合成正文", "[]");
    alignment::write_artifacts(&a.f.files, &path, "合成正文", &fallback).unwrap();
    let words = AudioTimings::new(
        Granularity::Word,
        vec![],
        Some(vec![Span::new(0, 4, 0., 1.)]),
    );
    alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &words, &claim).unwrap();
    sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    w.recover_maintenance().await.unwrap();
    assert!(w.claim_configured().await.unwrap().is_none());
    assert_eq!(alignment::current(&a.f.files, &path), Some(words.clone()));
    let status: String =
        sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(status, "done");
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let revoked = w.claim().await.unwrap().unwrap();
    let changed = AudioTimings::new(
        Granularity::Word,
        vec![],
        Some(vec![Span::new(0, 4, 0., 0.5)]),
    );
    alignment::artifacts::write_generation_after(
        &a.f.files,
        &path,
        "合成正文",
        &changed,
        &revoked,
        Some(claim.generation),
    )
    .unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='queued',generation=generation+1,lease_owner=NULL,lease_expires_at_ms=NULL").execute(&a.f.pool).await.unwrap();
    w.recover_maintenance().await.unwrap();
    assert_eq!(alignment::current(&a.f.files, &path), Some(words));
}
#[tokio::test]
async fn unrelated_transcription_cannot_publish_and_local_media_failure_does_not_change_health() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &FakeTimestamper(vec![crate::audio::align::RecToken {
            text: "zzzz unrelated".into(),
            start: 0.,
            end: 1.,
        }]),
    )
    .await
    .unwrap();
    let state: (String, String) =
        sqlx::query_as("SELECT status,granularity FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    // an unrelated transcription is a deterministic content
    // finding: it fails after one attempt, is never requeued, and never
    // touches STT health.
    assert_eq!(state, ("failed".into(), "chunk".into()));
    assert!(w.claim().await.unwrap().is_none());
    sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://synthetic.invalid/v1/audio/transcriptions',model='fixture',health_status='ok'").execute(&a.f.pool).await.unwrap();
    // Requeue manually: the content finding above is terminal by design.
    sqlx::query("UPDATE rendition_alignments SET status='queued',attempts=0,next_attempt_at_ms=0 WHERE rendition_id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (claim, config) = w.claim_configured().await.unwrap().unwrap();
    let engine =
        crate::stt::OpenAiCompatibleTimestamper::leased(config, a.f.pool.clone(), claim.clone());
    w.execute(&claim, &engine).await.unwrap();
    let health: String = sqlx::query_scalar("SELECT health_status FROM stt_settings")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(health, "ok");
    let state: String =
        sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(state, "failed");
}

#[tokio::test]
async fn recovery_keyset_pass_is_bounded_and_reaches_later_publications() {
    let a = AudioFixture::new().await;
    let w = worker(&a);
    for at in 0..64 {
        a.audio(&a.r, at).await;
    }
    let id = a.audio(&a.r, 65).await;
    let path = format!("audio/{id}.mp3");
    let claim = alignment::Claim {
        id: id.clone(),
        generation: 1,
        owner: "interrupted".into(),
    };
    let words = AudioTimings::new(
        Granularity::Word,
        vec![],
        Some(vec![Span::new(0, 4, 0., 1.)]),
    );
    alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &words, &claim).unwrap();
    let first = w.recover_batch(0).await.unwrap();
    assert!(first > 0);
    assert!(alignment::current(&a.f.files, &path).is_none());
    let second = w.recover_batch(first).await.unwrap();
    assert!(second > first);
    assert!(alignment::current(&a.f.files, &path).is_none());
    assert_eq!(w.recover_batch(second).await.unwrap(), 0);
    assert_eq!(alignment::current(&a.f.files, &path), Some(words));
}

struct ObservedRejection {
    pool: sqlx::SqlitePool,
    request_at: i64,
    probe_at: i64,
    probe_status: &'static str,
    error: &'static str,
}
impl crate::audio::speech::SpeechTimestamper for ObservedRejection {
    fn config_version(&self) -> Option<i64> {
        Some(1)
    }
    fn observation(&self) -> Option<crate::audio::speech::Observation> {
        Some(crate::audio::speech::Observation {
            started_at_ms: self.request_at,
            latency_ms: 7,
        })
    }
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::audio::speech::SpeechResult> + Send + 'a>,
    > {
        Box::pin(async move {
            let mut c = self.pool.acquire().await.unwrap();
            crate::stt::observe(&mut c, 1, self.probe_at, self.probe_status, 1, true)
                .await
                .unwrap();
            Err(self.error)
        })
    }
}
#[tokio::test]
async fn worker_observation_uses_failed_request_time_not_job_time_and_ignores_local_errors() {
    for (request_at, probe_at, probe_status, error, expected) in [
        (30, 20, "ok", "stt auth failed", "auth_failed"),
        (10, 20, "ok", "stt auth failed", "ok"),
        (10, 20, "offline", "stt auth failed", "auth_failed"),
        (20, 20, "ok", "stt auth failed", "auth_failed"),
        (30, 20, "ok", "audio conversion failed", "ok"),
        (30, 20, "ok", "stt revoked", "ok"),
        (30, 20, "ok", "stt offline", "offline"),
    ] {
        let a = AudioFixture::new().await;
        a.audio(&a.r, 1).await;
        let w = worker(&a);
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(
            &claim,
            &ObservedRejection {
                pool: a.f.pool.clone(),
                request_at,
                probe_at,
                probe_status,
                error,
            },
        )
        .await
        .unwrap();
        let state: (String, Option<i64>) =
            sqlx::query_as("SELECT health_status,last_latency_ms FROM stt_settings")
                .fetch_one(&a.f.pool)
                .await
                .unwrap();
        assert_eq!(
            state.0, expected,
            "request {request_at}, probe {probe_at}, {probe_status}, {error}"
        );
        if expected != "ok" {
            assert_eq!(state.1, Some(7));
        }
    }
}

// One job, two upload windows. The first request succeeds at t=10; a saved
// probe succeeds at t=20 while it is in flight; the second request is sent at
// t=30 and is rejected. The rejection must be ordered by the second request,
// not the job's start, so it keeps the authentication hold and blocks retry.
struct TwoSliceRejection {
    pool: sqlx::SqlitePool,
    sent_at: std::sync::Mutex<Option<i64>>,
}
impl crate::audio::speech::SpeechTimestamper for TwoSliceRejection {
    fn config_version(&self) -> Option<i64> {
        Some(1)
    }
    fn observation(&self) -> Option<crate::audio::speech::Observation> {
        self.sent_at
            .lock()
            .unwrap()
            .map(|started_at_ms| crate::audio::speech::Observation {
                started_at_ms,
                latency_ms: 5,
            })
    }
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::audio::speech::SpeechResult> + Send + 'a>,
    > {
        Box::pin(async move {
            *self.sent_at.lock().unwrap() = Some(10);
            let mut c = self.pool.acquire().await.unwrap();
            crate::stt::observe(&mut c, 1, 20, "ok", 1, true)
                .await
                .unwrap();
            *self.sent_at.lock().unwrap() = Some(30);
            Err("stt auth failed")
        })
    }
}
#[tokio::test]
async fn later_slice_rejection_after_saved_probe_keeps_auth_hold_and_blocks_retry() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &TwoSliceRejection {
            pool: a.f.pool.clone(),
            sent_at: std::sync::Mutex::new(None),
        },
    )
    .await
    .unwrap();
    let state: (String, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT health_status,auth_failed_at_ms,last_successful_test_at_ms FROM stt_settings",
    )
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(state, ("auth_failed".into(), Some(30), Some(20)));
    sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://synthetic.invalid/v1/audio/transcriptions',model='fixture'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0 WHERE rendition_id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert!(w.claim_configured().await.unwrap().is_none());
    let status: String =
        sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(status, "queued");
}
