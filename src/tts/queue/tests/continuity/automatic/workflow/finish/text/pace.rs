use super::*;
mod pipeline;

#[tokio::test]
async fn quick_retries_clear_defects_once_and_adopts_a_passing_retake_directly() {
    for (mode, extra, replaced) in [
        (Mode::WeakEvidence, 0, 0),
        (Mode::MissingWords, 1, 0),
        (Mode::FixedWords, 1, 1),
    ] {
        let mut a = Trial::setup(mode, 0).await;
        configure_local(&mut a, "off").await;
        a.configure(json!({"limit":6,"tone_policy":"lenient"}))
            .await;
        a.input["cosy_auto"]["finish"] = json!("quick");
        let id = a.submit().await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "completed"))
            .await;
        let d = report(&mut a, &id).await;
        assert_eq!(d["total"], 1);
        assert_eq!(d["summary"]["repair_limit"], 6);
        assert_eq!(d["summary"]["extra_tts"], extra, "{mode:?}: {d}");
        assert_eq!(d["summary"]["finish_tts"], 0);
        assert_eq!(d["summary"]["replaced"], replaced, "{mode:?}: {d}");
        assert_eq!(d["activity"]["requests"]["analysis"], 0);
        assert_eq!(d["activity"]["requests"]["comparison"], 0);
        assert_eq!(a.tts.lock().unwrap().len(), extra + 1);
        if replaced == 1 {
            assert_eq!(d["choices"][0]["finish"], "local_match");
            assert_eq!(d["choices"][0]["attempt"], 1);
            let grants: i64 =
                sqlx::query_scalar("SELECT count(*) FROM tts_finish_parts WHERE job_id=?")
                    .bind(&id)
                    .fetch_one(&a.f.w.pool)
                    .await
                    .unwrap();
            assert_eq!(grants, 0);
        }
    }
}

#[tokio::test]
async fn unusable_takes_stay_in_review_and_keep_their_send_counts() {
    for (mode, extra) in [("quick", 0), ("text", 1)] {
        let mut a = Trial::setup(Mode::Silent, 0).await;
        configure_local(&mut a, "off").await;
        a.input["cosy_auto"]["finish"] = json!(mode);
        let id = a.submit().await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "paused"))
            .await;
        let d = report(&mut a, &id).await;
        assert_eq!(d["summary"]["phase"], "review");
        assert_eq!(d["summary"]["extra_tts"], 1);
        assert_eq!(d["summary"]["finish_tts"], extra);
        assert_eq!(a.tts.lock().unwrap().len(), 2 + extra);
        assert_eq!(d["summary"]["requests"], 0);
        assert!(d["activity"]["audio_ms"].is_null());
        assert!(d["activity"]["paused_at_ms"].is_null());
        assert_eq!(a.pending().await.len(), 1);
    }
}

#[tokio::test]
async fn pace_migration_preserves_legacy_grants_and_counts_only_reserved_work() {
    use sqlx::{Connection, Executor};
    let mut c = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    for m in crate::db::MIGRATOR.iter().filter(|m| m.version <= 45) {
        c.execute(m.sql.as_ref()).await.unwrap();
    }
    c.execute("PRAGMA foreign_keys=OFF;
        INSERT INTO tts_auto_jobs(job_id,profile_id,profile_version,provider_version,repair_limit,finish_mode)
          VALUES('j','site-workflow',1,1,1,'text');
        PRAGMA foreign_keys=ON;
        INSERT INTO tts_finish_parts VALUES('j',705,3,2,1,hex(zeroblob(32)),NULL);
        INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint)
          VALUES('j',705,3,'synthesis','partial'),('j',700,3,'synthesis','manual');")
        .await.unwrap();
    let m = crate::db::MIGRATOR
        .iter()
        .find(|m| m.version == 46)
        .unwrap();
    c.execute(m.sql.as_ref()).await.unwrap();
    let counts =
        "SELECT finish_mode,quick,finish_tts,comparisons FROM tts_auto_jobs WHERE job_id='j'";
    let old: (String, bool, i64, i64) = sqlx::query_as(counts).fetch_one(&mut c).await.unwrap();
    assert_eq!(old, ("text".into(), false, 1, 1));
    c.execute(
        "INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint)
        VALUES('j',705,4,'synthesis','next'),('j',701,3,'synthesis','another-manual');
        UPDATE tts_finish_parts SET winner=3;
        DELETE FROM tts_finish_parts;",
    )
    .await
    .unwrap();
    let new: (String, bool, i64, i64) = sqlx::query_as(counts).fetch_one(&mut c).await.unwrap();
    assert_eq!(new, ("text".into(), false, 2, 1));
}

