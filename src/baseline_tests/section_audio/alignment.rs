use super::*;
mod failures;
mod removal;
async fn preview(a: &AudioFixture) -> Value {
    let stats = a
        .call("GET", "/admin/alignment/backfill", Value::Null)
        .await
        .1;
    json!({"preview_token":stats["preview_token"]})
}
use crate::audio::{
    align::RecToken,
    alignment::{self, Worker},
    audio_timings::Granularity,
    speech::{FakeTimestamper, SpeechResult, SpeechTimestamper},
};
use sqlx::Row;
fn worker(a: &AudioFixture) -> Worker {
    Worker {
        pool: a.f.pool.clone(),
        files: a.f.files.clone(),
        fail_marker_sync: false,
    }
}
fn engine() -> FakeTimestamper {
    FakeTimestamper(vec![RecToken {
        text: "合成正文".into(),
        start: 0.,
        end: 1.,
    }])
}
struct ExternalResult {
    version: i64,
    error: Option<&'static str>,
}
impl SpeechTimestamper for ExternalResult {
    fn config_version(&self) -> Option<i64> {
        Some(self.version)
    }
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async move {
            if let Some(error) = self.error {
                Err(error)
            } else {
                Ok(engine().0)
            }
        })
    }
}
#[tokio::test]
async fn external_stt_offline_auth_recovery_and_configuration_fencing() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    for _ in 0..8 {
        sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0")
            .execute(&a.f.pool)
            .await
            .unwrap();
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(
            &claim,
            &ExternalResult {
                version: 1,
                error: Some("stt offline"),
            },
        )
        .await
        .unwrap();
        let state:(String,i64,i64)=sqlx::query_as("SELECT status,attempts,next_attempt_at_ms FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&a.f.pool).await.unwrap();
        assert_eq!((state.0, state.1), ("queued".into(), 0));
        assert!(state.2 <= crate::auth::now_ms() + 60_000);
    }
    assert_eq!(
        a.call("GET", "/admin/stt", Value::Null).await.1["health_status"],
        "offline"
    );
    sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &ExternalResult {
            version: 1,
            error: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(status(&a, &id).await, "done");
    let view = a.call("GET", "/admin/stt", Value::Null).await.1;
    assert_eq!(view["health_status"], "ok");
    assert!(view["last_latency_ms"].is_i64());
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &ExternalResult {
            version: 1,
            error: Some("stt auth failed"),
        },
    )
    .await
    .unwrap();
    assert_eq!(status(&a, &id).await, "queued");
    assert_eq!(
        a.call("GET", "/admin/stt", Value::Null).await.1["health_status"],
        "auth_failed"
    );
    sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let stale = w.claim().await.unwrap().unwrap();
    let edit = json!({"enabled":true,"endpoint_url":"http://mock-tts:8103/v1/audio/transcriptions","model":"synthetic","api_key_action":"keep","segment_max_seconds":30,"timeout_seconds":300});
    assert_eq!(
        a.f.call("PUT", "/admin/stt", &a.c, &a.t, Some("\"1\""), edit)
            .await
            .0,
        StatusCode::OK
    );
    w.execute(
        &stale,
        &ExternalResult {
            version: 1,
            error: Some("stt auth failed"),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        a.call("GET", "/admin/stt", Value::Null).await.1["health_status"],
        "unknown"
    );
    let fresh = w.claim().await.unwrap().unwrap();
    assert!(fresh.generation > stale.generation);
    w.execute(
        &fresh,
        &ExternalResult {
            version: 2,
            error: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(status(&a, &id).await, "done");
}
#[tokio::test]
async fn export_fe17_worker_paragraph_projection_fixture() {
    let a = AudioFixture::new().await;
    let text = (1..=90)
        .map(|i| format!("第{i}段。甲😀A\u{301}。\n  乙。海风掠过窗前，灯塔仍亮着。"))
        .collect::<Vec<_>>()
        .join("\n");
    sqlx::query("UPDATE section_revisions SET text=?,char_count=? WHERE id=?")
        .bind(&text)
        .bind(text.chars().count() as i64)
        .bind(&a.r)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let id = a.audio(&a.r, 1).await;
    sqlx::query("UPDATE audio_renditions SET duration_ms=120000,chunk_map_json=? WHERE id=?")
        .bind(
            json!([{"start_char":0,"end_char":text.chars().count(),"start_ms":0,"end_ms":120000}])
                .to_string(),
        )
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &FakeTimestamper(vec![RecToken {
            text: text.clone(),
            start: 0.,
            end: 120.,
        }]),
    )
    .await
    .unwrap();
    assert_eq!(status(&a, &id).await, "done");
    let timing = alignment::current(&a.f.files, &format!("audio/{id}.mp3")).unwrap();
    assert!(timing.words.as_ref().unwrap().iter().any(|word| {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        String::from_utf16_lossy(&utf16[word.lower() as usize..word.upper() as usize])
            .contains("\n  ")
    }));
    let fixture = json!({"producer":"TaleShelf alignment::Worker with FakeTimestamper; native ABM-compatible aligner","text":text,"timings":timing});
    if let Ok(path) = std::env::var("TALESHELF_FE17_FIXTURE") {
        std::fs::write(path, serde_json::to_vec_pretty(&fixture).unwrap()).unwrap();
    } else {
        let expected: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/fe-17-worker.json"))
                .unwrap();
        assert_eq!(
            fixture, expected,
            "checked-in browser sidecar must be actual worker output"
        );
    }
}

#[tokio::test]
async fn export_fe17_worker_window_split_and_missing_map_fixtures() {
    let mut fixtures = Vec::new();
    for (name, text, mapped) in [
        (
            "window-split",
            format!("甲。！{}丙", "😀".repeat(1999)),
            true,
        ),
        ("no-map", "甲。乙".to_owned(), false),
    ] {
        let a = AudioFixture::new().await;
        sqlx::query("UPDATE section_revisions SET text=?,char_count=? WHERE id=?")
            .bind(&text)
            .bind(text.chars().count() as i64)
            .bind(&a.r)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let id = a.audio(&a.r, 1).await;
        let map = if mapped {
            json!([{"start_char":0,"end_char":text.chars().count(),"start_ms":0,"end_ms":2000}])
        } else {
            json!([])
        };
        sqlx::query("UPDATE audio_renditions SET duration_ms=2000,chunk_map_json=? WHERE id=?")
            .bind(map.to_string())
            .bind(&id)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let w = worker(&a);
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(
            &claim,
            &FakeTimestamper(vec![RecToken {
                text: if mapped { "甲丙" } else { "甲乙" }.into(),
                start: 0.,
                end: 2.,
            }]),
        )
        .await
        .unwrap();
        assert_eq!(status(&a, &id).await, "done");
        let timing = alignment::current(&a.f.files, &format!("audio/{id}.mp3")).unwrap();
        assert_eq!(timing.granularity, Granularity::Word);
        if mapped {
            assert_eq!(timing.words.as_ref().unwrap()[0].range, vec![0, 4000]);
        } else {
            assert!(timing.chunks.is_empty());
            assert_eq!(
                a.call(
                    "GET",
                    &format!("/audio/{id}/timings?format=stored-chunks-v1"),
                    Value::Null
                )
                .await
                .1["quality"],
                "unavailable"
            );
        }
        fixtures.push(json!({"name":name,"text":text,"timings":timing}));
    }
    let value = json!(fixtures);
    if let Ok(path) = std::env::var("TALESHELF_FE17_EDGE_FIXTURE") {
        std::fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    } else {
        let expected: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/fe-17-producer-edges.json"
        ))
        .unwrap();
        assert_eq!(value, expected);
    }
}

