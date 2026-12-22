use super::*;

pub(super) fn request(items: &[Value], mode: &str) -> Value {
    json!({"selections":selections(items),"workflow_version":items[0]["finish_version"],"mode":mode,"confirm_finish":true})
}
async fn report(a: &mut Trial, id: &str) -> Value {
    let (code, v) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(code, 200, "{v}");
    v
}

#[tokio::test]
async fn finish_old_solo_decisions_and_skipped_parts_without_another_cloud_call() {
    for (model, blocked) in [("cosyvoice", false), ("qwen3-tts", true)] {
        let mut a = Trial::engine(Mode::Unsure, 0, model).await;
        a.configure(json!({"analyze":analysis(),"retake":false}))
            .await;
        let id = a.submit().await;
        a.run(&id, "paused").await;
        if blocked {
            sqlx::query("UPDATE tts_auto_calls SET result=json_set(result,'$.evidence.transcript','missing') WHERE job_id=? AND kind='candidate'")
                .bind(&id).execute(&a.f.w.pool).await.unwrap();
        }
        a.configure(json!({"listen":"fallback"})).await;
        let original = a.pending().await;
        assert_eq!(
            a.h.call(
                "POST",
                &format!("{PENDING}/{id}/listen"),
                None,
                listen(&original)
            )
            .await
            .0,
            200
        );
        a.run(&id, "paused").await;
        let items = a.pending().await;
        let before = report(&mut a, &id).await;
        assert_eq!(
            before["listen_pending"][0]["outcome"],
            if blocked { "blocked" } else { "undecided" }
        );
        if blocked {
            assert!(items[0]["original_finding"].is_null())
        } else {
            assert_eq!(
                items[0]["original_finding"],
                json!({"fault":"pronunciation","confidence":"medium"})
            )
        }
        let path = format!("{PENDING}/{id}/finish");
        let body = request(&items, "best");
        let calls = a.calls.lock().unwrap().clone();
        for (key, val) in [
            ("confirm_finish", json!(false)),
            ("workflow_version", json!(0)),
            ("mode", json!("local")),
            ("listen_parts", json!([1])),
            ("confirm_openai_audio", json!(true)),
        ] {
            let mut bad = body.clone();
            bad[key] = val;
            assert_ne!(a.h.call("POST", &path, None, bad).await.0, 200);
        }
        let mut duplicate = body.clone();
        duplicate["listen_parts"] = json!([1]);
        duplicate["confirm_openai_audio"] = json!(true);
        assert_eq!(a.h.call("POST", &path, None, duplicate).await.0, 412);
        assert_eq!(a.pending().await, items);
        let scheduled = a.h.call("POST", &path, None, body.clone()).await;
        assert_eq!(scheduled.1["status"], "queued", "{scheduled:?}");
        assert_ne!(a.h.call("POST", &path, None, body.clone()).await.0, 200);
        a.run(&id, "completed").await;
        assert_ne!(a.h.call("POST", &path, None, body).await.0, 200);
        let finished = report(&mut a, &id).await;
        assert_eq!(finished["choices"][0]["finish"], "only");
        assert_eq!(finished["choices"][0]["manual"], false);
        assert_eq!(finished["astra_parts"], json!([]));
        assert_eq!(finished["listen_pending"], json!([]));
        assert_eq!(a.tts.lock().unwrap().len(), 1);
        assert_eq!(a.calls.lock().unwrap().as_slice(), calls);
    }
}

#[tokio::test]
async fn auto_finish_after_one_grant_uses_only_the_requested_listener_subset() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    a.configure(json!({"listen":"fallback"})).await;
    let items = a.pending().await;
    assert!(items.len() > 1);
    let mut input = request(&items, "best");
    let path = format!("{PENDING}/{id}/finish");
    input["confirm_openai_audio"] = json!(true);
    for parts in [json!([1, 1]), json!([129]), json!([])] {
        input["listen_parts"] = parts;
        assert_ne!(a.h.call("POST", &path, None, input.clone()).await.0, 200);
    }
    input["listen_parts"] = json!([items[0]["part"]]);
    let mut stale = input.clone();
    stale["selections"][1]["last_attempt"] = json!(1);
    assert_eq!(a.h.call("POST", &path, None, stale).await.0, 412);
    assert_eq!(a.pending().await, items);
    assert_eq!(a.h.call("POST", &path, None, input).await.0, 200);
    a.run(&id, "completed").await;
    let done = report(&mut a, &id).await;
    assert_eq!(done["astra_parts"], json!([1]));
    assert!(done["choices"][0].get("finish").is_none());
    assert_eq!(done["choices"][1]["finish"], "only");
    assert_eq!(
        a.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|x| *x == "listen")
            .count(),
        1
    );
}

