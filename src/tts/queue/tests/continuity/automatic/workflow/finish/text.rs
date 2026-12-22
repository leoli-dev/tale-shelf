use super::*;
mod pace;

async fn configure_local(a: &mut Trial, listener: &str) {
    with_stt(a).await;
    let url = format!("http://speech.fixture.invalid:{}/v1", a.url.port());
    for service in ["local", "hanziflow"] {
        let mut body = json!({"service":service,"name":service,"base_url":url,"model":service,
            "max_output_tokens":1536,"timeout_seconds":15,"enabled":true,"shared":true,"api_key_action":"keep"});
        if service == "local" {
            body["api_key_action"] = json!("replace");
            body["api_key"] = json!("synthetic-auto-test");
        }
        let saved = a.h.call("POST", "/admin/reading-models", None, body).await;
        assert_eq!(saved.0, 201, "{}", saved.1);
    }
    let p = a
        .configure(
            json!({"listen":listener,"acoustic":true,"transcribe":true,"tones":true,
        "analyze":{"service":"local","model":"local-judge"},"retake":true,"limit":1}),
        )
        .await;
    assert_eq!(p["finish"], "local");
    assert!(p["text_judge"].as_str().unwrap().contains("local-judge"));
}

#[tokio::test]
async fn complete_a_long_held_section_once_without_extending_audio_consent() {
    let mut a = Trial::setup(Mode::LongBatch, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let n = a.tts.lock().unwrap().len();
    assert!(n > 128);
    let mut items = Vec::new();
    let mut path = format!("{PENDING}?job={id}");
    loop {
        let (code, page) = a.h.call("GET", &path, None, Value::Null).await;
        assert_eq!(code, 200);
        items.extend_from_slice(page["items"].as_array().unwrap());
        assert!(items.len() <= n);
        let Some(cursor) = page["next"].as_i64() else {
            break;
        };
        path = format!("{PENDING}?job={id}&after={cursor}");
    }
    assert_eq!(items.len(), n);
    let pending = report(&mut a, &id).await;
    assert_eq!(pending["summary"]["review_counts"]["pending"], n);
    let path = format!("{PENDING}/{id}/finish");
    let mut paid = request(&items, "best");
    paid["listen_parts"] = json!([129]);
    paid["confirm_openai_audio"] = json!(true);
    assert_eq!(a.h.call("POST", &path, None, paid).await.0, 422);
    let grant = request(&items, "text");
    let before = a.calls.lock().unwrap().clone();
    let (code, res) = a.h.call("POST", &path, None, grant).await;
    assert_eq!(code, 200, "{res}");
    a.run(&id, "completed").await;
    let done = report(&mut a, &id).await;
    let mut page = done;
    let mut seen = 0;
    loop {
        let choices = page["choices"].as_array().unwrap();
        assert_eq!(choices.len(), (n - seen).min(128));
        assert_eq!(page["astra_parts"], json!([]));
        for choice in choices {
            seen += 1;
            assert_eq!(choice["part"], seen);
            assert_eq!(choice["finish"], "only");
        }
        let Some(after) = page["next"].as_u64() else {
            break;
        };
        assert_eq!(after, seen as u64);
        assert!(seen < n);
        let (status, next) =
            a.h.call(
                "GET",
                &format!("/jobs/{id}/narration?after={after}"),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, 200);
        page = next;
    }
    assert_eq!(seen, n);
    assert_eq!(a.calls.lock().unwrap().as_slice(), before);
    assert!(a.pending().await.is_empty());
}

#[tokio::test]
async fn text_only_directly_selects_from_three_versions_including_uncertain_ones() {
    for (model, listener) in [("cosyvoice", "off"), ("qwen3-tts", "always")] {
        let mut a = Trial::engine(Mode::LastTakeWins, 0, model).await;
        if listener == "off" {
            // A fully local installation must not need an OpenAI account.
            let deleted = sqlx::query("DELETE FROM reading_models WHERE service='openai'")
                .execute(&a.f.w.pool)
                .await
                .unwrap();
            assert_eq!(deleted.rows_affected(), 1);
        }
        configure_local(&mut a, listener).await;
        let key = if model == "cosyvoice" {
            "cosy_auto"
        } else {
            "narration_auto"
        };
        a.input[key]["finish"] = json!("text");
        let id = a.submit().await;
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "completed"))
            .await;
        assert!(a.pending().await.is_empty());
        let d = report(&mut a, &id).await;
        assert_eq!(d["summary"]["extra_tts"], 1);
        assert_eq!(d["summary"]["finish_tts"], 1);
        assert_eq!(d["summary"]["requests"], 10, "{d}");
        assert_eq!(d["choices"][0]["finish"], "text", "{d}");
        assert_eq!(d["choices"][0]["attempt"], 3);
        assert_eq!(d["choices"][0]["manual"], false);
        assert_eq!(d["astra_parts"], json!([]));
        assert_eq!(a.tts.lock().unwrap().len(), 3);
        assert_eq!(
            a.calls.lock().unwrap().as_slice(),
            [
                "asr",
                "local-judge",
                "asr",
                "local-judge",
                "asr",
                "local-judge",
                "compare"
            ]
        );
        let (n, heard): (i64, i64) = sqlx::query_as(
            "SELECT count(*) FILTER(WHERE kind='tone'),
            count(*) FILTER(WHERE kind IN ('listen','ab','ba')) FROM tts_auto_calls WHERE job_id=?",
        )
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
        assert_eq!((n, heard), (3, 0));
    }
}