#[tokio::test]
async fn alignment_failure_reason_is_an_owner_only_fixed_category() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    for (stored, expected) in [
        ("stt disabled", Some("speech_not_configured")),
        (
            "speech helper not configured",
            Some("speech_not_configured"),
        ),
        (
            "speech helper authentication failed",
            Some("speech_authentication"),
        ),
        (
            "speech helper unreachable or timed out",
            Some("speech_unreachable"),
        ),
        (
            "alignment unavailable; retry after checking the speech helper",
            Some("alignment_unavailable"),
        ),
        ("stt auth failed", Some("speech_authentication")),
        ("stt offline", Some("speech_unreachable")),
        (
            "alignment unavailable; retry after checking external STT",
            Some("alignment_unavailable"),
        ),
        // content-shape findings stay in the same fixed category.
        (
            "STT response not usable for this audio",
            Some("alignment_unavailable"),
        ),
        ("private secret credential unknown", None),
    ] {
        sqlx::query("UPDATE rendition_alignments SET last_error=? WHERE rendition_id=?")
            .bind(stored)
            .bind(&id)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let (_, body) = a
            .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
        assert_eq!(body.get("failure_reason").and_then(Value::as_str), expected);
        assert!(!body.to_string().contains(stored));
    }
    assert_eq!(
        a.f.call(
            "GET",
            &format!("/audio/{id}/alignment"),
            "",
            "",
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}
#[tokio::test]
async fn default_timings_share_explicit_v1_raw_bytes_identity_and_failure_policy() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    let current = a.edit().await;
    let mut expected = None;
    for query in ["", "?format=audio-timings-v1"] {
        let response =
            a.f.app
                .clone()
                .oneshot(
                    Request::get(format!("/api/v1/audio/{id}/timings{query}"))
                        .header("cookie", &a.c)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-rendition-id"], id);
        assert_eq!(response.headers()["x-revision-id"], a.r);
        assert_eq!(response.headers()["x-current-revision-id"], current);
        assert_eq!(response.headers()["x-section-id"], a.s);
        assert_eq!(response.headers()["x-alignment-status"], "done");
        let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
        if let Some(expected) = &expected {
            assert_eq!(&bytes, expected);
        } else {
            expected = Some(bytes);
        }
    }
    let invalid = format!("/audio/{id}/timings?format=invalid");
    assert_eq!(
        a.call("GET", &invalid, Value::Null).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        a.f.call("GET", &invalid, "", "", None, Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        a.call("GET", "/audio/missing/timings?format=invalid", Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    std::fs::write(
        a.f.files
            .resolve(&format!("audio/{id}.mp3.timings.json"))
            .unwrap(),
        b"{",
    )
    .unwrap();
    for query in ["", "?format=audio-timings-v1"] {
        assert_eq!(
            a.call("GET", &format!("/audio/{id}/timings{query}"), Value::Null)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        a.call(
            "GET",
            &format!("/audio/{id}/timings?format=stored-chunks-v1"),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let playback =
        a.f.app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1/audio/{id}/file"))
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(playback.status(), StatusCode::OK);
}
async fn status(a: &AudioFixture, id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM rendition_alignments WHERE rendition_id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap()
}
struct Broken;
impl SpeechTimestamper for Broken {
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async { Err("synthetic private error must not escape") })
    }
}
struct Held {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
impl SpeechTimestamper for Held {
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(engine().0)
        })
    }
}
#[tokio::test]
async fn alignment_global_claim_expiry_force_and_stale_fencing() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let second = a.audio(&a.r, 2).await;
    let w = worker(&a);
    let other = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    assert_eq!(claim.id, id);
    assert!(other.claim().await.unwrap().is_none());
    sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0,updated_at_ms=0 WHERE rendition_id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let replacement = other.claim().await.unwrap().unwrap();
    assert_ne!(claim.owner, replacement.owner);
    w.execute(&claim, &engine()).await.unwrap();
    assert!(alignment::current(&a.f.files, &format!("audio/{id}.mp3")).is_none());
    other.execute(&replacement, &engine()).await.unwrap();
    assert_eq!(status(&a, &id).await, "done");
    assert_eq!(w.claim().await.unwrap().unwrap().id, second);
    assert_eq!(
        a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
            .await
            .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(status(&a, &id).await, "queued");
}
#[tokio::test]
async fn alignment_failure_keeps_chunk_api_and_playback_then_retry_refines() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let map = r#"[{"start_char":0,"end_char":4,"start_ms":0,"end_ms":1000}]"#;
    sqlx::query("UPDATE audio_renditions SET chunk_map_json=? WHERE id=?")
        .bind(map)
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    let raw = alignment::current(&a.f.files, &format!("audio/{id}.mp3")).unwrap();
    assert_eq!(raw.granularity, Granularity::Chunk);
    assert_eq!(raw.chunks[0].range, vec![0, 4]);
    for suffix in alignment::SUFFIXES {
        assert!(a
            .f
            .files
            .resolve(&format!("audio/{id}.mp3{suffix}"))
            .unwrap()
            .is_file());
    }
    let legacy = a
        .call(
            "GET",
            &format!("/audio/{id}/timings?format=stored-chunks-v1"),
            Value::Null,
        )
        .await;
    assert_eq!(legacy.1["cue_version"], "stored-chunks-v1");
    assert_eq!(legacy.1["chunks"][0]["end_ms"], 1000);
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::get(format!(
                    "/api/v1/audio/{id}/timings?format=audio-timings-v1"
                ))
                .header("cookie", &a.c)
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-alignment-status"], "failed");
    assert_eq!(response.headers()["x-revision-id"], a.r);
    let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
    assert_eq!(
        bytes.as_ref(),
        alignment::read_file(
            &a.f.files,
            &format!("audio/{id}.mp3.timings.json"),
            2_000_000
        )
        .unwrap()
    );
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1/audio/{id}/file"))
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
            .await
            .0,
        StatusCode::ACCEPTED
    );
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    assert_eq!(status(&a, &id).await, "done");
    assert_eq!(
        alignment::current(&a.f.files, &format!("audio/{id}.mp3"))
            .unwrap()
            .words
            .unwrap()
            .len(),
        4
    );
    let error: Option<String> =
        sqlx::query_scalar("SELECT last_error FROM rendition_alignments WHERE rendition_id=?")
            .bind(id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert!(error.is_none());
}
/// 并发测试启动的 FFmpeg 子进程可能短暂持有媒体锁。
/// 等待删除队列在有限次重试内排空，再断言音频和附属文件都已移除。
#[tokio::test]
async fn alignment_delete_fences_late_result_and_active_force_deduplicates() {
    for delete in [false, true] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let w = worker(&a);
        let claim = w.claim().await.unwrap().unwrap();
        let engine = std::sync::Arc::new(Held {
            entered: Default::default(),
            release: Default::default(),
        });
        let job = {
            let w = w.clone();
            let engine = engine.clone();
            tokio::spawn(async move { w.execute(&claim, &*engine).await.unwrap() })
        };
        engine.entered.notified().await;
        assert_eq!(
            a.call(
                if delete { "DELETE" } else { "POST" },
                &if delete {
                    format!("/audio/{id}")
                } else {
                    format!("/audio/{id}/alignment")
                },
                Value::Null
            )
            .await
            .0,
            if delete {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::ACCEPTED
            }
        );
        if !delete {
            let reply = a
                .call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await
                .1;
            assert_eq!(reply["status"], "running");
            let generation: i64 = sqlx::query_scalar(
                "SELECT generation FROM rendition_alignments WHERE rendition_id=?",
            )
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
            assert_eq!(generation, 1);
        }
        engine.release.notify_one();
        job.await.unwrap();
        if delete {
            // Drain is best-effort and a forked child may still inherit the
            // media lock fd; retry until the queue is empty (see
            // `files::test_support`) before asserting the files are gone.
            let drained = crate::files::test_support::drain_until_empty(&a.f.files, &a.f.pool)
                .await
                .unwrap();
            assert!(
                drained.drained,
                "deletion queue not drained after {} attempts",
                drained.attempts
            );
            assert_eq!(drained.report.failed, 0);
            for suffix in alignment::SUFFIXES {
                assert!(!a
                    .f
                    .files
                    .resolve(&format!("audio/{id}.mp3{suffix}"))
                    .unwrap()
                    .exists());
            }
        } else {
            assert_eq!(status(&a, &id).await, "done");
            assert_eq!(
                alignment::current(&a.f.files, &format!("audio/{id}.mp3"))
                    .unwrap()
                    .granularity,
                Granularity::Word
            );
        }
    }
}
#[tokio::test]
async fn alignment_owner_csrf_admin_stats_and_dedup() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    let(_,_,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"partner","display_name":"合成用户","role":"user","password":"synthetic-password"})).await;
    let (login, cookie) = a.f.login("partner", "synthetic-password").await;
    let csrf = login["csrf_token"].as_str().unwrap();
    // Bootstrap-created users must change password before protected requests.
    sqlx::query("UPDATE users SET must_change_password=0 WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    for path in [
        format!("/audio/{id}/alignment"),
        format!("/audio/{id}/timings?format=audio-timings-v1"),
        format!("/audio/{id}/subtitles.srt"),
        format!("/audio/{id}/subtitles.vtt"),
    ] {
        assert_eq!(
            a.f.call("GET", &path, &cookie, csrf, None, Value::Null)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        a.f.call(
            "POST",
            &format!("/audio/{id}/alignment"),
            &cookie,
            csrf,
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        a.f.call(
            "POST",
            &format!("/audio/{id}/alignment"),
            &a.c,
            "wrong",
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        a.f.call(
            "GET",
            "/admin/alignment/backfill",
            &cookie,
            csrf,
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let stats = a
        .call("GET", "/admin/alignment/backfill", Value::Null)
        .await
        .1;
    assert_eq!(stats["eligible"], 1);
    assert_eq!(stats["skipped_media"], 1);
    assert_eq!(stats["batch_eligible"], 0);
    // A service failure remains batch eligible.
    sqlx::query("UPDATE rendition_alignments SET last_error='stt timeout',latest_failure=NULL")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let accepted = a
        .call("POST", "/admin/alignment/backfill", preview(&a).await)
        .await
        .1;
    assert_eq!(accepted["accepted"], 1);
    assert_eq!(
        a.call("POST", "/admin/alignment/backfill", preview(&a).await)
            .await
            .1["accepted"],
        0
    );
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    assert_eq!(
        a.call("GET", "/admin/alignment/backfill", Value::Null)
            .await
            .1["word_complete"],
        1
    );
    assert_eq!(
        a.call("POST", "/admin/alignment/backfill", preview(&a).await)
            .await
            .1["accepted"],
        0
    );
}

#[tokio::test]
async fn alignment_word_missing_subtitle_repairs_without_stt_and_force_keeps_last_word_on_failure()
{
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    let original = alignment::current(&a.f.files, &format!("audio/{id}.mp3")).unwrap();
    std::fs::remove_file(a.f.files.resolve(&format!("audio/{id}.mp3.srt")).unwrap()).unwrap();
    let stats = a
        .call("GET", "/admin/alignment/backfill", Value::Null)
        .await
        .1;
    assert_eq!(stats["eligible"], 1);
    assert_eq!(stats["word_complete"], 0);
    assert_eq!(
        a.call("POST", "/admin/alignment/backfill", preview(&a).await)
            .await
            .1["accepted"],
        1
    );
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "done");
    assert!(a
        .f
        .files
        .resolve(&format!("audio/{id}.mp3.srt"))
        .unwrap()
        .is_file());
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    assert_eq!(
        alignment::current(&a.f.files, &format!("audio/{id}.mp3")).unwrap(),
        original
    );
}

#[tokio::test]
async fn alignment_audio_replacement_and_backup_guard_fence_publication() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    let held = std::sync::Arc::new(Held {
        entered: Default::default(),
        release: Default::default(),
    });
    let job = {
        let held = held.clone();
        tokio::spawn(async move { w.execute(&claim, &*held).await.unwrap() })
    };
    held.entered.notified().await;
    a.f.files
        .write_atomic(&format!("audio/{id}.mp3"), b"replacement synthetic audio")
        .unwrap();
    held.release.notify_one();
    job.await.unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    assert_eq!(
        alignment::current(&a.f.files, &format!("audio/{id}.mp3"))
            .unwrap()
            .granularity,
        Granularity::Chunk
    );
}

#[tokio::test]
async fn export_contract_fixtures_alignment() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let mut wires = Vec::new();
    let mut fixtures = serde_json::Map::new();
    for (method, path, template, name) in [
        (
            "GET",
            format!("/audio/{id}/alignment"),
            "/audio/{id}/alignment",
            "AlignmentState",
        ),
        (
            "POST",
            format!("/audio/{id}/alignment"),
            "/audio/{id}/alignment",
            "AlignmentQueued",
        ),
    ] {
        let request = if name == "AlignmentBackfill" {
            preview(&a).await
        } else {
            Value::Null
        };
        let (status, body) = a.call(method, &path, request.clone()).await;
        fixtures.insert(name.into(), body.clone());
        wires.push(json!({"request":request,"path":template,"method":method.to_lowercase(),"status":status.as_u16(),"response":body}));
    }
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    // exercise the persisted completeness diagnostic through the
    // real route so the contract covers the AlignmentAudioIncomplete shape.
    let diagnostic = crate::audio::alignment::AudioIncomplete {
        level: crate::audio::alignment::Completeness::Warn,
        unspoken_ratio: 0.0183,
        worst_chunk_ratio: 0.12,
        unspoken_units: 176,
        units: 9622,
    };
    sqlx::query("UPDATE rendition_alignments SET audio_incomplete=? WHERE rendition_id=?")
        .bind(diagnostic.to_json())
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    // The canonical worker serialization is the schema's reference sample.
    fixtures.insert(
        "AlignmentAudioIncomplete".into(),
        serde_json::from_str(&diagnostic.to_json()).unwrap(),
    );
    let (status, body) = a
        .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    fixtures.insert("AlignmentState".into(), body.clone());
    wires.push(json!({"path":"/audio/{id}/alignment","method":"get","status":status.as_u16(),"response":body}));
    for (method, path, template, name) in [
        (
            "GET",
            format!("/audio/{id}/timings?format=audio-timings-v1"),
            "/audio/{id}/timings",
            "AudioTimingsV1",
        ),
        (
            "GET",
            "/admin/alignment/backfill".into(),
            "/admin/alignment/backfill",
            "AlignmentStats",
        ),
        (
            "POST",
            "/admin/alignment/backfill".into(),
            "/admin/alignment/backfill",
            "AlignmentBackfill",
        ),
    ] {
        let request = if name == "AlignmentBackfill" {
            preview(&a).await
        } else {
            Value::Null
        };
        let (status, body) = a.call(method, &path, request.clone()).await;
        fixtures.insert(name.into(), body.clone());
        wires.push(json!({"request":request,"path":template,"method":method.to_lowercase(),"status":status.as_u16(),"response":body}));
    }
    fixtures.insert(
        "AlignmentStatus".into(),
        fixtures["AlignmentState"]["status"].clone(),
    );
    fixtures.insert(
        "AudioTimingSpanV1".into(),
        fixtures["AudioTimingsV1"]["words"][0].clone(),
    );
    for extension in ["srt", "vtt"] {
        let response =
            a.f.app
                .clone()
                .oneshot(
                    Request::get(format!("/api/v1/audio/{id}/subtitles.{extension}"))
                        .header("cookie", &a.c)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response.headers()["content-type"]
            .to_str()
            .unwrap()
            .to_owned();
        let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
        wires.push(json!({"path":format!("/audio/{{id}}/subtitles.{extension}"),"method":"get","status":200,"text":true,"content_type":content_type,"response":String::from_utf8(bytes.to_vec()).unwrap()}));
    }
    let failed = a.audio(&a.r, 2).await;
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='stt offline' WHERE rendition_id=?")
        .bind(&failed).execute(&a.f.pool).await.unwrap();
    for query in ["", "?limit=0"] {
        let (status, body) = a
            .call(
                "GET",
                &format!("/admin/alignment/failures{query}"),
                Value::Null,
            )
            .await;
        if query.is_empty() {
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body["items"][0]["audio_incomplete"].is_null());
        } else {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        wires.push(json!({"path":"/admin/alignment/failures","method":"get","status":status.as_u16(),"response":body}));
    }
    for (unspoken_units, units, worst_chunk_ratio) in [
        (56, 1009, 56. / 1009.),
        (9, 5999, 0.3),
        (9, 6001, 0.3),
        (56, 1009, 0.1234998),
        (56, 1009, 0.1235002),
    ] {
        let d = alignment::AudioIncomplete {
            level: alignment::Completeness::Reject,
            unspoken_ratio: unspoken_units as f64 / units as f64,
            worst_chunk_ratio,
            unspoken_units,
            units,
        };
        sqlx::query(
            "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
        )
        .bind(d.to_string())
        .bind(d.to_json())
        .bind(&failed)
        .execute(&a.f.pool)
        .await
        .unwrap();
        let (status, body) = a
            .call("GET", "/admin/alignment/failures", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK);
        let item = &body["items"][0];
        assert!(item["audio_incomplete"].is_object());
        if units == 5999 {
            fixtures.insert("AlignmentFailures".into(), body.clone());
            fixtures.insert("AlignmentFailure".into(), item.clone());
            fixtures.insert(
                "AdminAlignmentMeasurement".into(),
                item["audio_incomplete"].clone(),
            );
        }
        wires.push(
            json!({"path":"/admin/alignment/failures","method":"get","status":200,"response":body}),
        );
    }
    let route = format!("/admin/alignment/failures/{failed}/retry");
    let template = "/admin/alignment/failures/{id}/retry";
    let request = json!({"expected_generation":1,"reviewed":true});
    for expected in [202, 409] {
        let (status, body) = a.call("POST", &route, request.clone()).await;
        assert_eq!(status, expected, "{body}");
        if expected == 202 {
            fixtures.insert("AlignmentTicket".into(), body.clone());
        }
        wires.push(json!({"path":template,"method":"post","status":expected,"request":request,"response":body}));
    }
    let (status, body) = a
        .call("GET", &format!("{route}?generation=2"), Value::Null)
        .await;
    assert_eq!(status, 200);
    fixtures.insert("AlignmentProgress".into(), body.clone());
    removal::contract(&a, &mut fixtures, &mut wires).await;
    fixtures.insert("AlignmentDiagnostic".into(), body["latest"].clone());
    wires.push(json!({"path":template,"method":"get","status":200,"response":body,"generation":2}));
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let dir = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(
            dir.join("alignment-dto.json"),
            serde_json::to_vec_pretty(&fixtures).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("alignment-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn alignment_empty_recognition_preserves_real_synthetic_mp3_and_chunk_triple() {
    let a = AudioFixture::new().await;
    let job = a.generate("synthetic-empty-recognition").await;
    let mut tts = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    tts.fake_enabled = true;
    let job_id = job["id"].as_str().unwrap();
    assert_eq!(tts.claim().await.unwrap().as_deref(), Some(job_id));
    tts.execute(job_id).await.unwrap();
    let id: String = sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
        .bind(job_id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let path: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
        .bind(&id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let before = alignment::current(&a.f.files, &path).unwrap();
    assert_eq!(before.granularity, Granularity::Chunk);
    assert!(!before.chunks.is_empty());
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &FakeTimestamper(vec![])).await.unwrap();
    // empty recognition is a deterministic content finding; the
    // job fails after one attempt instead of bounded empty-result retries.
    assert_eq!(status(&a, &id).await, "failed");
    assert!(w.claim().await.unwrap().is_none());
    assert_eq!(alignment::current(&a.f.files, &path).unwrap(), before);
    assert_eq!(
        a.call(
            "GET",
            &format!("/audio/{id}/timings?format=stored-chunks-v1"),
            Value::Null
        )
        .await
        .1["quality"],
        "chunk"
    );
    let output = tokio::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(a.f.files.resolve(&path).unwrap())
        .args(["-f", "null", "-"])
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    for suffix in alignment::SUFFIXES {
        assert!(a
            .f
            .files
            .resolve(&format!("{path}{suffix}"))
            .unwrap()
            .is_file());
    }
}

#[tokio::test]
async fn damaged_ready_triples_are_not_complete_or_downloadable_and_backfill_repairs_them() {
    for (suffix, contents) in [
        (".timings.json", "corrupted"),
        (".srt", ""),
        (".vtt", "WEBVTT"),
        (".vtt", "missing"),
    ] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let w = worker(&a);
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(&claim, &engine()).await.unwrap();
        let path = format!("audio/{id}.mp3");
        a.f.files
            .write_atomic(&format!("{path}{suffix}"), contents.as_bytes())
            .unwrap();
        if contents == "missing" {
            std::fs::remove_file(a.f.files.resolve(&format!("{path}{suffix}")).unwrap()).unwrap();
        }
        let (code, view) = a
            .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(
            view,
            json!({"status":"failed", "granularity":"chunk", "failure_reason":"artifacts_unavailable"})
        );
        let stats = a
            .call("GET", "/admin/alignment/backfill", Value::Null)
            .await
            .1;
        assert_eq!(stats["word_complete"], 0, "{suffix}");
        assert_eq!(stats["eligible"], 1);
        for tail in [
            "timings?format=audio-timings-v1",
            "subtitles.srt",
            "subtitles.vtt",
        ] {
            let response =
                a.f.app
                    .clone()
                    .oneshot(
                        Request::get(format!("/api/v1/audio/{id}/{tail}"))
                            .header("cookie", &a.c)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{suffix} {tail}");
        }
        assert_eq!(
            a.call(
                "GET",
                &format!("/audio/{id}/timings?format=stored-chunks-v1"),
                Value::Null
            )
            .await
            .0,
            StatusCode::OK
        );
        assert_eq!(
            a.call("POST", "/admin/alignment/backfill", preview(&a).await)
                .await
                .1["accepted"],
            1
        );
        let claim = w.claim().await.unwrap().unwrap();
        if suffix == ".timings.json" {
            w.execute(&claim, &engine()).await.unwrap();
        } else {
            w.execute(&claim, &Broken).await.unwrap();
        }
        assert_eq!(status(&a, &id).await, "done");
        assert!(alignment::artifacts::load(&a.f.files, &path, "合成正文").is_ok());
    }
}

struct JapaneseLocale(std::sync::atomic::AtomicUsize);
impl SpeechTimestamper for JapaneseLocale {
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        locale: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(locale, "ja-JP");
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(engine().0)
        })
    }
}
#[tokio::test]
async fn deleted_owner_preserves_next_lease_with_stored_japanese_locale() {
    let a = AudioFixture::new().await;
    let old = a.audio(&a.r, 1).await;
    let next = a.audio(&a.r, 2).await;
    let w = worker(&a);
    let old_claim = w.claim().await.unwrap().unwrap();
    assert_eq!(old_claim.id, old);
    a.call("DELETE", &format!("/audio/{old}"), Value::Null)
        .await;
    sqlx::query("UPDATE audio_renditions SET options_json='{\"language\":\"ja\"}' WHERE id=?")
        .bind(&next)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let claim = w.claim().await.unwrap().unwrap();
    let busy = JapaneseLocale(std::sync::atomic::AtomicUsize::new(0));
    w.execute(&claim, &busy).await.unwrap();
    assert_eq!(status(&a, &next).await, "done");
    assert_eq!(busy.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    w.execute(&old_claim, &engine()).await.unwrap();
    assert!(!a
        .f
        .files
        .resolve(&format!("audio/{old}.mp3.timings.json"))
        .unwrap()
        .exists());
}

#[tokio::test]
async fn committed_files_before_sqlite_commit_recover_without_stt_and_force_still_runs() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    let path = format!("audio/{id}.mp3");
    let word = alignment::current(&a.f.files, &path).unwrap();
    alignment::write_artifacts(
        &a.f.files,
        &path,
        "合成正文",
        &alignment::seed("合成正文", "[]"),
    )
    .unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='running',granularity='chunk',force=0,lease_owner='interrupted',lease_expires_at_ms=0 WHERE rendition_id=?").bind(&id).execute(&a.f.pool).await.unwrap();
    // Durable file transaction succeeds inside a SQLite writer, then SQLite
    // rolls back exactly as a process death before the completion commit.
    let mut interrupted = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    alignment::write_artifacts(&a.f.files, &path, "合成正文", &word).unwrap();
    sqlx::query(
        "UPDATE rendition_alignments SET status='done',granularity='word',lease_owner=NULL,lease_expires_at_ms=NULL WHERE rendition_id=?",
    )
    .bind(&id)
    .execute(&mut *interrupted)
    .await
    .unwrap();
    interrupted.rollback().await.unwrap();
    assert_eq!(status(&a, &id).await, "running");
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "done");
    assert_eq!(alignment::current(&a.f.files, &path), Some(word.clone()));
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    assert_eq!(alignment::current(&a.f.files, &path), Some(word));
}

#[tokio::test]
async fn forced_published_generation_recovers_but_preexisting_and_new_force_run_stt() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    let path = format!("audio/{id}.mp3");
    let mut word = alignment::current(&a.f.files, &path).unwrap();
    // Existing/restored word files do not satisfy a newly requested force.
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    word.words.as_mut().unwrap()[0].start += 0.01;
    // Files durably switch inside the completion transaction, which rolls
    // back as on process death. The journal must survive that rollback.
    let mut interrupted = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &word, &claim).unwrap();
    sqlx::query(
        "UPDATE rendition_alignments SET status='done',granularity='word',lease_owner=NULL,lease_expires_at_ms=NULL WHERE rendition_id=?",
    )
    .bind(&id)
    .execute(&mut *interrupted)
    .await
    .unwrap();
    interrupted.rollback().await.unwrap();
    let (code, view) = a
        .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view, json!({"status":"running","granularity":"chunk"}));
    sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0 WHERE rendition_id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let retry = w.claim().await.unwrap().unwrap();
    assert_eq!(retry.generation, claim.generation);
    assert_ne!(retry.owner, claim.owner);
    w.execute(&retry, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "done");
    assert_eq!(
        alignment::artifacts::load(&a.f.files, &path, "合成正文")
            .unwrap()
            .0,
        word
    );
    assert_eq!(
        a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
            .await
            .1,
        json!({"status":"done","granularity":"word"})
    );
    // Even a leftover committed generation marker from the previous generation must
    // not suppress a later force (e.g. death after DB commit before cleanup).
    alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &word, &retry).unwrap();
    assert_eq!(
        a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
            .await
            .1,
        json!({"status":"done","granularity":"word"})
    );
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let next = w.claim().await.unwrap().unwrap();
    assert!(next.generation > retry.generation);
    w.execute(&next, &Broken).await.unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    assert_eq!(alignment::current(&a.f.files, &path), Some(word));
}

