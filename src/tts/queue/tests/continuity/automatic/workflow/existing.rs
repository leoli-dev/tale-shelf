use super::*;

async fn check_queue(a: &mut Trial, id: &str, pending: usize, astra: usize, finish: bool) {
    let (code, view) = a.h.call("GET", "/queue", None, Value::Null).await;
    assert_eq!(code, 200, "{view}");
    let row = view["active"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == id)
        .unwrap();
    let summary = &row["automatic"];
    if pending == 0 {
        assert!(summary.get("review_counts").is_none());
    } else {
        assert_eq!(
            summary["review_counts"],
            json!({"pending":pending,"astra":astra,"finish":finish})
        );
    }
    for key in ["passage", "digest", "listen_version", "takes"] {
        assert!(!summary.to_string().contains(key));
    }
}

#[tokio::test]
async fn applying_originals_is_atomic_and_keeps_every_unselected_part() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let path = format!("{PENDING}/{id}/originals");
    let items = a.pending().await;
    let n = items.len();
    assert!(n > 1);
    let body = json!({"selections":selections(&items),"confirm_originals":true});
    let mut stale = body.clone();
    stale["selections"][1]["last_attempt"] = json!(1);
    assert_eq!(a.h.call("POST", &path, None, stale).await.0, 412);
    let mut bad = body.clone();
    bad["selections"][1]["digest"] = json!("0".repeat(64));
    assert_eq!(a.h.call("POST", &path, None, bad).await.0, 404);
    for input in [
        json!({"selections":[],"confirm_originals":true}),
        json!({"selections":selections(&items),"confirm_originals":false}),
        json!({"selections":[body["selections"][0],body["selections"][0]],"confirm_originals":true}),
    ] {
        assert_ne!(a.h.call("POST", &path, None, input).await.0, 200);
    }
    assert_eq!(a.pending().await, items);
    let first = json!({"selections":selections(&items[..1]),"confirm_originals":true});
    assert_eq!(
        a.h.call("POST", &path, None, first.clone()).await.1["status"],
        "paused"
    );
    assert_eq!(a.h.call("POST", &path, None, first).await.0, 404);
    let rest = a.pending().await;
    assert_eq!(rest, items[1..]);
    let rest = json!({"selections":selections(&rest),"confirm_originals":true});
    assert_eq!(
        a.h.call("POST", &path, None, rest).await.1["status"],
        "queued"
    );
    a.run(&id, "completed").await;
    assert_eq!(a.tts.lock().unwrap().len(), n);
}

#[tokio::test]
async fn explicit_listening_after_admin_enablement_uses_only_held_recordings() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let path = format!("{PENDING}/{id}/listen");
    let items = a.pending().await;
    let count = items.len();
    assert!(items[0]["listen_version"].is_null());
    check_queue(&mut a, &id, count, 0, true).await;
    let mut disabled = listen(&items);
    disabled["workflow_version"] = a.input["cosy_auto"]["profile_version"].clone();
    assert_eq!(a.h.call("POST", &path, None, disabled.clone()).await.0, 412);
    a.configure(json!({"listen":"fallback"})).await;
    let items = a.pending().await;
    assert!(items.iter().all(|part| part["current"] == true));
    assert!(items[0]["listen_version"].is_number());
    check_queue(&mut a, &id, count, count, true).await;
    assert_eq!(a.h.call("POST", &path, None, disabled).await.0, 412);
    let body = listen(&items);
    let mut bad = body.clone();
    bad["confirm_openai_audio"] = json!(false);
    assert_ne!(a.h.call("POST", &path, None, bad).await.0, 200);
    let mut stale = body.clone();
    stale["selections"][1]["last_attempt"] = json!(2);
    assert_eq!(a.h.call("POST", &path, None, stale).await.0, 412);
    assert_eq!(a.calls.lock().unwrap().as_slice(), vec!["text"; count]);
    let response = a.h.call("POST", &path, None, body.clone()).await;
    assert_eq!(response.1["status"], "queued", "{response:?}");
    check_queue(&mut a, &id, 0, 0, true).await;
    assert_eq!(a.h.call("POST", &path, None, body).await.0, 404);
    a.run(&id, "completed").await;
    assert_eq!(a.tts.lock().unwrap().len(), count);
    let calls = a.calls.lock().unwrap().clone();
    assert_eq!(calls[count..], vec!["listen"; count]);
    let report =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await
            .1;
    assert_eq!(report["astra_parts"].as_array().unwrap().len(), count);
    assert_eq!(report["choices"][0]["manual"], false);
}