#[tokio::test]
async fn missing_optional_listener_keeps_all_offered_choices_usable() {
    for finish in ["text", "local", "best", "manual"] {
        let mut a = Trial::setup(Mode::Clean, 0).await;
        configure_local(&mut a, "always").await;
        sqlx::query("DELETE FROM reading_models WHERE service='openai'")
            .execute(&a.f.w.pool)
            .await
            .unwrap();
        let (code, policy) = a.h.call("GET", "/speech-workflow", None, Value::Null).await;
        assert_eq!(code, 200);
        assert_eq!(policy["ready"], true);
        assert_eq!(policy["listen"], "off");
        assert_eq!(policy["finish"], "local");
        assert!(!policy.to_string().contains("astra"));
        a.input["cosy_auto"]["profile_version"] = policy["version"].clone();
        if finish != "manual" {
            a.input["cosy_auto"]["finish"] = json!(finish);
        }
        let id = a.submit().await;
        let allowed: bool =
            sqlx::query_scalar("SELECT listen_allowed FROM tts_auto_jobs WHERE job_id=?")
                .bind(&id)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        assert!(!allowed);
        crate::stt::TEST_SPEECH_ADDR
            .scope(a.url, a.run(&id, "completed"))
            .await;
        assert_eq!(a.calls.lock().unwrap().as_slice(), ["asr", "local-judge"]);
    }
}