#[tokio::test]
async fn quick_batch_detector_failure_preserves_next_original_and_other_check() {
    let mut a = Trial::setup(Mode::DetectorFailure, 0).await;
    a.f.w.test_pipeline(true, String::new(), None);
    configure_local(&mut a, "off").await;
    a.configure(json!({"mode":"required"})).await;
    a.input["cosy_auto"]["finish"] = json!("quick");
    let id = submit_long_batch(&a).await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    let (done, pending, phones): (i64,i64,i64) = sqlx::query_as(
        "SELECT count(*) FILTER(WHERE status='done'),sum(sending),
            (SELECT count(*) FROM tts_auto_calls WHERE job_id=?1 AND kind='tone' AND result IS NOT NULL)
         FROM tts_job_chunks WHERE job_id=?1")
        .bind(&id).fetch_one(&a.f.w.pool).await.unwrap();
    assert_eq!((done, pending, phones), (2, 0, 1));
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    assert!(report(&mut a, &id).await["activity"]["paused_at_ms"].is_null());
    a.f.control(&id, "resume").await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    let n = d["total"].as_u64().unwrap() as usize;
    assert_eq!(d["summary"]["quick"], true);
    assert_eq!(a.tts.lock().unwrap().len(), n + 1);
    assert_eq!(a.calls.lock().unwrap().len(), n + 2);
    assert_eq!(d["activity"]["requests"]["tone"], n + 1);
    assert_eq!(d["summary"]["finish_tts"], 0);
}

#[tokio::test]
async fn quick_qwen_split_during_checks_drains_in_order() {
    for double in [false, true] {
        let mut a = Trial::engine(Mode::OverlapSplit, 0, "qwen3-tts").await;
        a.f.w.test_pipeline(double, String::new(), None);
        configure_local(&mut a, "off").await;
        a.input["narration_auto"]["finish"] = json!("quick");
        let id = a.submit().await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "completed"))
            .await;
        let d = report(&mut a, &id).await;
        let n = d["total"].as_u64().unwrap() as usize;
        assert_eq!(d["summary"]["checked"], n);
        assert_eq!(d["summary"]["extra_tts"], 1);
        assert_eq!(d["summary"]["finish_tts"], 0);
        let posts = a.tts.lock().unwrap();
        assert_eq!(n, 9);
        assert_eq!(posts.len(), n + 2);
        let (parent, retry) = if double { (1, 2) } else { (2, 1) };
        assert_eq!(posts[parent]["input"], SPLIT_LINE);
        assert_eq!(posts[retry]["input"], posts[0]["input"]);
        assert_eq!(
            posts[3]["input"].as_str().unwrap().to_owned() + posts[4]["input"].as_str().unwrap(),
            SPLIT_LINE
        );
        assert!(d["activity"]["audio_ms"].as_u64().unwrap() > 0);
    }
}

#[tokio::test]
async fn quick_pause_between_dispatches_defers_checks_until_the_original_settles() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    a.f.w.test_pipeline(true, String::new(), None);
    configure_local(&mut a, "off").await;
    a.input["cosy_auto"]["finish"] = json!("quick");
    let id = a.submit().await;
    sqlx::query("CREATE TRIGGER pause_after_reservation AFTER UPDATE OF sending ON tts_job_chunks
        WHEN NEW.ordinal=1 AND NEW.sending=1 BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END")
        .execute(&a.f.w.pool).await.unwrap();
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    assert!(a.calls.lock().unwrap().is_empty());
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    let saved: (i64,i64)=sqlx::query_as("SELECT count(*) FILTER(WHERE status='done'),sum(sending) FROM tts_job_chunks WHERE job_id=?")
        .bind(&id).fetch_one(&a.f.w.pool).await.unwrap();
    assert_eq!(saved, (2, 0));
    a.f.control(&id, "resume").await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    assert_eq!(
        a.tts.lock().unwrap().len(),
        (d["total"].as_u64().unwrap() + d["summary"]["extra_tts"].as_u64().unwrap()) as usize
    );
}