#[tokio::test]
async fn enabled_astra_on_new_jobs_can_finish_with_no_human_votes() {
    for model in ["cosyvoice", "qwen3-tts"] {
        let mut a = Trial::engine(Mode::Unsure, 0, model).await;
        let p = a.configure(json!({"listen":"always","retake":false})).await;
        assert_eq!(p["finish"], "best");
        let key = if model == "cosyvoice" {
            "cosy_auto"
        } else {
            "narration_auto"
        };
        a.input[key]["finish"] = json!("best");
        let id = a.submit().await;
        a.run(&id, "completed").await;
        let d = report(&mut a, &id).await;
        assert_eq!(d["choices"][0]["finish"], "only", "{d}");
        assert!(a.pending().await.is_empty());
        assert_eq!(a.calls.lock().unwrap().as_slice(), ["listen"]);
    }
}

async fn with_stt(a: &Trial) {
    sqlx::query("UPDATE stt_settings SET model='gpt-transcribe',endpoint_url=?,enabled=1,generation_quality=1")
        .bind(format!("http://speech.fixture.invalid:{}/v1/audio/transcriptions",a.url.port())).execute(&a.f.w.pool).await.unwrap();
}

#[tokio::test]
async fn scoped_local_repair_does_not_call_cloud_again_and_stops_on_clean_audio() {
    for (model, mode) in [
        ("cosyvoice", Mode::LastTakeWins),
        ("qwen3-tts", Mode::LastTakeWins),
        ("cosyvoice", Mode::Unsure),
    ] {
        let mut a = Trial::engine(mode, 0, model).await;
        with_stt(&a).await;
        a.configure(json!({"transcribe":true,"analyze":analysis(),"retake":true,"limit":1}))
            .await;
        let id = a.submit().await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "paused"))
            .await;
        a.configure(json!({"listen":"fallback"})).await;
        let items = a.pending().await;
        assert_eq!(items[0]["finish"], "local");
        assert_eq!(items[0]["local_retries"], 1);
        let old = a.calls.lock().unwrap().clone();
        let input = request(&items, "local");
        let path = format!("{PENDING}/{id}/finish");
        assert_eq!(a.h.call("POST", &path, None, input).await.0, 200);
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "completed"))
            .await;
        let d = report(&mut a, &id).await;
        let extra = d["summary"]["finish_tts"].as_u64().unwrap();
        assert_eq!(extra, 1, "{d}");
        assert_eq!(d["summary"]["extra_tts"], 1);
        assert_eq!(a.tts.lock().unwrap().len(), 2 + extra as usize);
        let calls = a.calls.lock().unwrap().clone();
        assert!(calls[old.len()..].iter().all(|c| c == "asr"), "{calls:?}");
        if mode == Mode::LastTakeWins {
            assert_eq!(extra, 1);
            assert_eq!(calls[old.len()..], ["asr"]);
            assert_eq!(d["choices"][0]["finish"], "local_match", "{d}");
            assert_eq!(d["choices"][0]["attempt"], 3);
        } else {
            assert_eq!(extra, 1);
            assert_eq!(calls.len(), old.len());
            assert_eq!(d["choices"][0]["finish"], "best");
        }
    }
}

#[tokio::test]
async fn new_local_retries_are_capped_per_segment_including_the_first_pass() {
    for (listen, limit) in [("fallback", 1), ("suspect", 2), ("always", 6)] {
        let mut a = Trial::setup(Mode::Unsure, 0).await;
        with_stt(&a).await;
        let hf = json!({"service":"hanziflow","base_url":format!("http://speech.fixture.invalid:{}/v1",a.url.port()),
          "name":"Detector","model":"hanziflow","max_output_tokens":512,"timeout_seconds":15,
          "enabled":true,"shared":true,"api_key_action":"keep"});
        assert_eq!(
            a.h.call("POST", "/admin/reading-models", None, hf).await.0,
            201
        );
        let p = a
            .configure(json!({"listen":listen,"transcribe":true,"tones":true,
          "tone_policy":"strict","retake":true,"analyze":analysis(),"limit":limit}))
            .await;
        assert_eq!(p["finish"], "local");
        a.input["cosy_auto"]["finish"] = json!("local");
        let id = a.submit().await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "completed"))
            .await;
        let done = report(&mut a, &id).await;
        let calls = a.calls.lock().unwrap().clone();
        assert_eq!(
            calls.iter().filter(|x| *x == "listen").count(),
            1,
            "{calls:?}"
        );
        assert_eq!(
            calls.iter().filter(|x| *x == "text").count(),
            1,
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|c| matches!(c.as_str(), "listen" | "asr" | "text")),
            "{calls:?}"
        );
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tts_auto_calls WHERE job_id=? AND kind='tone' AND attempt>0",
        )
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
        assert!(count >= 1, "{calls:?}");
        assert_eq!(a.tts.lock().unwrap().len(), 3, "{done}");
        let summary = &done["summary"];
        assert_eq!(summary["extra_tts"], limit.min(2));
        assert_eq!(summary["finish_tts"], 2 - limit.min(2));
        assert_eq!(done["choices"][0]["finish"], "best", "{done}");
        assert!(a.pending().await.is_empty());
    }
}