#[tokio::test]
async fn old_job_can_choose_text_instead_of_astra_and_does_not_rebill_on_resume() {
    let mut a = Trial::setup(Mode::LastTakeWins, 0).await;
    configure_local(&mut a, "off").await;
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    a.configure(json!({"listen":"fallback"})).await;
    let parts = a.pending().await;
    assert!(parts[0]["text_judge"]
        .as_str()
        .unwrap()
        .contains("local-judge"));
    let path = format!("{PENDING}/{id}/finish");
    let input = request(&parts, "text");
    let mut invalid = input.clone();
    invalid["listen_parts"] = json!([1]);
    invalid["confirm_openai_audio"] = json!(true);
    assert_ne!(a.h.call("POST", &path, None, invalid).await.0, 200);
    assert_eq!(a.h.call("POST", &path, None, input.clone()).await.0, 200);
    sqlx::query("CREATE TRIGGER pause_after_pick AFTER UPDATE OF winner ON tts_finish_parts
        WHEN NEW.winner IS NOT NULL BEGIN UPDATE tts_jobs SET control='pause' WHERE id=NEW.job_id; END")
        .execute(&a.f.w.pool).await.unwrap();
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    let log = a.calls.lock().unwrap().clone();
    assert_eq!(log.last().map(String::as_str), Some("compare"));
    a.f.control(&id, "resume").await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let done = report(&mut a, &id).await;
    assert_eq!(done["choices"][0]["finish"], "text");
    assert_eq!(done["choices"][0]["attempt"], 3);
    assert_eq!(a.calls.lock().unwrap().as_slice(), log);
    assert_eq!(log.iter().filter(|s| *s == "compare").count(), 1);
    assert!(log
        .iter()
        .all(|s| matches!(s.as_str(), "compare" | "asr" | "local-judge")));
    assert_ne!(a.h.call("POST", &path, None, input).await.0, 200);
}

#[tokio::test]
async fn invalid_text_winner_uses_local_evidence_without_retry_or_listening() {
    let mut a = Trial::setup(Mode::Malformed, 0).await;
    with_stt(&a).await;
    a.configure(
        json!({"transcribe":true,"acoustic":true,"analyze":analysis(),"retake":true,"limit":1}),
    )
    .await;
    a.input["cosy_auto"]["finish"] = json!("text");
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    assert_eq!(d["choices"][0]["finish"], "text_fallback", "{d}");
    assert_eq!(d["choices"][0]["attempt"], 0);
    assert_eq!(
        a.calls.lock().unwrap().as_slice(),
        ["asr", "text", "asr", "text", "compare"]
    );
    assert!(a.pending().await.is_empty());
}

#[tokio::test]
async fn one_available_version_does_not_need_a_paid_comparison() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    a.configure(json!({"acoustic":true,"analyze":analysis(),"retake":false}))
        .await;
    a.input["cosy_auto"]["finish"] = json!("text");
    let id = a.submit().await;
    a.run(&id, "completed").await;
    let d = report(&mut a, &id).await;
    assert_eq!(d["choices"][0]["finish"], "only");
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text"]);
    assert_eq!(a.tts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_retake_is_charged_to_the_same_two_attempt_limit() {
    let mut a = Trial::setup(Mode::UnavailableRetake, 0).await;
    configure_local(&mut a, "off").await;
    a.input["cosy_auto"]["finish"] = json!("text");
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "completed"))
        .await;
    let d = report(&mut a, &id).await;
    assert_eq!(a.tts.lock().unwrap().len(), 3);
    assert_eq!(d["summary"]["extra_tts"], 1);
    assert_eq!(d["summary"]["finish_tts"], 1);
    assert_eq!(d["choices"][0]["attempt"], 3);
    assert_eq!(d["choices"][0]["finish"], "text");
    assert_eq!(
        a.calls.lock().unwrap().as_slice(),
        ["asr", "local-judge", "asr", "local-judge", "compare"]
    );
}

#[tokio::test]
async fn a_disconnected_judge_does_not_hold_or_resubmit_a_completed_candidate_set() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    with_stt(&a).await;
    a.configure(
        json!({"transcribe":true,"acoustic":true,"retake":true,"limit":2,"analyze":analysis()}),
    )
    .await;
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(a.url, a.run(&id, "paused"))
        .await;
    let items = a.pending().await;
    assert_eq!(items[0]["local_retries"], 0);
    let before = a.calls.lock().unwrap().clone();
    let path = format!("{PENDING}/{id}/finish");
    let input = request(&items, "text");
    assert_eq!(a.h.call("POST", &path, None, input.clone()).await.0, 200);
    a.url.set_port(0);
    a.run(&id, "completed").await;
    let d = report(&mut a, &id).await;
    assert_eq!(d["choices"][0]["finish"], "text_fallback", "{d}");
    assert_eq!(a.calls.lock().unwrap().as_slice(), before);
    assert_eq!(a.tts.lock().unwrap().len(), 3);
    assert_ne!(a.h.call("POST", &path, None, input).await.0, 200);
    let reserved: bool = sqlx::query_scalar(
        "SELECT comparison_hash IS NOT NULL AND winner IS NULL
        FROM tts_finish_parts WHERE job_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert!(reserved);
}