#[tokio::test]
async fn alignment_terminal_publication_error_maintenance_restores_prior_words_and_backup() {
    use std::{
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicUsize, Ordering},
    };
    if unsafe { libc::geteuid() } == 0 {
        return;
    } // Mandatory non-root run exercises EACCES.
    struct CountEngine(AtomicUsize);
    impl SpeechTimestamper for CountEngine {
        fn transcribe<'a>(
            &'a self,
            _: std::fs::File,
            _: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>>
        {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Ok(vec![RecToken {
                    text: "合成正文".into(),
                    start: 0.1,
                    end: 0.9,
                }])
            })
        }
    }
    for superseded in [false, true] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let path = format!("audio/{id}.mp3");
        let w = worker(&a);
        let prior = w.claim().await.unwrap().unwrap();
        w.execute(&prior, &engine()).await.unwrap();
        let old = alignment::artifacts::load(&a.f.files, &path, "合成正文")
            .unwrap()
            .1;
        a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
        let failed = w.claim().await.unwrap().unwrap();
        let counter = CountEngine(AtomicUsize::new(0));
        let mut fault = worker(&a);
        fault.fail_marker_sync = true;
        // Execute the real worker and its ordinary sanitized terminal-error
        // handler, injecting only the filesystem boundary after marker rename.
        fault.execute(&failed, &counter).await.unwrap();
        assert_eq!(status(&a, &id).await, "failed");
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
        assert_ne!(
            std::fs::read(a.f.files.resolve(&format!("{path}.timings.json")).unwrap()).unwrap(),
            old[0]
        );
        let txn = a.f.files.resolve(&format!("{path}.alignment-txn")).unwrap();
        if superseded {
            a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await;
            let later = w.claim().await.unwrap().unwrap();
            assert!(later.generation > failed.generation);
            w.execute(&later, &counter).await.unwrap();
            assert_eq!(
                counter.0.load(Ordering::SeqCst),
                1,
                "later force fails before recognition while storage is blocked"
            );
        }
        let before: (String, Option<String>, i64, i64, Option<i64>) = sqlx::query_as("SELECT status,last_error,generation,attempts,completed_generation FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&a.f.pool).await.unwrap();
        assert_eq!(before.0, "failed");
        assert!(before.1.is_some());
        assert_eq!(before.4, Some(prior.generation));
        let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o700)).unwrap();
        maintenance.cleanup().await.unwrap();
        maintenance.cleanup().await.unwrap();
        assert!(!txn.exists());
        let after: (String, Option<String>, i64, i64, Option<i64>) = sqlx::query_as("SELECT status,last_error,generation,attempts,completed_generation FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&a.f.pool).await.unwrap();
        assert_eq!(after, before);
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
        assert!(w.claim().await.unwrap().is_none());
        for (i, tail) in [
            "timings?format=audio-timings-v1",
            "subtitles.srt",
            "subtitles.vtt",
        ]
        .iter()
        .enumerate()
        {
            let response =
                a.f.app
                    .clone()
                    .oneshot(
                        Request::get(format!("/api/v1/audio/{id}/{tail}"))
                            .header("cookie", &a.c)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            if i == 0 {
                assert_eq!(response.headers()["x-alignment-status"], "failed");
            }
            assert_eq!(
                to_bytes(response.into_body(), 65536)
                    .await
                    .unwrap()
                    .as_ref(),
                old[i]
            );
        }
        let backup = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
            .bind(&backup)
            .bind(crate::auth::now_ms())
            .execute(&a.f.pool)
            .await
            .unwrap();
        let root = a.f._dir.path().join("backups");
        crate::backup::tick(&a.f.pool, &a.f.files, &root)
            .await
            .unwrap();
        let record = sqlx::query("SELECT status,file_name FROM backups WHERE id=?")
            .bind(backup)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(record.get::<&str, _>("status"), "ready");
        let restored_state = a.f._dir.path().join("restored-state");
        let restored_media = a.f._dir.path().join("restored-media");
        std::fs::create_dir(&restored_state).unwrap();
        std::fs::create_dir(&restored_media).unwrap();
        crate::backup::restore(
            &root.join(record.get::<String, _>("file_name")),
            &restored_state,
            &restored_media,
        )
        .await
        .unwrap();
        let files = crate::files::Files::open(&restored_media).unwrap();
        assert_eq!(
            alignment::artifacts::load(&files, &path, "合成正文")
                .unwrap()
                .1,
            old
        );
        let snapshot = crate::db::open_checked(&restored_state.join("app.sqlite"))
            .await
            .unwrap();
        let restored: (String, Option<String>, i64, i64, Option<i64>) = sqlx::query_as("SELECT status,last_error,generation,attempts,completed_generation FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&snapshot).await.unwrap();
        assert_eq!(restored, before);
        snapshot.close().await;
    }
}

#[tokio::test]
async fn alignment_owner_snapshot_orders_database_and_files_before_first_and_forced_completion() {
    struct ChangedHeld {
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }
    impl SpeechTimestamper for ChangedHeld {
        fn transcribe<'a>(
            &'a self,
            _: std::fs::File,
            _: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>>
        {
            Box::pin(async {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(vec![RecToken {
                    text: "合成正文".into(),
                    start: 0.1,
                    end: 0.9,
                }])
            })
        }
    }
    for forced in [false, true] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let w = worker(&a);
        if forced {
            let first = w.claim().await.unwrap().unwrap();
            w.execute(&first, &engine()).await.unwrap();
            a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await;
        }
        let claim = w.claim().await.unwrap().unwrap();
        let held = std::sync::Arc::new(ChangedHeld {
            entered: Default::default(),
            release: Default::default(),
        });
        let task = {
            let held = held.clone();
            tokio::spawn(async move { w.execute(&claim, &*held).await.unwrap() })
        };
        held.entered.notified().await;
        let state = crate::library::LibraryState {
            auth: crate::auth::AuthState::new(a.f.pool.clone(), "https://localhost").unwrap(),
            files: a.f.files.clone(),
        };
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("cookie", a.c.parse().unwrap());
        // This is the same lock-before-authentication helper used by all owner
        // artifact routes. The WAL snapshot is pinned only after its guard.
        let (media, mut snapshot, user) =
            alignment::begin_snapshot(&state, &headers).await.unwrap();
        assert_eq!(user, a.u);
        let row =
            sqlx::query("SELECT status,granularity FROM rendition_alignments WHERE rendition_id=?")
                .bind(&id)
                .fetch_one(&mut *snapshot)
                .await
                .unwrap();
        assert_eq!(row.get::<&str, _>("status"), "running");
        let path = format!("audio/{id}.mp3");
        let (old, bytes) = alignment::load_in(&mut snapshot, &a.f.files, &id, &path, "合成正文")
            .await
            .unwrap();
        assert_eq!(
            old.granularity,
            if forced {
                Granularity::Word
            } else {
                Granularity::Chunk
            }
        );
        assert_eq!(
            row.get::<&str, _>("granularity"),
            if forced { "word" } else { "chunk" }
        );
        held.release.notify_one();
        tokio::task::yield_now().await;
        assert!(
            a.f.files.deletion_guard().unwrap().is_none(),
            "publication is excluded for the whole owner snapshot"
        );
        let backup_reader = a.f.files.backup_guard().unwrap();
        assert!(!task.is_finished());
        assert_eq!(
            alignment::load_in(&mut snapshot, &a.f.files, &id, &path, "合成正文")
                .await
                .unwrap()
                .1,
            bytes
        );
        drop(backup_reader);
        snapshot.commit().await.unwrap();
        drop(media);
        task.await.unwrap();
        let response =
            a.f.app
                .clone()
                .oneshot(
                    Request::get(format!(
                        "/api/v1/audio/{id}/timings?format=audio-timings-v1"
                    ))
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
                )
                .await
                .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-alignment-status"], "done");
        let new = to_bytes(response.into_body(), 65536).await.unwrap();
        assert_ne!(new.as_ref(), bytes[0]);
        assert_eq!(
            serde_json::from_slice::<crate::audio::audio_timings::AudioTimings>(&new)
                .unwrap()
                .granularity,
            Granularity::Word
        );
    }
}

