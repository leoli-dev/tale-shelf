use super::*;

async fn smart(mode: Mode, double: bool) -> (Trial, String) {
    setup(mode, double, false).await
}

async fn setup(mode: Mode, double: bool, reference: bool) -> (Trial, String) {
    let mut a = Trial::setup(mode, 0).await;
    configure_local(&mut a, "off").await;
    a.configure(json!({"mode":"smart","analyze":null,"tone_policy":"lenient"}))
        .await;
    if reference {
        let model: String =
            sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='cosyvoice'")
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        a.input.as_object_mut().unwrap().remove("preset_id");
        a.input["model_id"] = json!(model);
        a.input["reference_voice_id"] = json!(a.f.add_reference(5000, "合成参考", "测试").await);
    }
    let id = a.submit().await;
    let source = source(&a, &id).await;
    a.f.w
        .test_pipeline(double, source, Some(a.measured.clone()));
    // Record actual durable state at each reservation, including after a restart.
    sqlx::raw_sql(
        "CREATE TABLE water(ordinal INTEGER,depth INTEGER,sends INTEGER);
        CREATE TRIGGER original_water AFTER UPDATE OF sending ON tts_job_chunks WHEN NEW.sending=1
        BEGIN INSERT INTO water SELECT NEW.ordinal,j.chunks_done-a.checked+
          (SELECT count(*) FROM tts_job_chunks WHERE job_id=j.id AND sending),NEW.planner_sends
          FROM tts_jobs j JOIN tts_auto_jobs a ON a.job_id=j.id WHERE j.id=NEW.job_id; END;
        CREATE TABLE decisions(ordinal INTEGER,ms INTEGER NOT NULL);
        CREATE TRIGGER decided AFTER INSERT ON tts_auto_calls WHEN NEW.kind='decision'
        BEGIN INSERT INTO decisions SELECT ordinal,duration_ms FROM tts_job_chunks
          WHERE job_id=NEW.job_id AND ordinal=NEW.ordinal; END;",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    (a, id)
}

async fn source(a: &Trial, id: &str) -> String {
    sqlx::query_scalar("SELECT p.id || '=' || p.base_url FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id WHERE j.id=?")
        .bind(id).fetch_one(&a.f.w.pool).await.unwrap()
}
async fn run(a: &Trial, id: &str, status: &str) {
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(id, status))
        .await;
}