#[tokio::test]
async fn locally_approved_problem_parts_with_no_prior_retake_get_two_each() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    with_stt(&a).await;
    a.configure(json!({"transcribe":true,"analyze":analysis(),"retake":true,"limit":1}))
        .await;
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    a.configure(json!({"listen":"fallback"})).await;
    let items = a.pending().await;
    assert!(items.len() >= 2);
    assert_eq!(items[0]["local_retries"], 1);
    assert!(items[1..].iter().all(|p| p["local_retries"] == 2));
    let path = format!("{PENDING}/{id}/finish");
    let old = a.calls.lock().unwrap().clone();
    let post = request(&items, "local");
    assert_eq!(a.h.call("POST", &path, None, post).await.0, 200);
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let done = report(&mut a, &id).await;
    assert_eq!(done["summary"]["finish_tts"], 2 * items.len() - 1, "{done}");
    assert_eq!(a.tts.lock().unwrap().len(), 3 * items.len());
    assert_eq!(a.calls.lock().unwrap().as_slice(), old);
    assert!(a.pending().await.is_empty());
}

#[tokio::test]
async fn only_a_separate_completion_grant_can_outlive_a_listener_error_never_a_revocation() {
    for (mode, revoke) in [
        (Mode::Multiple, false),
        (Mode::Malformed, false),
        (Mode::Multiple, true),
    ] {
        let mut a = Trial::setup(mode, 0).await;
        a.configure(json!({"retake":false,"analyze":analysis()}))
            .await;
        let id = a.submit().await;
        a.run(&id, "paused").await;
        a.configure(json!({"listen":"fallback"})).await;
        let items = a.pending().await;
        let mut input = request(&items, "best");
        let path = format!("{PENDING}/{id}/finish");
        input["listen_parts"] = json!(items.iter().map(|p| &p["part"]).collect::<Vec<_>>());
        input["confirm_openai_audio"] = json!(true);
        assert_eq!(a.h.call("POST", &path, None, input).await.0, 200);
        if revoke {
            let (_, mut cfg) = a.h.call("GET", SETTINGS, None, Value::Null).await;
            let etag = format!(
                "\"{}\"",
                cfg.as_object_mut().unwrap().remove("version").unwrap()
            );
            cfg["settings"]["listen"] = json!("off");
            assert_eq!(a.h.call("PUT", SETTINGS, Some(&etag), cfg).await.0, 200);
            a.run(&id, "paused").await;
            assert_eq!(a.pending().await.len(), items.len());
            let pending: i64 =
                sqlx::query_scalar("SELECT count(*) FROM tts_finish_parts WHERE job_id=?")
                    .bind(&id)
                    .fetch_one(&a.f.w.pool)
                    .await
                    .unwrap();
            assert_eq!(pending, 0);
        } else {
            if mode == Mode::Multiple {
                a.url.set_port(0);
            }
            a.run(&id, "completed").await;
            assert!(a.pending().await.is_empty());
            let done = report(&mut a, &id).await;
            assert_eq!(done["astra_parts"], json!([]));
            assert_eq!(done["choices"].as_array().unwrap().len(), items.len());
        }
        let calls = a.calls.lock().unwrap().clone();
        assert_eq!(
            calls.iter().filter(|x| *x == "listen").count(),
            usize::from(mode == Mode::Malformed)
        );
        assert_eq!(a.tts.lock().unwrap().len(), items.len());
    }
}

#[tokio::test]
async fn resuming_after_a_saved_local_candidate_never_resends_or_repeats_its_checks() {
    let mut a = Trial::engine(Mode::LastTakeWins, 0, "qwen3-tts").await;
    with_stt(&a).await;
    a.configure(json!({"transcribe":true,"analyze":analysis(),"retake":true,"limit":1}))
        .await;
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    let parts = a.pending().await;
    let path = format!("{PENDING}/{id}/finish");
    assert_eq!(
        a.h.call("POST", &path, None, request(&parts, "local"))
            .await
            .0,
        200
    );
    sqlx::query(
        "CREATE TRIGGER pause_after_local AFTER INSERT ON tts_auto_calls
        WHEN NEW.kind='candidate' AND NEW.attempt=3
        BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    let history = a.calls.lock().unwrap().clone();
    assert_eq!(a.tts.lock().unwrap().len(), 3);
    a.f.control(&id, "resume").await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    assert_eq!(history, a.calls.lock().unwrap().clone());
    assert_eq!(a.tts.lock().unwrap().len(), 3);
    let d = report(&mut a, &id).await;
    assert_eq!(d["choices"][0]["finish"], "local_match");
    assert_eq!(d["summary"]["finish_tts"], 1);
}

#[tokio::test]
async fn a_clean_first_retake_short_circuits_the_local_budget_on_a_new_job() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    with_stt(&a).await;
    a.configure(
        json!({"listen":"always","transcribe":true,"analyze":analysis(),"retake":true,"limit":2}),
    )
    .await;
    a.input["cosy_auto"]["finish"] = json!("local");
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    assert_eq!(d["choices"][0]["finish"], "local_match");
    assert_eq!(d["summary"]["extra_tts"], 1);
    assert_eq!(d["summary"]["finish_tts"], 0);
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    assert_eq!(
        a.calls.lock().unwrap().as_slice(),
        ["asr", "text", "listen", "asr"]
    );
}

mod text;