#[tokio::test]
async fn alignment_healthy_preflight_keeps_chunk_and_word_file_identity() {
    use std::os::unix::fs::MetadataExt;
    for word in [false, true] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let path = format!("audio/{id}.mp3");
        let w = worker(&a);
        if word {
            let claim = w.claim().await.unwrap().unwrap();
            w.execute(&claim, &engine()).await.unwrap();
            a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await;
        } else {
            alignment::write_artifacts(
                &a.f.files,
                &path,
                "合成正文",
                &alignment::seed("合成正文", "[]"),
            )
            .unwrap();
            sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1 WHERE rendition_id=?")
                .bind(&id)
                .execute(&a.f.pool)
                .await
                .unwrap();
        }
        let old = alignment::artifacts::load(&a.f.files, &path, "合成正文")
            .unwrap()
            .1;
        let identities: Vec<_> = alignment::SUFFIXES
            .iter()
            .map(|suffix| {
                let m =
                    a.f.files
                        .resolve(&format!("{path}{suffix}"))
                        .unwrap()
                        .metadata()
                        .unwrap();
                (m.dev(), m.ino())
            })
            .collect();
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(&claim, &Broken).await.unwrap();
        assert_eq!(status(&a, &id).await, "failed");
        assert_eq!(
            alignment::artifacts::load(&a.f.files, &path, "合成正文")
                .unwrap()
                .1,
            old
        );
        for (i, suffix) in alignment::SUFFIXES.iter().enumerate() {
            let m =
                a.f.files
                    .resolve(&format!("{path}{suffix}"))
                    .unwrap()
                    .metadata()
                    .unwrap();
            assert_eq!((m.dev(), m.ino()), identities[i]);
        }
        assert!(!a
            .f
            .files
            .resolve(&format!("{path}.alignment-txn"))
            .unwrap()
            .exists());
    }
}