#[tokio::test]
async fn enabling_cloud_listening_never_opts_in_queued_jobs_or_bypasses_a_revocation() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    a.configure(json!({"retake":false,"analyze":analysis()}))
        .await;
    let id = a.submit().await;
    a.configure(json!({"listen":"always"})).await;
    a.run(&id, "paused").await;
    let items = a.pending().await;
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text"]);
    let path = format!("{PENDING}/{id}/listen");
    let body = listen(&items);
    assert_eq!(a.h.call("POST", &path, None, body).await.0, 200);
    sqlx::query(
        "UPDATE reading_models SET enabled=0,shared=0,version=version+1 WHERE service='openai'",
    )
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    a.run(&id, "paused").await;
    let remaining = a.pending().await;
    assert_eq!(items[0]["takes"], remaining[0]["takes"]);
    assert!(remaining[0]["listen_version"].is_null());
    check_queue(&mut a, &id, remaining.len(), 0, false).await;
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text"]);
}

#[tokio::test]
async fn qwen_review_honors_selected_scope_and_switching_off_leaves_manual_choices() {
    for revoke_before_run in [false, true] {
        let mut a = Trial::engine(Mode::Multiple, 0, "qwen3-tts").await;
        a.configure(json!({"retake":false,"analyze":analysis()}))
            .await;
        let id = a.submit().await;
        a.run(&id, "paused").await;
        a.configure(json!({"listen":"suspect"})).await;
        let items = a.pending().await;
        let count = items.len();
        assert!(count > 1);
        let path = format!("{PENDING}/{id}/listen");
        assert_eq!(
            a.h.call("POST", &path, None, listen(&items[..1])).await.0,
            200
        );
        if !revoke_before_run {
            a.run(&id, "paused").await;
            let rest = a.pending().await;
            assert_eq!(rest, items[1..]);
            check_queue(&mut a, &id, count - 1, count - 1, true).await;
        }
        let (_, mut config) = a.h.call("GET", SETTINGS, None, Value::Null).await;
        let etag = format!(
            "\"{}\"",
            config.as_object_mut().unwrap().remove("version").unwrap()
        );
        config["settings"]["listen"] = json!("off");
        assert_eq!(a.h.call("PUT", SETTINGS, Some(&etag), config).await.0, 200);
        if revoke_before_run {
            a.run(&id, "paused").await;
        }
        let rest = a.pending().await;
        let n = usize::from(!revoke_before_run);
        assert_eq!(rest.len(), count - n);
        check_queue(&mut a, &id, count - n, 0, true).await;
        assert!(rest
            .iter()
            .all(|row| row["current"] == true && row["listen_version"].is_null()));
        let originals = json!({"confirm_originals":true,"selections":selections(&rest)});
        assert_eq!(
            a.h.call(
                "POST",
                &format!("{PENDING}/{id}/originals"),
                None,
                originals
            )
            .await
            .0,
            200
        );
        a.run(&id, "completed").await;
        assert_eq!(a.calls.lock().unwrap().len(), count + n);
        assert_eq!(a.tts.lock().unwrap().len(), count);
    }
}