// Exercise the real worker and encoder with synthetic speech and local HTTP
// peers. Timing here measures the application, not inference on a user's GPU.
#[tokio::test]
#[ignore = "full-length synthetic narration with 469 short paragraphs"]
async fn quick_narration_12398_scalars_469_paragraphs() {
    let mut a = Trial::setup(Mode::Pace, 0).await;
    configure_local(&mut a, "off").await;
    let route = json!({"service":"local","model":"local-plan"});
    a.configure(json!({"mode":"required","segment":route,"annotate":route}))
        .await;
    a.input["cosy_auto"]["finish"] = json!("quick");
    let start = std::time::Instant::now();
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    let audio = d["activity"]["audio_ms"].as_u64().unwrap();
    eprintln!(
        "synthetic audio {audio} ms, elapsed {:?}, {:?}",
        start.elapsed(),
        d["activity"]["requests"]
    );
    assert_eq!(d["total"], 469);
    assert_eq!(d["summary"]["checked"], 469);
    assert_eq!(d["summary"]["extra_tts"], 1);
    assert_eq!(d["summary"]["finish_tts"], 0);
    assert_eq!(d["summary"]["requests"], 942);
    assert_eq!(
        d["activity"]["requests"],
        json!({"planning":2,"asr":470,"tone":470,"analysis":0,"comparison":0,"listening":0})
    );
    let (parts, chars, renditions):(i64,i64,i64) = sqlx::query_as(
        "SELECT chunks_total,length(r.text),(SELECT count(*) FROM audio_renditions WHERE id=j.result_rendition_id)
         FROM tts_jobs j JOIN section_revisions r ON r.id=j.section_revision_id WHERE j.id=?")
        .bind(&id).fetch_one(&a.f.w.pool).await.unwrap();
    assert_eq!((parts, chars, renditions), (469, 12_398, 1));
    assert_eq!(a.tts.lock().unwrap().len(), 470);
    assert!((2_400_000..2_800_000).contains(&audio));
    if std::env::var_os("TALESHELF_TEST_REALTIME").is_some() {
        assert!(start.elapsed().as_millis() * 2 <= u128::from(audio) * 3);
    }
    assert!(a.pending().await.is_empty());
}

#[tokio::test]
async fn remaining_requests_deduct_each_reservation_without_double_counting() {
    let mut a = Trial::setup(Mode::LastTakeWins, 0).await;
    configure_local(&mut a, "off").await;
    a.input["cosy_auto"]["finish"] = json!("text");
    let id = a.submit().await;
    sqlx::query(
        "CREATE TRIGGER pause_before_retake AFTER UPDATE OF phase ON tts_auto_jobs
        WHEN NEW.phase='finishing' AND OLD.phase!='finishing'
        BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER pause_each_retake_call AFTER INSERT ON tts_auto_calls
        WHEN NEW.kind IN ('synthesis','asr','tone','analysis') AND NEW.attempt=3
        BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    for (tts, requests) in [(1, 4), (0, 4), (0, 3), (0, 2), (0, 1)] {
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "paused"))
            .await;
        let d = report(&mut a, &id).await;
        assert_eq!(
            d["activity"]["remaining_max"],
            json!({"tts":tts,"requests":requests}),
            "{d}"
        );
        assert_eq!(d["summary"]["requests"].as_i64().unwrap() + requests, 10);
        assert_eq!(d["summary"]["finish_tts"].as_i64().unwrap() + tts, 1);
        a.f.control(&id, "resume").await;
    }
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    assert!(d["activity"]["remaining_max"].is_null());
    assert_eq!(d["summary"]["requests"], 10);
    assert_eq!(a.tts.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn paused_finish_owner_can_keep_checked_audio_or_choose_manually_without_new_calls() {
    for action in ["existing", "review"] {
        let mut a = Trial::setup(Mode::LastTakeWins, 0).await;
        configure_local(&mut a, "off").await;
        a.input["cosy_auto"]["finish"] = json!("text");
        let id = a.submit().await;
        let path = format!("/jobs/{id}/narration/resolve");
        sqlx::query("CREATE TRIGGER pause_at_comparison AFTER UPDATE OF winner ON tts_finish_parts
            WHEN NEW.winner IS NOT NULL BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END")
            .execute(&a.f.w.pool).await.unwrap();
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "paused"))
            .await;
        let paused = report(&mut a, &id).await;
        let activity = &paused["activity"];
        assert_eq!(activity["status"], "paused");
        assert!(activity["parts_ms"].as_i64().unwrap() > 0);
        assert!(activity["audio_ms"].is_null());
        assert_eq!(activity["remaining_max"], json!({"tts":0,"requests":0}));
        assert_eq!(
            activity["requests"],
            json!({"planning":0,"asr":3,"tone":3,"analysis":3,"listening":0,"comparison":1})
        );
        assert_eq!(
            paused["summary"]["finishing"],
            json!({"scheduled":1,"remaining":1,"held":1})
        );
        let stamp = activity["paused_at_ms"].as_i64().unwrap();
        let input = json!({"confirm":true,"action":action,"remaining":1,"paused_at_ms":stamp});
        for (k, v) in [
            ("confirm", json!(false)),
            ("action", json!("text")),
            ("remaining", json!(2)),
            ("paused_at_ms", json!(stamp - 1)),
        ] {
            let mut bad = input.clone();
            bad[k] = v;
            assert_ne!(a.h.call("POST", &path, None, bad).await.0, 200);
        }
        let mut db = a.f.w.pool.acquire().await.unwrap();
        assert!(
            crate::tts::queue::pending::paused_at(&mut db, "other-user", &id)
                .await
                .unwrap()
                .is_none()
        );
        drop(db);
        for code in ["AUTO_UNCERTAIN", "TTS_UNCERTAIN", "MEDIA_STAGE"] {
            sqlx::query("UPDATE tts_jobs SET error_code=? WHERE id=?")
                .bind(code)
                .bind(&id)
                .execute(&a.f.w.pool)
                .await
                .unwrap();
            assert_eq!(a.h.call("POST", &path, None, input.clone()).await.0, 412);
            assert!(report(&mut a, &id).await["activity"]["paused_at_ms"].is_null());
        }
        sqlx::query("UPDATE tts_jobs SET error_code=NULL WHERE id=?")
            .bind(&id)
            .execute(&a.f.w.pool)
            .await
            .unwrap();
        let before = a.calls.lock().unwrap().clone();
        let (code, res) = a.h.call("POST", &path, None, input.clone()).await;
        assert_eq!(code, 200, "{res}");
        assert_eq!(a.h.call("POST", &path, None, input).await.0, 412);
        if action == "review" {
            assert_eq!(res["status"], "paused");
            let held = a.pending().await;
            let choices = held[0]["takes"].as_array().unwrap();
            assert_eq!(choices.len(), 3);
            let pick = json!({"action":"accept","attempt":1,"digest":choices[1]["digest"]});
            assert_eq!(
                a.h.call("POST", &format!("{PENDING}/{id}/1"), None, pick)
                    .await
                    .0,
                200
            );
        } else {
            assert_eq!(res["status"], "queued");
        }
        a.run(&id, "completed").await;
        let done = report(&mut a, &id).await;
        assert_eq!(done["activity"]["requests"], activity["requests"]);
        assert!(done["activity"]["parts_ms"].is_null());
        assert!(done["activity"]["audio_ms"].as_i64().unwrap() > 0);
        assert_eq!(done["summary"]["finish_tts"], 1);
        assert_eq!(done["summary"]["requests"], 10);
        assert_eq!(done["choices"][0]["manual"], action == "review");
        if action == "review" {
            assert_eq!(done["choices"][0]["attempt"], 1);
        }
        assert_eq!(a.tts.lock().unwrap().len(), 3);
        assert_eq!(*a.calls.lock().unwrap(), before);
        assert!(a.pending().await.is_empty());
    }
}

#[tokio::test]
async fn paused_finish_does_not_expand_partial_authorization_or_replace_a_decision() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let items = a.pending().await;
    assert!(items.len() >= 3);
    let finish = format!("{PENDING}/{id}/finish");
    assert_ne!(
        a.h.call("POST", &finish, None, request(&items[..2], "quick"))
            .await
            .0,
        200
    );
    assert_eq!(
        a.h.call("POST", &finish, None, request(&items[..2], "best"))
            .await
            .0,
        200
    );
    sqlx::query("CREATE TRIGGER pause_after_first AFTER INSERT ON tts_auto_calls
        WHEN NEW.kind='decision' AND NEW.ordinal=0 BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END")
        .execute(&a.f.w.pool).await.unwrap();
    a.run(&id, "paused").await;
    let paused = report(&mut a, &id).await;
    assert_eq!(
        paused["summary"]["finishing"],
        json!({"scheduled":2,"remaining":1,"held":items.len()-1})
    );
    let path = format!("/jobs/{id}/narration/resolve");
    let body = json!({"confirm":true,"action":"existing","remaining":1,"paused_at_ms":paused["activity"]["paused_at_ms"]});
    assert_eq!(a.h.call("POST", &path, None, body).await.0, 200);
    a.run(&id, "paused").await;
    let held = a.pending().await;
    assert_eq!(held, items[2..]);
    let later = report(&mut a, &id).await;
    assert_eq!(later["choices"][0], paused["choices"][0]);
    assert_eq!(
        later["summary"]["review_counts"]["pending"],
        items.len() - 2
    );
}

#[tokio::test]
async fn quick_narration_overlaps_local_checks_and_honors_one_section_allowance() {
    let mut a = Trial::setup(Mode::ParallelChecks, 0).await;
    a.f.w.test_pipeline(true, String::new(), None);
    configure_local(&mut a, "off").await;
    let (_, policy) = a.h.call("GET", "/speech-workflow", None, Value::Null).await;
    assert!(policy["steps"].to_string().contains("local-judge"));
    let quick = &policy["quick_steps"];
    assert!(quick.to_string().contains("HanziFlow"));
    assert!(!quick.to_string().contains("local-judge"));
    a.input["cosy_auto"]["finish"] = json!("quick");
    let id = a.submit().await;
    sqlx::query(
        "CREATE TRIGGER pause_during_checks AFTER UPDATE OF result ON tts_auto_calls
        WHEN NEW.kind IN ('asr','tone') AND NEW.ordinal=0 AND NEW.attempt=0
        BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    let settled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tts_auto_calls WHERE job_id=?
        AND kind IN ('asr','tone') AND result IS NOT NULL",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(settled, 2);
    let originals: (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER(WHERE status='done'),sum(sending)
        FROM tts_job_chunks WHERE job_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(originals, (2, 0));
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    a.f.control(&id, "resume").await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    let n = d["total"].as_u64().unwrap() as usize;
    assert!(n > 1, "{d}");
    assert_eq!(d["summary"]["checked"], n);
    assert_eq!(d["summary"]["extra_tts"], 1);
    assert_eq!(d["summary"]["finish_tts"], 0);
    assert_eq!(d["summary"]["requests"], 2 * (n + 1));
    assert_eq!(d["choices"].as_array().unwrap().len(), n);
    assert!(d["choices"].as_array().unwrap()[1..]
        .iter()
        .all(|c| c["finish"] == "only"));
    assert_eq!(a.tts.lock().unwrap().len(), n + 1);
    assert_eq!(*a.calls.lock().unwrap(), vec!["asr"; n + 1]);
}

#[tokio::test]
async fn quick_narration_requires_the_local_checks_and_never_disables_a_listener() {
    for listener in ["always", "off"] {
        let mut a = Trial::setup(Mode::Clean, 0).await;
        if listener == "always" {
            configure_local(&mut a, listener).await;
        } else {
            a.configure(json!({"retake":true,"acoustic":true,"analyze":analysis()}))
                .await;
        }
        let (_, policy) = a.h.call("GET", "/speech-workflow", None, Value::Null).await;
        assert!(policy["quick_steps"].is_null());
        a.input["cosy_auto"]["finish"] = json!("quick");
        let path = format!("/sections/{}/generate", a.section);
        let (status, _) =
            a.h.planner_post(&path, &a.input, "bad-quick", a.header)
                .await;
        assert_ne!(status, 201);
        assert!(a.calls.lock().unwrap().is_empty());
        assert!(a.tts.lock().unwrap().is_empty());
    }
}