async fn verify(a: &Trial, id: &str, n: usize, depth: i64, extra: usize) {
    let state: (i64, i64, i64, bool, bool) = sqlx::query_as(
        "SELECT j.chunks_done,a.checked,a.extra_tts,a.quick,j.result_rendition_id IS NOT NULL
        FROM tts_jobs j JOIN tts_auto_jobs a ON a.job_id=j.id WHERE j.id=?",
    )
    .bind(id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(state, (n as i64, n as i64, extra as i64, false, true));
    let water: Vec<(i64, i64)> = sqlx::query_as("SELECT ordinal,depth FROM water ORDER BY rowid")
        .fetch_all(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(water.iter().map(|r| r.1).max(), Some(depth));
    let decisions: Vec<i64> = sqlx::query_scalar("SELECT ordinal FROM decisions ORDER BY rowid")
        .fetch_all(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(decisions, (0..n as i64).collect::<Vec<_>>());
    assert_eq!(water.iter().map(|r| r.0).collect::<Vec<_>>(), decisions);
    assert_eq!(a.peak.load(Ordering::SeqCst), 1);
    let posts = a.tts.lock().unwrap();
    assert_eq!(posts.len(), n + extra);
    for i in 0..n {
        assert_eq!(
            posts[i + if i >= 2 { extra } else { 0 }]["input"],
            smart_line(i)
        );
    }
}

#[tokio::test]
async fn smart_overlap_includes_measurement_and_both_detectors() {
    let (a, id) = smart(Mode::SmartOverlap, true).await;
    run(&a, &id, "completed").await;
    verify(&a, &id, 8, 2, 0).await;
    assert_eq!(a.calls.lock().unwrap().len(), 8);
}

#[tokio::test]
async fn smart_retry_precedes_third_original() {
    let (a, id) = smart(Mode::SmartRetry, true).await;
    run(&a, &id, "completed").await;
    verify(&a, &id, 8, 2, 1).await;
    assert_eq!(a.tts.lock().unwrap()[2]["input"], smart_line(0));
    assert_eq!(a.calls.lock().unwrap().len(), 9);
}

#[tokio::test]
async fn smart_rebind_drains_first_retake_or_check_failure_before_resend() {
    for mode in [Mode::SmartFailure, Mode::SmartRetry] {
        let (a, id) = setup(mode, true, true).await;
        let db = &a.f.w.pool;
        if mode == Mode::SmartFailure {
            run(&a, &id, "paused").await;
            let held: (String,i64,i64,i64,i64,i64) = sqlx::query_as(
                "SELECT j.error_code,j.reference_rebind_count,j.chunks_done,a.checked,
                 (SELECT sum(sending) FROM tts_job_chunks WHERE job_id=j.id),
                 (SELECT count(*) FROM reference_voice_bindings WHERE reference_voice_id=j.reference_voice_id)
                 FROM tts_jobs j JOIN tts_auto_jobs a ON j.id=a.job_id WHERE j.id=?")
                .bind(&id).fetch_one(db).await.unwrap();
            assert_eq!(held, ("AUTO_OFFLINE".into(), 1, 1, 0, 0, 0));
            assert_eq!(a.tts.lock().unwrap().len(), 2);
            a.f.control(&id, "resume").await;
        }
        run(&a, &id, "completed").await;
        let extra = usize::from(mode == Mode::SmartRetry);
        let state: (i64,i64,i64,i64) = sqlx::query_as(
            "SELECT j.reference_rebind_count,a.checked,a.extra_tts,
             (SELECT count(*) FROM tts_auto_calls WHERE job_id=j.id AND kind='tone' AND result IS NOT NULL)
             FROM tts_jobs j JOIN tts_auto_jobs a ON j.id=a.job_id WHERE j.id=?")
            .bind(&id).fetch_one(db).await.unwrap();
        assert_eq!(state, (1, 8, extra as i64, 8 + extra as i64));
        let reservations: Vec<(i64, i64)> =
            sqlx::query_as("SELECT depth,sends FROM water WHERE ordinal=1 ORDER BY rowid")
                .fetch_all(db)
                .await
                .unwrap();
        assert_eq!(reservations, [(2, 1), (1, 2)]);
        assert_eq!(a.calls.lock().unwrap().len(), 9);
        let posts = a.tts.lock().unwrap();
        assert_eq!(posts.len(), 9 + extra);
        assert_eq!(posts[0]["input"], smart_line(0));
        assert_eq!(posts[1]["input"], smart_line(1));
        if extra == 1 {
            assert_eq!(posts[2]["input"], smart_line(0));
        }
        for (index, post) in posts.iter().enumerate() {
            assert_eq!(
                post["voice"],
                if index < 2 { "private-0" } else { "private-1" }
            );
            if index >= 2 + extra {
                assert_eq!(post["input"], smart_line(index - 1 - extra));
            }
        }
    }
}

#[tokio::test]
async fn smart_eligibility_loss_defers_checks_until_the_paid_original_settles() {
    for waiting in [false, true] {
        for auth_failure in [false, true] {
            let (a, id) = smart(Mode::Smart(4), true).await;
            let db = &a.f.w.pool;
            let change = if auth_failure {
                "UPDATE stt_settings SET health_status='auth_failed'"
            } else {
                "UPDATE speech_workflow SET version=version+1,settings=json_set(settings,'$.listen','always')"
            };
            sqlx::query(
                "CREATE TRIGGER first_check BEFORE INSERT ON tts_auto_calls
                WHEN NEW.ordinal=0 AND (SELECT chunks_done FROM tts_jobs WHERE id=NEW.job_id)<2
                BEGIN SELECT RAISE(ABORT,'checks started before both chunks finished'); END",
            )
            .execute(db)
            .await
            .unwrap();
            let status = if auth_failure { "paused" } else { "completed" };
            if waiting {
                crate::tts::worker::automatic::during_detector_wait(run(&a, &id, status), async {
                    sqlx::query(change).execute(db).await.unwrap();
                })
                .await;
            } else {
                sqlx::query(&format!(
                    "CREATE TRIGGER change_settings AFTER UPDATE OF sending ON tts_job_chunks
                    WHEN NEW.ordinal=1 AND NEW.sending=1 BEGIN {change}; END"
                ))
                .execute(db)
                .await
                .unwrap();
                run(&a, &id, status).await;
            }
            if auth_failure {
                let held: (String,i64,i64,i64) = sqlx::query_as(
                    "SELECT j.error_code,j.chunks_done,a.checked,
                    (SELECT count(*) FROM tts_job_chunks WHERE job_id=j.id AND status='done' AND file_path IS NOT NULL AND NOT sending)
                    FROM tts_jobs j JOIN tts_auto_jobs a ON j.id=a.job_id WHERE j.id=?")
                    .bind(&id).fetch_one(db).await.unwrap();
                assert_eq!(held, ("AUTO_MODEL".into(), 2, 0, 2));
                assert!(a.calls.lock().unwrap().is_empty());
                sqlx::query("UPDATE stt_settings SET health_status='unknown'")
                    .execute(db)
                    .await
                    .unwrap();
                a.f.control(&id, "resume").await;
                run(&a, &id, "completed").await;
            }
            verify(&a, &id, 4, 2, 0).await;
            assert_eq!(*a.calls.lock().unwrap(), vec!["asr"; 4]);
            let depth: i64 = sqlx::query_scalar("SELECT depth FROM water WHERE ordinal=2")
                .fetch_one(db)
                .await
                .unwrap();
            assert_eq!(depth, 1);
        }
    }
}

#[tokio::test]
async fn smart_last_original_can_lose_pairing_while_waiting_without_a_sibling() {
    let (a, id) = smart(Mode::Smart(1), true).await;
    crate::tts::worker::automatic::during_detector_wait(run(&a, &id, "completed"), async {
        sqlx::query("UPDATE speech_workflow SET version=version+1,settings=json_set(settings,'$.listen','always')")
            .execute(&a.f.w.pool).await.unwrap();
    }).await;
    verify(&a, &id, 1, 1, 0).await;
    assert_eq!(*a.calls.lock().unwrap(), ["asr"]);
}

#[tokio::test]
async fn smart_failure_saves_other_check_and_drains_prefix_on_resume() {
    let (a, id) = smart(Mode::SmartFailure, true).await;
    run(&a, &id, "paused").await;
    let saved: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER(WHERE status='done'),sum(sending),
        (SELECT count(*) FROM tts_auto_calls WHERE job_id=?1 AND kind='tone' AND result IS NOT NULL)
        FROM tts_job_chunks WHERE job_id=?1",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(saved, (2, 0, 1));
    a.f.control(&id, "resume").await;
    run(&a, &id, "completed").await;
    verify(&a, &id, 8, 2, 0).await;
    let third: i64 = sqlx::query_scalar("SELECT depth FROM water WHERE ordinal=2")
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(third, 1);
    assert_eq!(a.calls.lock().unwrap().len(), 9);
}

#[tokio::test]
async fn smart_pause_settles_then_serial_resume_reuses_both_checks() {
    let (mut a, id) = smart(Mode::Smart(8), true).await;
    pause_asr(&a).await;
    run(&a, &id, "paused").await;
    let saved: (i64, i64, i64) = sqlx::query_as(
        "SELECT j.chunks_done,a.checked,
        (SELECT count(*) FROM tts_auto_calls WHERE job_id=?1 AND result IS NOT NULL)
        FROM tts_jobs j JOIN tts_auto_jobs a ON a.job_id=j.id WHERE j.id=?1",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(saved, (2, 0, 2));
    a.f.w.test_pipeline(false, String::new(), None);
    a.f.control(&id, "resume").await;
    run(&a, &id, "completed").await;
    verify(&a, &id, 8, 2, 0).await;
    assert_eq!(a.calls.lock().unwrap().len(), 8);
    let later: i64 = sqlx::query_scalar("SELECT max(depth) FROM water WHERE ordinal>=2")
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(later, 1);
}

async fn pause_asr(a: &Trial) {
    sqlx::query(
        "CREATE TRIGGER pause_asr AFTER UPDATE OF result ON tts_auto_calls
        WHEN NEW.kind='asr' AND NEW.ordinal=0 AND NEW.attempt=0
        BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn serial_fallback_disables_both_lookahead_and_paired_reservations() {
    for case in [
        "window",
        "quick-window",
        "unset",
        "destination",
        "provider",
        "analysis",
        "listener",
        "unknown-stt",
        "slots",
    ] {
        let mut a = Trial::setup(Mode::Smart(4), 0).await;
        configure_local(&mut a, "off").await;
        if case == "quick-window" {
            a.input["cosy_auto"]["finish"] = json!("quick");
        } else if case == "listener" {
            a.configure(json!({"analyze":null,"listen":"always"})).await;
        } else if case == "analysis" {
            a.input["cosy_auto"]["finish"] = json!("local");
        } else {
            a.configure(json!({"analyze":null})).await;
        }
        if case == "slots" {
            sqlx::query("UPDATE tts_providers SET max_concurrency=2")
                .execute(&a.f.w.pool)
                .await
                .unwrap();
        }
        let id = a.submit().await;
        if case == "unknown-stt" {
            // A custom route with no official credential is not proof of locality.
            sqlx::query(
                "UPDATE stt_settings SET routes=json_set(routes,'$.automatic.service','unknown')",
            )
            .execute(&a.f.w.pool)
            .await
            .unwrap();
        }
        let exact = source(&a, &id).await;
        let pin = match case {
            "unset" => String::new(),
            "destination" => format!("{exact}/"),
            "provider" => format!("wrong-{exact}"),
            _ => exact,
        };
        a.f.w.test_pipeline(!case.ends_with("window"), pin, None);
        pause_asr(&a).await;
        run(&a, &id, "paused").await;
        assert_eq!(a.tts.lock().unwrap().len(), 1, "{case}");
        let tone: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tts_auto_calls WHERE job_id=? AND kind='tone'",
        )
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
        assert_eq!(tone, 0, "{case}");
    }
}

#[tokio::test]
async fn cancel_while_waiting_for_detectors_prevents_both_reservations() {
    let (a, id) = smart(Mode::Smart(4), true).await;
    crate::tts::worker::automatic::during_detector_wait(
        run(&a, &id, "canceled"),
        a.f.control(&id, "cancel"),
    )
    .await;
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    assert!(a.calls.lock().unwrap().is_empty());
    let calls: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_auto_calls WHERE job_id=?")
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(calls, 0);
}

#[tokio::test]
async fn cancel_keeps_the_provider_slot_until_the_second_post_returns() {
    for quick in [false, true] {
        for fail in [false, true] {
            let mut a = Trial::setup(Mode::BlockedOriginal { fail }, 0).await;
            configure_local(&mut a, "off").await;
            if quick {
                a.input["cosy_auto"]["finish"] = json!("quick");
            } else {
                a.configure(json!({"mode":"smart","analyze":null})).await;
            }
            let id = a.submit().await;
            let pin = source(&a, &id).await;
            a.f.w.test_pipeline(true, pin, None);
            let db = &a.f.w.pool;
            let other = Worker::new(db.clone(), a.f.w.files.clone());
            // Trial starts with an ordinary job paused on the same provider.
            let next: String = sqlx::query_scalar("SELECT id FROM tts_jobs WHERE status='paused'")
                .fetch_one(db)
                .await
                .unwrap();
            let race = a.race.as_ref().unwrap();
            let check = async {
                race.started.wait().await;
                a.f.control(&next, "resume").await;
                a.f.control(&id, "cancel").await;
                race.return_checks.wait().await;
                crate::tts::worker::automatic::wait_for_detector_settlement().await;

                let ready: bool = sqlx::query_scalar(
                    "SELECT n.status='queued' AND n.next_attempt_at_ms IS NULL AND n.slot=j.slot
                     AND p.enabled AND p.health_status IN ('ok','unknown') AND p.max_concurrency=1
                     FROM tts_slots n JOIN tts_slots j ON j.id=? JOIN tts_providers p ON p.id=n.slot
                     WHERE n.id=?",
                )
                .bind(&id)
                .bind(&next)
                .fetch_one(db)
                .await
                .unwrap();
                assert!(ready);
                assert_eq!(
                    other.claim().await.unwrap(),
                    None,
                    "quick={quick} fail={fail}"
                );
                let held: (bool, bool, i64, i64, i64) = sqlx::query_as(
                    "SELECT j.status='running' AND j.control='cancel' AND j.lease_owner=?
                     AND j.lease_expires_at_ms>? AND j.chunks_done=1 AND a.checked=0, a.quick,
                     (SELECT sending FROM tts_job_chunks WHERE job_id=j.id AND ordinal=1),
                     (SELECT count(*) FROM tts_auto_calls WHERE job_id=j.id AND kind IN ('asr','tone')),
                     (SELECT count(result) FROM tts_auto_calls WHERE job_id=j.id)
                     FROM tts_jobs j JOIN tts_auto_jobs a ON j.id=a.job_id WHERE j.id=?")
                    .bind(&a.f.w.id).bind(crate::auth::now_ms()).bind(&id).fetch_one(db).await.unwrap();
                assert_eq!(held, (true, quick, 1, 2, 0));
                race.return_speech.notify_one();
            };
            tokio::time::timeout(std::time::Duration::from_secs(8), async {
                tokio::join!(run(&a, &id, "canceled"), check);
            })
            .await
            .unwrap();
            let clean: bool = sqlx::query_scalar(
                "SELECT lease_owner IS NULL AND lease_expires_at_ms IS NULL AND control IS NULL
                 AND error_code IS NULL AND result_rendition_id IS NULL AND chunks_done=0
                 AND NOT EXISTS(SELECT 1 FROM tts_job_chunks WHERE job_id=?1)
                 AND NOT EXISTS(SELECT 1 FROM audio_renditions) FROM tts_jobs WHERE id=?1",
            )
            .bind(&id)
            .fetch_one(db)
            .await
            .unwrap();
            assert!(clean);
            assert_eq!(a.tts.lock().unwrap().len(), 2);
            assert_eq!(*a.calls.lock().unwrap(), ["asr"]);
            assert_eq!(other.claim().await.unwrap(), Some(next.clone()));
            other.execute(&next).await.unwrap();
            assert_eq!(a.f.status(&next).await, "completed");
            assert!(a.tts.lock().unwrap().len() > 2);
            assert_eq!(a.peak.load(Ordering::SeqCst), 1);
        }
    }
}

#[tokio::test]
async fn smart_inflight_cancel_revocation_and_lease_loss_block_publication() {
    for (mode, status) in [
        (Mode::SmartCancel, "canceled"),
        (Mode::SmartRevoke, "failed"),
        (Mode::SmartLease, "running"),
    ] {
        let (a, id) = smart(mode, true).await;
        run(&a, &id, status).await;
        if mode == Mode::SmartLease {
            a.f.w.recover().await.unwrap();
            run(&a, &id, "paused").await;
            let code: String = sqlx::query_scalar("SELECT error_code FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
            assert_eq!(code, "TTS_UNCERTAIN");
        }
        let saved: (i64, bool) = sqlx::query_as(
            "SELECT chunks_done,result_rendition_id IS NOT NULL FROM tts_jobs WHERE id=?",
        )
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
        assert_eq!(saved, (i64::from(mode != Mode::SmartCancel), false));
        assert_eq!(a.tts.lock().unwrap().len(), 2);
        assert_eq!(a.calls.lock().unwrap().len(), 1);
    }
}

async fn compare_windows(n: usize) {
    for double in [false, true] {
        let (a, id) = smart(Mode::Smart(n), double).await;
        let start = std::time::Instant::now();
        run(&a, &id, "completed").await;
        let elapsed = start.elapsed();
        let depth = if double { 2 } else { 1 };
        verify(&a, &id, n, depth, 0).await;
        let (ms,checks):(i64,i64)=sqlx::query_as("SELECT sum(ms),
            (SELECT count(*) FROM tts_auto_calls WHERE job_id=?1 AND kind IN ('asr','tone') AND result IS NOT NULL)
            FROM decisions")
            .bind(&id).fetch_one(&a.f.w.pool).await.unwrap();
        assert!((2100 * n as i64..2400 * n as i64).contains(&ms));
        assert_eq!(checks, 2 * n as i64);
        assert_eq!(a.calls.lock().unwrap().len(), n);
        eprintln!("synthetic n={n} window={depth} elapsed_ms={} clips_ms={ms} checks={checks} peak_posts=1", elapsed.as_millis());
    }
}

#[tokio::test]
#[ignore = "synthetic speech, local HTTP and FFmpeg for both windows"]
async fn compare_96() {
    compare_windows(96).await;
}

#[tokio::test]
#[ignore = "synthetic speech, local HTTP and FFmpeg for both windows"]
async fn compare_469() {
    compare_windows(469).await;
}

// Keep the long benchmark's manifest checked in ordinary test runs too.
#[tokio::test]
async fn fixture_preserves_469_distinct_packets() {
    let (a, id) = smart(Mode::Smart(469), true).await;
    let (plan, source): (String, String) = sqlx::query_as(
        "SELECT j.planner_json,r.text
        FROM tts_jobs j JOIN section_revisions r ON r.id=j.section_revision_id WHERE j.id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    let policy: crate::tts::planner::Policy = serde_json::from_str(&plan).unwrap();
    let packets = policy.plan(&source).unwrap();
    let script = policy.script(&source).unwrap();
    assert_eq!(packets.len(), 469);
    for (i, (start, end)) in packets.into_iter().enumerate() {
        assert_eq!(
            policy.synthesis(&script, start, end).unwrap(),
            smart_line(i)
        );
    }
}