#[tokio::test]
async fn alignment_maintenance_clears_markerless_chunk_and_untagged_word_without_recognition() {
    use sha2::{Digest, Sha256};
    for word in [false, true] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let path = format!("audio/{id}.mp3");
        let w = worker(&a);
        if word {
            let claim = w.claim().await.unwrap().unwrap();
            w.execute(&claim, &engine()).await.unwrap();
            a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await;
        } else {
            alignment::write_artifacts(
                &a.f.files,
                &path,
                "合成正文",
                &alignment::seed("合成正文", "[]"),
            )
            .unwrap();
            sqlx::query("UPDATE rendition_alignments SET artifacts_ready=1 WHERE rendition_id=?")
                .bind(&id)
                .execute(&a.f.pool)
                .await
                .unwrap();
        }
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(&claim, &Broken).await.unwrap();
        let old = alignment::artifacts::load(&a.f.files, &path, "合成正文")
            .unwrap()
            .1;
        if word {
            let hashes: Vec<_> = old
                .iter()
                .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
                .collect();
            let marker = json!({"phase":"committed","old":hashes,"new":hashes});
            a.f.files
                .write_atomic(
                    &format!("{path}.alignment-txn/journal.json"),
                    &serde_json::to_vec(&marker).unwrap(),
                )
                .unwrap();
        } else {
            a.f.files
                .write_atomic(
                    &format!("{path}.alignment-txn/new0"),
                    b"staged before first marker",
                )
                .unwrap();
        }
        let before: (i64, i64, Option<i64>, String) = sqlx::query_as("SELECT generation,attempts,completed_generation,status FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&a.f.pool).await.unwrap();
        let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
        maintenance.cleanup().await.unwrap();
        maintenance.cleanup().await.unwrap();
        assert_eq!(
            alignment::artifacts::load(&a.f.files, &path, "合成正文")
                .unwrap()
                .1,
            old
        );
        let after: (i64, i64, Option<i64>, String) = sqlx::query_as("SELECT generation,attempts,completed_generation,status FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&a.f.pool).await.unwrap();
        assert_eq!(after, before);
        for tail in [
            "timings?format=audio-timings-v1",
            "subtitles.srt",
            "subtitles.vtt",
        ] {
            let response =
                a.f.app
                    .clone()
                    .oneshot(
                        Request::get(format!("/api/v1/audio/{id}/{tail}"))
                            .header("cookie", &a.c)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
        assert!(w.claim().await.unwrap().is_none());
        let backup = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
            .bind(&backup)
            .bind(crate::auth::now_ms())
            .execute(&a.f.pool)
            .await
            .unwrap();
        crate::backup::tick(&a.f.pool, &a.f.files, &a.f._dir.path().join("backups"))
            .await
            .unwrap();
        let state: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
            .bind(backup)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(state, "ready");
    }
}

#[tokio::test]
async fn alignment_orphan_sweep_tolerates_sidecars_removed_by_transaction_cleanup() {
    let a = AudioFixture::new().await;
    let folder = format!("audio/{}/{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let path = format!("{folder}/{}.mp3", uuid::Uuid::new_v4());
    a.f.files
        .write_atomic(
            &format!("{path}.alignment-txn/journal.json"),
            b"orphan control",
        )
        .unwrap();
    for suffix in alignment::SUFFIXES {
        a.f.files
            .write_atomic(&format!("{path}{suffix}"), b"orphan sidecar")
            .unwrap();
    }
    a.f.files.write_atomic(&path, b"orphan media").unwrap();
    let other = format!("{folder}/{}.mp3", uuid::Uuid::new_v4());
    a.f.files
        .write_atomic(&other, b"independent orphan")
        .unwrap();
    let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    maintenance.cleanup().await.unwrap();
    maintenance.cleanup().await.unwrap();
    for file in [&path, &other, &format!("{path}.alignment-txn")] {
        assert!(!a.f.files.resolve(file).unwrap().exists());
    }
    for suffix in alignment::SUFFIXES {
        assert!(!a
            .f
            .files
            .resolve(&format!("{path}{suffix}"))
            .unwrap()
            .exists());
    }
}

#[tokio::test]
async fn alignment_deletion_keeps_newer_publication_fenced_for_an_older_owner_snapshot() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let prior = w.claim().await.unwrap().unwrap();
    w.execute(&prior, &engine()).await.unwrap();
    let path = format!("audio/{id}.mp3");
    let mut new = alignment::current(&a.f.files, &path).unwrap();
    new.words.as_mut().unwrap()[0].start += 0.01;
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let next = w.claim().await.unwrap().unwrap();
    let writer = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    alignment::artifacts::write_generation_after(
        &a.f.files,
        &path,
        "合成正文",
        &new,
        &next,
        Some(prior.generation),
    )
    .unwrap();
    writer.rollback().await.unwrap();
    let mut owner_snapshot = a.f.pool.begin().await.unwrap();
    let ack: i64 = sqlx::query_scalar(
        "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&mut *owner_snapshot)
    .await
    .unwrap();
    assert_eq!(ack, prior.generation);
    assert_eq!(
        a.call("DELETE", &format!("/audio/{id}"), Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let marker =
        a.f.files
            .resolve(&format!("{path}.alignment-txn/journal.json"))
            .unwrap();
    let observed = AtomicBool::new(false);
    a.f.files
        .drain_with_sync(&a.f.pool, |parent| {
            if marker.exists()
                && !a
                    .f
                    .files
                    .resolve(&format!("{path}.timings.json"))
                    .unwrap()
                    .exists()
            {
                observed.store(true, Ordering::SeqCst);
                for suffix in alignment::SUFFIXES {
                    assert!(!a
                        .f
                        .files
                        .resolve(&format!("{path}{suffix}"))
                        .unwrap()
                        .exists());
                }
                assert!(alignment::artifacts::load_completed(
                    &a.f.files,
                    &path,
                    "合成正文",
                    &prior
                )
                .is_err());
            }
            std::fs::File::open(parent)?.sync_all()
        })
        .await
        .unwrap();
    assert!(
        observed.load(Ordering::SeqCst),
        "sidecars must be absent and synced before the marker can disappear"
    );
    assert!(!marker.exists());
    assert!(
        alignment::load_in(&mut owner_snapshot, &a.f.files, &id, &path, "合成正文")
            .await
            .is_err()
    );
    owner_snapshot.commit().await.unwrap();
}

#[tokio::test]
async fn committed_marker_sync_error_restores_prior_or_retains_fenced_generation() {
    use std::os::unix::fs::PermissionsExt;
    for recovery in ["rollback", "adopt", "distinct-force"] {
        if recovery != "rollback" && unsafe { libc::geteuid() } == 0 {
            continue; // Permission-blocked rollback is explicitly run non-root.
        }
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let w = worker(&a);
        let prior = w.claim().await.unwrap().unwrap();
        w.execute(&prior, &engine()).await.unwrap();
        let path = format!("audio/{id}.mp3");
        let (_, old) = alignment::artifacts::load(&a.f.files, &path, "合成正文").unwrap();
        let mut new: crate::audio::audio_timings::AudioTimings =
            serde_json::from_slice(&old[0]).unwrap();
        new.words.as_mut().unwrap()[0].start += 0.01;
        a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
        let forced = w.claim().await.unwrap().unwrap();
        let txn = a.f.files.resolve(&format!("{path}.alignment-txn")).unwrap();
        let writer = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let mut observed = false;
        let error = alignment::artifacts::write_generation_with_marker_sync(
            &a.f.files,
            &path,
            "合成正文",
            &new,
            (&forced, Some(prior.generation)),
            |directory| {
                // This is the real write_atomic boundary: destination rename
                // has happened, but its first directory sync returns an error.
                assert_eq!(directory, txn);
                let marker: Value =
                    serde_json::from_slice(&std::fs::read(txn.join("journal.json")).unwrap())
                        .unwrap();
                assert_eq!(marker["phase"], "committed");
                assert_eq!(marker["generation"], json!([id, forced.generation]));
                let bytes =
                    std::fs::read(a.f.files.resolve(&format!("{path}.timings.json")).unwrap())
                        .unwrap();
                assert_eq!(
                    serde_json::from_slice::<crate::audio::audio_timings::AudioTimings>(&bytes)
                        .unwrap(),
                    new
                );
                observed = true;
                if recovery != "rollback" {
                    std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o500))?;
                }
                Err(std::io::Error::other("injected directory sync failure"))
            },
        )
        .unwrap_err();
        assert!(observed);
        assert_eq!(error.to_string(), "injected directory sync failure");
        writer.rollback().await.unwrap();
        let ack: i64 = sqlx::query_scalar(
            "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
        assert_eq!(ack, prior.generation);
        if recovery == "rollback" {
            assert!(!txn.exists());
            assert_eq!(
                alignment::artifacts::load(&a.f.files, &path, "合成正文")
                    .unwrap()
                    .1,
                old
            );
        } else {
            let marker: Value =
                serde_json::from_slice(&std::fs::read(txn.join("journal.json")).unwrap()).unwrap();
            assert_eq!(
                marker["phase"], "committed",
                "failed rollback must retain new generation evidence"
            );
            assert!(
                alignment::artifacts::published(&a.f.files, &path, "合成正文", &forced).unwrap()
            );
        }
        // Legacy reads never perform filesystem recovery. Unacknowledged newer
        // files remain blocked from explicit timing/caption reads and backup.
        let marker_before = std::fs::read(txn.join("journal.json")).ok();
        for tail in [
            "timings?format=stored-chunks-v1",
            "file",
            "timings?format=audio-timings-v1",
            "subtitles.srt",
            "subtitles.vtt",
        ] {
            let response =
                a.f.app
                    .clone()
                    .oneshot(
                        Request::get(format!("/api/v1/audio/{id}/{tail}"))
                            .header("cookie", &a.c)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
            let expected = if recovery == "rollback"
                || tail == "timings?format=stored-chunks-v1"
                || tail == "file"
            {
                StatusCode::OK
            } else {
                StatusCode::NOT_FOUND
            };
            assert_eq!(response.status(), expected, "{recovery} {tail}");
            if recovery == "rollback" && tail == "timings?format=audio-timings-v1" {
                assert_eq!(
                    to_bytes(response.into_body(), 65536)
                        .await
                        .unwrap()
                        .as_ref(),
                    old[0]
                );
            }
        }
        assert_eq!(std::fs::read(txn.join("journal.json")).ok(), marker_before);
        let backup = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
            .bind(&backup)
            .bind(crate::auth::now_ms())
            .execute(&a.f.pool)
            .await
            .unwrap();
        crate::backup::tick(&a.f.pool, &a.f.files, &a.f._dir.path().join("backups"))
            .await
            .unwrap();
        let state: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
            .bind(&backup)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(
            state,
            if recovery == "rollback" {
                "ready"
            } else {
                "failed"
            }
        );
        if recovery == "rollback" {
            let name: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE id=?")
                .bind(&backup)
                .fetch_one(&a.f.pool)
                .await
                .unwrap();
            let restored_state = a.f._dir.path().join("restored-state");
            let restored_media = a.f._dir.path().join("restored-media");
            std::fs::create_dir(&restored_state).unwrap();
            std::fs::create_dir(&restored_media).unwrap();
            crate::backup::restore(
                &a.f._dir.path().join("backups").join(name),
                &restored_state,
                &restored_media,
            )
            .await
            .unwrap();
            let files = crate::files::Files::open(&restored_media).unwrap();
            assert_eq!(
                alignment::artifacts::load(&files, &path, "合成正文")
                    .unwrap()
                    .1,
                old
            );
            let snapshot = crate::db::open_checked(&restored_state.join("app.sqlite"))
                .await
                .unwrap();
            let generations: (i64, i64) = sqlx::query_as("SELECT generation,completed_generation FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&snapshot).await.unwrap();
            assert_eq!(generations, (forced.generation + 1, prior.generation));
            snapshot.close().await;
            continue;
        }
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o700)).unwrap();
        let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
        maintenance.cleanup().await.unwrap();
        assert!(
            txn.exists(),
            "maintenance must not discard unacknowledged new files"
        );
        if recovery == "adopt" {
            sqlx::query(
                "UPDATE rendition_alignments SET lease_expires_at_ms=0 WHERE rendition_id=?",
            )
            .bind(&id)
            .execute(&a.f.pool)
            .await
            .unwrap();
            let retry = w.claim().await.unwrap().unwrap();
            assert_eq!(retry.generation, forced.generation);
            w.execute(&retry, &Broken).await.unwrap();
            assert_eq!(
                status(&a, &id).await,
                "done",
                "exact generation adopts without recognition"
            );
            assert_eq!(alignment::current(&a.f.files, &path), Some(new));
        } else {
            // Match the normal error handler, then submit a distinct force.
            sqlx::query("UPDATE rendition_alignments SET status='failed',lease_owner=NULL,lease_expires_at_ms=NULL WHERE rendition_id=?").bind(&id).execute(&a.f.pool).await.unwrap();
            a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await;
            let distinct = w.claim().await.unwrap().unwrap();
            assert!(distinct.generation > forced.generation);
            w.execute(&distinct, &Broken).await.unwrap();
            assert_eq!(
                status(&a, &id).await,
                "failed",
                "distinct force still requires recognition"
            );
            assert_eq!(
                alignment::artifacts::load(&a.f.files, &path, "合成正文")
                    .unwrap()
                    .1,
                old
            );
            let ack: i64 = sqlx::query_scalar(
                "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
            )
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
            assert_eq!(ack, prior.generation);
        }
        assert!(!txn.exists());
    }
}

#[tokio::test]
async fn alignment_completed_generation_migration_only_acknowledges_done_word_rows() {
    let a = AudioFixture::new().await;
    let done = a.audio(&a.r, 1).await;
    let failed = a.audio(&a.r, 2).await;
    let chunk = a.audio(&a.r, 3).await;
    sqlx::query("UPDATE rendition_alignments SET status='done',granularity='word',artifacts_ready=1 WHERE rendition_id=?").bind(&done).execute(&a.f.pool).await.unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='failed',granularity='word',artifacts_ready=1 WHERE rendition_id=?").bind(&failed).execute(&a.f.pool).await.unwrap();
    sqlx::query(
        "UPDATE rendition_alignments SET status='done',artifacts_ready=1 WHERE rendition_id=?",
    )
    .bind(&chunk)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let mut tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::raw_sql("ALTER TABLE rendition_alignments DROP COLUMN completed_generation")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0017_alignment_publication.sql"
    ))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (id, expected) in [(done, Some(1)), (failed, None), (chunk, None)] {
        let ack: Option<i64> = sqlx::query_scalar(
            "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(ack, expected);
    }
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn force_during_cleanup_failure_preserves_completed_generation_and_precommit_fencing() {
    use std::{
        os::unix::fs::PermissionsExt,
        sync::atomic::{AtomicUsize, Ordering},
    };
    struct CountBroken(AtomicUsize);
    impl SpeechTimestamper for CountBroken {
        fn transcribe<'a>(
            &'a self,
            _: std::fs::File,
            _: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>>
        {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err("publication unavailable") })
        }
    }
    for partial in [false, true] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let w = worker(&a);
        let completed = w.claim().await.unwrap().unwrap();
        w.execute(&completed, &engine()).await.unwrap();
        let path = format!("audio/{id}.mp3");
        let mut word = alignment::current(&a.f.files, &path).unwrap();
        alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &word, &completed)
            .unwrap();
        let txn = a.f.files.resolve(&format!("{path}.alignment-txn")).unwrap();
        if partial {
            std::fs::remove_file(txn.join("journal.json")).unwrap();
            std::fs::remove_file(txn.join("old0")).unwrap();
        }
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!(
            a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
                .await
                .0,
            StatusCode::ACCEPTED
        );
        assert_eq!(
            a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
                .await
                .1,
            json!({"status":"queued","granularity":"word"})
        );
        let forced = w.claim().await.unwrap().unwrap();
        let helper = CountBroken(AtomicUsize::new(0));
        w.execute(&forced, &helper).await.unwrap();
        assert_eq!(status(&a, &id).await, "failed");
        let ack: (i64, i64, i64) = sqlx::query_as("SELECT generation,completed_generation,attempts FROM rendition_alignments WHERE rendition_id=?").bind(&id).fetch_one(&a.f.pool).await.unwrap();
        assert_eq!(ack, (forced.generation, completed.generation, 1));
        let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(
                helper.0.load(Ordering::SeqCst),
                0,
                "cleanup fails before recognition"
            );
            assert!(txn.exists());
        }
        // Failed and queued requests retain access to the acknowledged words,
        // including backups while permissions still prevent cleanup.
        for repaired in [false, true] {
            if repaired && txn.exists() {
                std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            maintenance.cleanup().await.unwrap();
            assert_eq!(
                a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
                    .await
                    .1,
                json!({"status":"failed","granularity":"word","failure_reason":"alignment_unavailable"})
            );
            for tail in [
                "timings?format=audio-timings-v1",
                "subtitles.srt",
                "subtitles.vtt",
                "file",
                "timings?format=stored-chunks-v1",
            ] {
                let response =
                    a.f.app
                        .clone()
                        .oneshot(
                            Request::get(format!("/api/v1/audio/{id}/{tail}"))
                                .header("cookie", &a.c)
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{tail}");
            }
            let backup = uuid::Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
                .bind(&backup)
                .bind(crate::auth::now_ms())
                .execute(&a.f.pool)
                .await
                .unwrap();
            crate::backup::tick(&a.f.pool, &a.f.files, &a.f._dir.path().join("backups"))
                .await
                .unwrap();
            let state: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
                .bind(backup)
                .fetch_one(&a.f.pool)
                .await
                .unwrap();
            assert_eq!(state, "ready");
        }
        assert!(!txn.exists());
        assert!(w.claim().await.unwrap().is_none());
        // A new, unacknowledged forced publication must still be hidden and
        // preserved for same-generation recovery, even with an older ack.
        a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
        let next = w.claim().await.unwrap().unwrap();
        word.words.as_mut().unwrap()[0].start += 0.01;
        let mut interrupted = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &word, &next)
            .unwrap();
        sqlx::query("UPDATE rendition_alignments SET status='done',completed_generation=generation,granularity='word',lease_owner=NULL,lease_expires_at_ms=NULL WHERE rendition_id=?").bind(&id).execute(&mut *interrupted).await.unwrap();
        interrupted.rollback().await.unwrap();
        maintenance.cleanup().await.unwrap();
        assert!(
            txn.exists(),
            "older acknowledgement must not discard newer publication"
        );
        assert_eq!(
            a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
                .await
                .1,
            json!({"status":"running","granularity":"chunk"})
        );
        for tail in [
            "timings?format=audio-timings-v1",
            "subtitles.srt",
            "subtitles.vtt",
        ] {
            let response =
                a.f.app
                    .clone()
                    .oneshot(
                        Request::get(format!("/api/v1/audio/{id}/{tail}"))
                            .header("cookie", &a.c)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::NOT_FOUND,
                "unacknowledged {tail}"
            );
        }
        let backup = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',?)")
            .bind(&backup)
            .bind(crate::auth::now_ms())
            .execute(&a.f.pool)
            .await
            .unwrap();
        crate::backup::tick(&a.f.pool, &a.f.files, &a.f._dir.path().join("backups"))
            .await
            .unwrap();
        let state: String = sqlx::query_scalar("SELECT status FROM backups WHERE id=?")
            .bind(backup)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(
            state, "failed",
            "backup must not adopt an unacknowledged generation"
        );
        sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0 WHERE rendition_id=?")
            .bind(&id)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let retry = w.claim().await.unwrap().unwrap();
        let helper = CountBroken(AtomicUsize::new(0));
        w.execute(&retry, &helper).await.unwrap();
        assert_eq!(helper.0.load(Ordering::SeqCst), 0);
        assert_eq!(status(&a, &id).await, "done");
        let ack: i64 = sqlx::query_scalar(
            "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
        assert_eq!(ack, next.generation);
        assert_eq!(alignment::current(&a.f.files, &path), Some(word));
    }
}

#[tokio::test]
async fn completed_marker_and_partial_cleanup_are_readable_and_maintenance_retries() {
    use std::os::unix::fs::PermissionsExt;
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &engine()).await.unwrap();
    let path = format!("audio/{id}.mp3");
    let word = alignment::current(&a.f.files, &path).unwrap();
    let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    for partial in [false, true] {
        // Exact durable state after SQLite completion, before cleanup. Removing
        // journal plus some rescue entries also models interrupted remove_dir_all.
        alignment::artifacts::write_generation(&a.f.files, &path, "合成正文", &word, &claim)
            .unwrap();
        let txn = a.f.files.resolve(&format!("{path}.alignment-txn")).unwrap();
        if partial {
            std::fs::remove_file(txn.join("journal.json")).unwrap();
            std::fs::remove_file(txn.join("old0")).unwrap();
            std::fs::remove_file(txn.join("new1")).unwrap();
        }
        assert!(
            w.claim().await.unwrap().is_none(),
            "completion needs no new recognition job"
        );
        assert_eq!(
            a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
                .await
                .1,
            json!({"status":"done","granularity":"word"})
        );
        for endpoint in [
            "timings?format=audio-timings-v1",
            "subtitles.srt",
            "subtitles.vtt",
            "file",
            "timings?format=stored-chunks-v1",
        ] {
            let response =
                a.f.app
                    .clone()
                    .oneshot(
                        Request::get(format!("/api/v1/audio/{id}/{endpoint}"))
                            .header("cookie", &a.c)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{endpoint}");
        }
        // Non-root Linux run exercises real EACCES; classification keeps serving
        // the verified generation while cleanup retries on its next normal pass.
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o500)).unwrap();
        maintenance.cleanup().await.unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(txn.exists());
            assert_eq!(
                a.call("GET", &format!("/audio/{id}/alignment"), Value::Null)
                    .await
                    .1,
                json!({"status":"done","granularity":"word"})
            );
            std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        maintenance.cleanup().await.unwrap();
        maintenance.cleanup().await.unwrap();
        assert!(!txn.exists());
        assert_eq!(alignment::current(&a.f.files, &path), Some(word.clone()));
    }
}