#[tokio::test]
async fn stale_legacy_grant_can_be_reapproved_only_for_a_completed_plan() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    a.configure(json!({"retake":false,"analyze":analysis()}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    a.configure(json!({"listen":"suspect"})).await;
    // Simulate a policy saved with a previous release, before listen_allowed.
    sqlx::query("UPDATE speech_workflow SET valid_from=version")
        .execute(&a.f.w.pool)
        .await
        .unwrap();
    let items = a.pending().await;
    assert_eq!(items[0]["current"], false);
    let path = format!("{PENDING}/{id}/listen");
    let body = listen(&items);
    assert_eq!(a.h.call("POST", &path, None, body.clone()).await.0, 200);
    a.run(&id, "paused").await;
    let item = a.pending().await.remove(0);
    assert_eq!(item["current"], true);
    assert_eq!(item["listen_outcome"], "undecided");
    assert!(item["listen_version"].is_null());
    assert_eq!(a.h.call("POST", &path, None, body).await.0, 412);
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text", "listen"]);
    assert_eq!(a.tts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_later_recording_can_win_after_two_inconclusive_votes() {
    let mut a = Trial::setup(Mode::LastTakeWins, 0).await;
    a.configure(json!({"analyze":analysis(),"limit":2})).await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    a.configure(json!({"listen":"fallback"})).await;
    let items = a.pending().await;
    assert_eq!(items[0]["takes"].as_array().unwrap().len(), 3);
    let path = format!("{PENDING}/{id}/listen");
    assert_eq!(a.h.call("POST", &path, None, listen(&items)).await.0, 200);
    a.run(&id, "completed").await;
    let report =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await
            .1;
    assert_eq!(report["choices"][0]["attempt"], 2);
    assert_eq!(report["astra_parts"], json!([1]));
    assert_eq!(a.tts.lock().unwrap().len(), 3);
    let calls = a.calls.lock().unwrap().clone();
    for key in ["ab", "ba"] {
        assert_eq!(calls.iter().filter(|s| *s == key).count(), 2);
    }
}

#[tokio::test]
async fn connection_failure_preserves_choices_and_needs_a_fresh_owner_action() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    a.configure(json!({"retake":false,"analyze":analysis()}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    a.configure(json!({"listen":"fallback"})).await;
    let items = a.pending().await;
    let path = format!("{PENDING}/{id}/listen");
    assert_eq!(a.h.call("POST", &path, None, listen(&items)).await.0, 200);
    let url = a.url;
    a.url.set_port(0);
    a.run(&id, "paused").await;
    a.url = url;
    let pending = a.pending().await;
    assert_eq!(pending[0]["listen_outcome"], "unavailable");
    check_queue(&mut a, &id, 1, 1, true).await;
    assert_eq!(pending[0]["takes"], items[0]["takes"]);
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text"]);
    assert_eq!(a.h.call("POST", &path, None, listen(&pending)).await.0, 200);
    a.run(&id, "paused").await;
    assert_eq!(a.pending().await[0]["listen_outcome"], "undecided");
    check_queue(&mut a, &id, 1, 0, true).await;
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text", "listen"]);
}

#[tokio::test]
async fn only_a_new_candidate_reopens_an_inconclusive_queue_review() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    a.configure(json!({"retake":false,"analyze":analysis()}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    a.configure(json!({"listen":"fallback"})).await;
    let items = a.pending().await;
    let path = format!("{PENDING}/{id}/listen");
    assert_eq!(a.h.call("POST", &path, None, listen(&items)).await.0, 200);
    a.run(&id, "paused").await;
    check_queue(&mut a, &id, 1, 0, true).await;
    let body = json!({"action":"regenerate","attempt":0,"digest":items[0]["takes"][0]["digest"],
        "confirm_synthesis":true,"remaining":items[0]["remaining"]});
    assert_eq!(
        a.h.call("POST", &format!("{PENDING}/{id}/1"), None, body)
            .await
            .0,
        200
    );
    a.run(&id, "paused").await;
    let fresh = a.pending().await;
    assert_eq!(fresh[0]["takes"].as_array().unwrap().len(), 2);
    assert!(fresh[0]["listen_outcome"].is_null());
    assert!(fresh[0]["listen_version"].is_number());
    check_queue(&mut a, &id, 1, 1, true).await;
    assert_eq!(a.h.call("POST", &path, None, listen(&items)).await.0, 412);
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text", "listen"]);
}

#[tokio::test]
async fn unclear_billing_and_local_rejection_both_leave_a_manual_exit() {
    for blocked in [false, true] {
        let mut a = Trial::setup(Mode::Malformed, 0).await;
        a.configure(json!({"retake":false,"analyze":analysis()}))
            .await;
        let id = a.submit().await;
        a.run(&id, "paused").await;
        if blocked {
            sqlx::query("UPDATE tts_auto_calls SET result=json_set(result,'$.evidence.transcript','numeric') WHERE job_id=? AND kind='candidate'")
                .bind(&id).execute(&a.f.w.pool).await.unwrap();
        }
        a.configure(json!({"listen":"fallback"})).await;
        let items = a.pending().await;
        let path = format!("{PENDING}/{id}/listen");
        let body = listen(&items);
        assert_eq!(a.h.call("POST", &path, None, body.clone()).await.0, 200);
        a.run(&id, "paused").await;
        let item = a.pending().await.remove(0);
        assert_eq!(
            item["listen_outcome"],
            if blocked { "blocked" } else { "interrupted" }
        );
        assert!(item["listen_version"].is_null());
        assert_eq!(item["takes"], items[0]["takes"]);
        check_queue(&mut a, &id, 1, 0, true).await;
        assert_eq!(a.h.call("POST", &path, None, body).await.0, 412);
        let manual = json!({"action":"accept","attempt":0,"digest":item["takes"][0]["digest"]});
        assert_eq!(
            a.h.call("POST", &format!("{PENDING}/{id}/1"), None, manual)
                .await
                .0,
            200
        );
        a.run(&id, "completed").await;
        assert_eq!(a.calls.lock().unwrap().len(), if blocked { 1 } else { 2 });
        assert_eq!(a.tts.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn reverse_order_listening_only_picks_a_consensus_and_never_rebills() {
    for mode in [Mode::Unsure, Mode::Disagree] {
        let mut a = Trial::setup(mode, 0).await;
        a.configure(json!({"analyze":analysis(),"limit":1})).await;
        let id = a.submit().await;
        a.run(&id, "paused").await;
        a.configure(json!({"listen":"always"})).await;
        let items = a.pending().await;
        assert_eq!(items[0]["takes"].as_array().unwrap().len(), 2);
        let path = format!("{PENDING}/{id}/listen");
        let body = listen(&items);
        assert_eq!(a.h.call("POST", &path, None, body.clone()).await.0, 200);
        a.run(
            &id,
            if mode == Mode::Unsure {
                "completed"
            } else {
                "paused"
            },
        )
        .await;
        if mode == Mode::Unsure {
            assert_eq!(a.stats(&id).await, (1, 1, 1, 0));
        } else {
            let item = a.pending().await.remove(0);
            assert_eq!(item["listen_outcome"], "undecided");
            assert!(item["listen_version"].is_null());
            assert_eq!(item["takes"], items[0]["takes"]);
            assert_eq!(a.h.call("POST", &path, None, body).await.0, 412);
        }
        let calls = a.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 4);
        assert!(calls[2..].contains(&"ab".to_owned()) && calls[2..].contains(&"ba".to_owned()));
        assert_eq!(a.tts.lock().unwrap().len(), 2);
    }
}

#[tokio::test]
async fn lenient_requires_real_transcription_and_signal_and_is_pinned_at_enrollment() {
    for strict in [false, true] {
        let mut a = Trial::setup(Mode::Clean, 0).await;
        let addr = a.url;
        let base = format!("http://speech.fixture.invalid:{}/v1", addr.port());
        let hf = json!({"service":"hanziflow","base_url":base,"name":"Detector","model":"hanziflow",
            "max_output_tokens":512,"timeout_seconds":15,"enabled":true,"shared":true,"api_key_action":"keep"});
        assert_eq!(
            a.h.call("POST", "/admin/reading-models", None, hf).await.0,
            201
        );
        sqlx::query("UPDATE stt_settings SET model='gpt-transcribe',endpoint_url=?,enabled=1,generation_quality=1")
            .bind(format!("{base}/audio/transcriptions")).execute(&a.f.w.pool).await.unwrap();
        let default = a.h.call("GET", SETTINGS, None, Value::Null).await.1;
        assert_eq!(default["settings"]["tone_policy"], "lenient");
        let mut settings = json!({"tones":true,"transcribe":true,"retake":false,"acoustic":true});
        if strict {
            settings["tone_policy"] = json!("strict");
        }
        a.configure(settings).await;
        let id = a.submit().await;
        a.configure(json!({"tone_policy":if strict{"lenient"}else{"strict"}}))
            .await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(
                addr,
                a.run(&id, if strict { "paused" } else { "completed" }),
            )
            .await;
        let report =
            a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
                .await
                .1;
        assert_eq!(
            report["tone_notes"],
            if strict { json!([]) } else { json!([1]) }
        );
        if strict {
            assert_eq!(a.pending().await[0]["current"], true);
        }
        assert_eq!(a.calls.lock().unwrap().as_slice(), ["asr"]);
        assert_eq!(a.tts.lock().unwrap().len(), 1);
    }
}