#[tokio::test]
async fn voice_language_survives_catalog_removal_and_v15_backfill_records_japanese() {
    let a = AudioFixture::new().await;
    sqlx::query("UPDATE tts_voices SET language_override='ja-JP'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let old = a.audio(&a.r, 1).await;
    sqlx::query("UPDATE audio_renditions SET provider_id=(SELECT provider_id FROM tts_models WHERE id=?) WHERE id=?").bind(&a.m).bind(&old).execute(&a.f.pool).await.unwrap();
    // Recreate the v15 shape and execute the actual v16 SQL over existing data.
    let mut schema = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::raw_sql("ALTER TABLE rendition_alignments DROP COLUMN next_attempt_at_ms; ALTER TABLE rendition_alignments DROP COLUMN speech_language;").execute(&mut *schema).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0016_alignment_recovery.sql"
    ))
    .execute(&mut *schema)
    .await
    .unwrap();
    schema.commit().await.unwrap();
    let hint: String =
        sqlx::query_scalar("SELECT speech_language FROM rendition_alignments WHERE rendition_id=?")
            .bind(&old)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(hint, "ja-JP");
    let job = a.generate("synthetic-language-snapshot").await;
    let mut tts = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    tts.fake_enabled = true;
    let job_id = job["id"].as_str().unwrap();
    assert_eq!(tts.claim().await.unwrap().as_deref(), Some(job_id));
    tts.execute(job_id).await.unwrap();
    let id: String = sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
        .bind(job_id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let hint: String =
        sqlx::query_scalar("SELECT speech_language FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(hint, "ja-JP");
    sqlx::query("DELETE FROM tts_voices")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let w = worker(&a);
    for _ in 0..2 {
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(
            &claim,
            &JapaneseLocale(std::sync::atomic::AtomicUsize::new(1)),
        )
        .await
        .unwrap();
        assert_eq!(status(&a, &claim.id).await, "done");
    }
}

// ---- worker-level alignment completeness gate ----

use crate::audio::alignment_cases::{self as cases, Fixture as NarrationFixture};

/// 将样例正文、分块映射和时长写入新的音频版本。
async fn tts14b_rendition(a: &AudioFixture, f: &NarrationFixture) -> String {
    let id = a.audio(&a.r, 1).await;
    sqlx::query("UPDATE section_revisions SET text=?,char_count=? WHERE id=?")
        .bind(&f.text)
        .bind(f.text.chars().count() as i64)
        .bind(&a.r)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let map: Vec<_> = f
        .chunks
        .iter()
        .map(|c| {
            json!({"start_char":c.start_char,"end_char":c.end_char,"start_ms":c.start_ms.round() as i64,"end_ms":c.end_ms.round() as i64})
        })
        .collect();
    sqlx::query("UPDATE audio_renditions SET duration_ms=?,chunk_map_json=? WHERE id=?")
        .bind((f.duration * 1000.).round() as i64)
        .bind(json!(map).to_string())
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    id
}
/// 测试引擎会报告配置版本，便于观察对语音识别健康状态的写入。
struct Tts14bEngine {
    version: i64,
    tokens: Vec<RecToken>,
}
impl SpeechTimestamper for Tts14bEngine {
    fn config_version(&self) -> Option<i64> {
        Some(self.version)
    }
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async move { Ok(self.tokens.clone()) })
    }
}
async fn tts14b_timings_headers(a: &AudioFixture, id: &str) -> (axum::http::HeaderMap, Value) {
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::get(format!(
                    "/api/v1/audio/{id}/timings?format=audio-timings-v1"
                ))
                .header("cookie", &a.c)
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
    (headers, serde_json::from_slice(&bytes).unwrap())
}
/// 音频被截断时保留分块级成品。不可重试的错误不应重新排队，也不计入语音识别服务的故障统计。
#[tokio::test]
async fn tts14b_incomplete_audio_fails_without_retry_or_stt_charge() {
    let a = AudioFixture::new().await;
    let f = cases::repeated_tail_missing();
    let id = tts14b_rendition(&a, &f).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &Tts14bEngine {
            version: 1,
            tokens: f.tokens.clone(),
        },
    )
    .await
    .unwrap();
    let (state, granularity, attempts, last_error): (String, String, i64, Option<String>) =
        sqlx::query_as("SELECT status,granularity,attempts,last_error FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(state, "failed");
    assert_eq!(granularity, "chunk");
    assert_eq!(attempts, 1);
    let last_error = last_error.unwrap();
    assert!(last_error.starts_with("audio incomplete"), "{last_error}");
    assert!(last_error.contains("not heard"), "{last_error}");
    // Not retryable: neither a fresh claim nor recovery maintenance revives it.
    assert!(w.claim().await.unwrap().is_none());
    w.recover_maintenance().await.unwrap();
    assert!(w.claim().await.unwrap().is_none());
    assert_eq!(status(&a, &id).await, "failed");
    // Never charged to STT health, even with a configured engine.
    let stt: (String, Option<String>) = sqlx::query_as(
        "SELECT health_status,last_observation_id FROM stt_settings WHERE singleton=1",
    )
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(stt, ("unknown".into(), None));
    // API: failed + fixed failure reason + reject diagnostic.
    let (s, body) = a
        .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["status"], "failed");
    assert_eq!(body["granularity"], "chunk");
    assert_eq!(body["failure_reason"], "audio_incomplete");
    assert_eq!(body["audio_incomplete"]["level"], "reject");
    assert!(body["audio_incomplete"]["unspoken_ratio"].as_f64().unwrap() >= 0.05);
    assert!(
        body["audio_incomplete"]["worst_chunk_ratio"]
            .as_f64()
            .unwrap()
            >= 0.20
    );
    // Artifacts stay chunk-level; subtitles fall back to chunks.
    assert_eq!(
        alignment::current(&a.f.files, &format!("audio/{id}.mp3"))
            .unwrap()
            .granularity,
        Granularity::Chunk
    );
    let (headers, sidecar) = tts14b_timings_headers(&a, &id).await;
    assert_eq!(headers["x-audio-incomplete"], "reject");
    assert_eq!(sidecar["granularity"], "chunk");
}
/// 识别服务已响应，但结果不适用于当前音频时，按确定性的本地问题处理。任务只尝试一次，
/// 失败后给出对应提示，不重新排队，也不记录远端健康状态。
#[tokio::test]
async fn content_shape_failures_fail_once_without_retry_or_stt_charge() {
    for error in [
        "invalid stt response",
        "unmatched stt response",
        "stt response limit",
        "speech recognition returned no tokens",
    ] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let w = worker(&a);
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(
            &claim,
            &ExternalResult {
                version: 1,
                error: Some(error),
            },
        )
        .await
        .unwrap();
        let (state, attempts, last_error): (String, i64, Option<String>) = sqlx::query_as(
            "SELECT status,attempts,last_error FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
        assert_eq!((state.as_str(), attempts), ("failed", 1), "{error}");
        assert_eq!(
            last_error.as_deref(),
            Some("STT response not usable for this audio"),
            "{error}"
        );
        // Not retryable: neither a fresh claim nor recovery maintenance revives it.
        assert!(w.claim().await.unwrap().is_none(), "{error}");
        w.recover_maintenance().await.unwrap();
        assert!(w.claim().await.unwrap().is_none(), "{error}");
        // Never charged to STT health, even with a configured engine.
        let stt: (String, Option<String>) = sqlx::query_as(
            "SELECT health_status,last_observation_id FROM stt_settings WHERE singleton=1",
        )
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
        assert_eq!(stt, ("unknown".into(), None), "{error}");
        // The API exposes the failure as a fixed category without leaking it.
        let (_, body) = a
            .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
        assert_eq!(body["failure_reason"], "alignment_unavailable", "{error}");
        assert!(!body.to_string().contains(error), "{error}");
    }
}
/// 对照场景。网络或服务中断（`stt unavailable`）最多尝试三次，随后将任务标为失败，
/// 提示排查语音识别服务并记录 `error` 健康状态。
#[tokio::test]
async fn stt_unavailable_still_retries_three_times_and_charges_health() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    for expected in 1..=3 {
        sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0")
            .execute(&a.f.pool)
            .await
            .unwrap();
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(
            &claim,
            &ExternalResult {
                version: 1,
                error: Some("stt unavailable"),
            },
        )
        .await
        .unwrap();
        let (state, attempts): (String, i64) =
            sqlx::query_as("SELECT status,attempts FROM rendition_alignments WHERE rendition_id=?")
                .bind(&id)
                .fetch_one(&a.f.pool)
                .await
                .unwrap();
        assert_eq!(state, if expected < 3 { "queued" } else { "failed" });
        assert_eq!(attempts, expected);
    }
    let last_error: Option<String> =
        sqlx::query_scalar("SELECT last_error FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(
        last_error.as_deref(),
        Some("alignment unavailable; retry after checking external STT")
    );
    assert_eq!(
        a.call("GET", "/admin/stt", Value::Null).await.1["health_status"],
        "error"
    );
}
/// 完整样例应保持 `done/word`，各处均无诊断记录。
#[tokio::test]
async fn tts14b_complete_audio_stays_done_word() {
    let a = AudioFixture::new().await;
    let f = cases::repeated_complete();
    let id = tts14b_rendition(&a, &f).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &FakeTimestamper(f.tokens.clone()))
        .await
        .unwrap();
    assert_eq!(status(&a, &id).await, "done");
    let granularity: String =
        sqlx::query_scalar("SELECT granularity FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(granularity, "word");
    let (s, body) = a
        .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["status"], "done");
    assert_eq!(body["granularity"], "word");
    assert!(body.get("audio_incomplete").is_none(), "{body}");
    assert_eq!(
        alignment::current(&a.f.files, &format!("audio/{id}.mp3"))
            .unwrap()
            .granularity,
        Granularity::Word
    );
    let (headers, sidecar) = tts14b_timings_headers(&a, &id).await;
    assert!(headers.get("x-audio-incomplete").is_none());
    assert_eq!(sidecar["granularity"], "word");
}
/// 468 个单元中缺失 57 个，仅按整节比例就超过拒绝阈值。
#[tokio::test]
async fn tts14b_distinct_tail_rejects_by_ratio() {
    let a = AudioFixture::new().await;
    let f = cases::distinct_tail_missing();
    let id = tts14b_rendition(&a, &f).await;
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &FakeTimestamper(f.tokens.clone()))
        .await
        .unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    let (granularity, last_error): (String, Option<String>) = sqlx::query_as(
        "SELECT granularity,last_error FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(granularity, "chunk");
    assert!(last_error.unwrap().starts_with("audio incomplete"));
    let (_, body) = a
        .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    assert_eq!(body["audio_incomplete"]["level"], "reject");
    let ratio = body["audio_incomplete"]["unspoken_ratio"].as_f64().unwrap();
    assert!((ratio - 0.1218).abs() <= 0.0005, "{ratio}");
}
/// 尾部缺口低于 5% 时仍发布逐字字幕，同时持久化 `audio_incomplete` 警告。
#[tokio::test]
async fn tts14b_minor_gap_warns_and_publishes_words() {
    let a = AudioFixture::new().await;
    let text = "字".repeat(200);
    sqlx::query("UPDATE section_revisions SET text=?,char_count=? WHERE id=?")
        .bind(&text)
        .bind(text.chars().count() as i64)
        .bind(&a.r)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let id = a.audio(&a.r, 1).await;
    sqlx::query("UPDATE audio_renditions SET duration_ms=10020,chunk_map_json=? WHERE id=?")
        .bind(json!([{"start_char":0,"end_char":200,"start_ms":0,"end_ms":10020}]).to_string())
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(
        &claim,
        &FakeTimestamper(vec![RecToken {
            text: "字".repeat(192),
            start: 0.,
            end: 10.,
        }]),
    )
    .await
    .unwrap();
    assert_eq!(status(&a, &id).await, "done");
    let (s, body) = a
        .call("GET", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["status"], "done");
    assert_eq!(body["granularity"], "word");
    assert_eq!(body["audio_incomplete"]["level"], "warning");
    let ratio = body["audio_incomplete"]["unspoken_ratio"].as_f64().unwrap();
    assert!((ratio - 0.04).abs() <= 0.0005, "{ratio}");
    let last_error: Option<String> =
        sqlx::query_scalar("SELECT last_error FROM rendition_alignments WHERE rendition_id=?")
            .bind(&id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(last_error, None);
    let (headers, sidecar) = tts14b_timings_headers(&a, &id).await;
    assert_eq!(headers["x-audio-incomplete"], "warning");
    assert_eq!(sidecar["granularity"], "word");
    assert!(sidecar["words"].as_array().unwrap().len() == 200);
}

/// 测试引擎保持转写请求未完成，使测试能在转写期间接管租约。
struct HeldReject {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    tokens: Vec<RecToken>,
}
impl SpeechTimestamper for HeldReject {
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(self.tokens.clone())
        })
    }
}
/// 降级为分块时间轴和发布逐字时间轴采用相同的租约校验。
/// 对齐中途失去租约的进程不能覆盖磁盘上的三个文件，也不能修改接管后新一轮任务的记录。
#[tokio::test]
async fn tts14b_reject_downgrade_fences_stale_lease() {
    let a = AudioFixture::new().await;
    let f = cases::repeated_tail_missing();
    let id = tts14b_rendition(&a, &f).await;
    let w = worker(&a);
    let other = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    let owner = claim.owner.clone();
    let engine = std::sync::Arc::new(HeldReject {
        entered: Default::default(),
        release: Default::default(),
        tokens: f.tokens.clone(),
    });
    let job = {
        let w = w.clone();
        let engine = engine.clone();
        tokio::spawn(async move { w.execute(&claim, &*engine).await.unwrap() })
    };
    engine.entered.notified().await;
    // The lease expires and a replacement worker takes the same row over.
    sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0 WHERE rendition_id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let replacement = other.claim().await.unwrap().unwrap();
    assert_ne!(owner, replacement.owner);
    engine.release.notify_one();
    job.await.unwrap();
    // The stale reject branch stayed fenced: no diagnostic, no row damage.
    let (state, granularity, lease_owner, diagnostic): (
        String,
        String,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT status,granularity,lease_owner,audio_incomplete FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(state, "running");
    assert_eq!(granularity, "chunk");
    assert_eq!(lease_owner.as_deref(), Some(replacement.owner.as_str()));
    assert!(diagnostic.is_none(), "{diagnostic:?}");
    // The legitimate worker still rejects correctly.
    other
        .execute(&replacement, &FakeTimestamper(f.tokens.clone()))
        .await
        .unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    let diagnostic: Option<String> = sqlx::query_scalar(
        "SELECT audio_incomplete FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert!(diagnostic.unwrap().contains("\"reject\""));
}
/// 对已处于 `done/word` 的版本强制重算后若未通过，应在同一受租约保护的事务内降级三个文件，
/// 清除已确认的逐字版本标记。后续发布中断及重新发布均应可恢复。
#[tokio::test]
async fn tts14b_forced_recompute_downgrades_published_word_cleanly() {
    use std::os::unix::fs::PermissionsExt;
    let a = AudioFixture::new().await;
    let good = cases::repeated_complete();
    let bad = cases::repeated_tail_missing();
    // Both synthetic fixtures share the same section text; the rendition
    // uses the control fixture's text, chunk map and duration.
    let id = tts14b_rendition(&a, &good).await;
    let path = format!("audio/{id}.mp3");
    let txn = a.f.files.resolve(&format!("{path}.alignment-txn")).unwrap();
    let w = worker(&a);
    // Publish done/word first (completed_generation = 1).
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &FakeTimestamper(good.tokens.clone()))
        .await
        .unwrap();
    assert_eq!(status(&a, &id).await, "done");
    let published: Option<i64> = sqlx::query_scalar(
        "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(published, Some(1));
    // Forced recompute with a truncated input must reject and downgrade.
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    assert_eq!(claim.generation, 2);
    w.execute(&claim, &FakeTimestamper(bad.tokens.clone()))
        .await
        .unwrap();
    let (state, granularity, completed, last_error): (
        String,
        String,
        Option<i64>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT status,granularity,completed_generation,last_error FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(state, "failed");
    assert_eq!(granularity, "chunk");
    assert_eq!(completed, None, "the word acknowledgement must be cleared");
    assert!(last_error.unwrap().starts_with("audio incomplete"));
    // The endpoints stay available and fall back to chunk level.
    let (headers, sidecar) = tts14b_timings_headers(&a, &id).await;
    assert_eq!(headers["x-audio-incomplete"], "reject");
    assert_eq!(sidecar["granularity"], "chunk");
    assert!(sidecar["words"].is_null());
    for suffix in [".srt", ".vtt"] {
        assert!(a
            .f
            .files
            .resolve(&format!("{path}{suffix}"))
            .unwrap()
            .is_file());
    }
    assert!(!txn.exists());
    // An interrupted publication on the downgraded state must reclaim its
    // transaction: without the cleared acknowledgement, cleanup_failed would
    // keep rejecting the chunk disk state as "not word aligned".
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    assert_eq!(claim.generation, 3);
    let mut fault = worker(&a);
    fault.fail_marker_sync = true;
    fault
        .execute(&claim, &FakeTimestamper(good.tokens.clone()))
        .await
        .unwrap();
    assert_eq!(status(&a, &id).await, "failed");
    if txn.exists() {
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let maintenance = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    maintenance.cleanup().await.unwrap();
    maintenance.cleanup().await.unwrap();
    assert!(!txn.exists());
    // Reprocessing the complete input publishes word timings again.
    a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
        .await;
    let claim = w.claim().await.unwrap().unwrap();
    assert_eq!(claim.generation, 4);
    w.execute(&claim, &FakeTimestamper(good.tokens.clone()))
        .await
        .unwrap();
    assert_eq!(status(&a, &id).await, "done");
    let completed: Option<i64> = sqlx::query_scalar(
        "SELECT completed_generation FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(completed, Some(4));
}
