use super::*;

#[tokio::test]
async fn automatic_retake_keeps_the_engine_voice_and_supported_controls() {
    for model in ["qwen3-tts", "moss-tts-nano", "omnivoice", "indextts2"] {
        let mut a = Trial::engine(Mode::Repair, 1, model).await;
        let id = a.submit().await;
        a.run(&id, "completed").await;
        assert_eq!(a.stats(&id).await, (1, 1, 1, 0), "{model}");
        let packets = a.tts.lock().unwrap().clone();
        assert_eq!(packets.len(), 2);
        for packet in &packets {
            assert_eq!(packet["model"], model);
            assert_eq!(packet["voice"], "named");
            assert_eq!(packet["input"], LINE);
            assert!(!packet["input"].as_str().unwrap().contains('['));
            if model == "qwen3-tts" {
                assert_eq!(packet["speed"], 1.0);
                assert!(packet.get("instructions").is_none());
            }
            if model == "moss-tts-nano" {
                assert!(packet.get("language").is_none() && packet.get("speed").is_none());
            }
        }
        assert!(packets[0].get("seed").is_none());
        assert_eq!(
            packets[1].get("seed").is_some(),
            matches!(model, "omnivoice" | "qwen3-tts")
        );
        let raw: String =
            sqlx::query_scalar("SELECT effective_plan FROM tts_auto_jobs WHERE job_id=?")
                .bind(&id)
                .fetch_one(&a.f.w.pool)
                .await
                .unwrap();
        let plan: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(plan["model"], model);
        assert_eq!(plan["phrasing"]["protect"], json!([1]));
        assert_eq!(plan["phrasing"]["prefer"], json!([5]));
        assert!(!raw.contains("银行"));
        let (status, report) =
            a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
                .await;
        assert_eq!(status, 200);
        assert_eq!(report["choices"][0]["seed"], packets[1]["seed"]);
        let (status, audio) =
            a.h.call(
                "GET",
                &format!("/sections/{}/audio", a.section),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, 200);
        assert_eq!(audio["items"][0]["planner_version"], "vs-zh-v2");
        assert_eq!(audio["items"][0]["narration_job_id"], id);
        assert!(audio["items"][0].get("phrasing").is_none());
    }
}

#[tokio::test]
async fn a_repeated_cosy_suggestion_does_not_claim_a_pronunciation_change() {
    let mut a = Trial::setup(Mode::Pronounce, 1).await;
    let id = a.submit().await;
    a.run(&id, "completed").await;
    let packets = a.tts.lock().unwrap().clone();
    assert_eq!(packets.len(), 2);
    assert_eq!(packets[0]["input"], packets[1]["input"]);
    assert_ne!(packets[0]["seed"], packets[1]["seed"]);
    let (status, report) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(status, 200);
    assert_eq!(report["choices"][0]["attempt"], 1);
    assert!(report["choices"][0]["reading_method"].is_null());
}

#[tokio::test]
async fn qwen_homophone_requires_a_confident_finding_and_an_accepted_retake() {
    for (mode, model, adjusted) in [
        (Mode::Pronounce, "qwen3-tts", true),
        (Mode::Unsure, "qwen3-tts", false),
        (Mode::Pronounce, "moss-tts-nano", false),
    ] {
        let mut a = Trial::engine(mode, 1, model).await;
        let id = a.submit().await;
        a.run(&id, "completed").await;
        assert_eq!(a.stats(&id).await, (1, 1, 1, 0));
        let packets = a.tts.lock().unwrap().clone();
        assert_eq!(packets.len(), 2);
        assert_eq!(packets[0]["input"], LINE);
        let expected = if adjusted {
            LINE.replace('行', "航")
        } else {
            LINE.to_owned()
        };
        assert_eq!(packets[1]["input"], expected);
        let calls = a.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 7);
        assert!(calls.contains(&"ab".to_owned()) && calls.contains(&"ba".to_owned()));
        let (status, report) =
            a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
                .await;
        assert_eq!(status, 200);
        assert_eq!(
            report["choices"][0]["reading_method"],
            if adjusted {
                json!("qwen_homophone")
            } else {
                Value::Null
            }
        );
        assert!(!report.to_string().contains("银航"));
        let (text, raw): (String, String) = sqlx::query_as(
            "SELECT r.text,d.planner_json FROM audio_renditions d JOIN section_revisions r ON r.id=d.section_revision_id WHERE d.section_id=?",
        ).bind(&a.section).fetch_one(&a.f.w.pool).await.unwrap();
        assert_eq!(text, LINE);
        assert!(!raw.contains("银航") && !raw.contains("hang2"));
    }
}

#[tokio::test]
async fn qwen_tries_marked_text_when_a_homophone_fails_at_the_same_offset() {
    let mut a = Trial::engine(Mode::Persistent, 3, "qwen3-tts").await;
    let id = a.submit().await;
    a.run(&id, "completed").await;
    let packets = a.tts.lock().unwrap().clone();
    assert_eq!(a.stats(&id).await, (1, 1, 2, 0));
    assert_eq!(packets.len(), 3);
    assert_eq!(packets[0]["input"], LINE);
    assert_eq!(packets[1]["input"], LINE.replace('行', "航"));
    assert_eq!(packets[2]["input"], LINE.replace('行', "háng"));
    assert_ne!(packets[1]["seed"], packets[2]["seed"]);
    let (status, report) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(status, 200);
    assert_eq!(report["choices"][0]["reading_method"], "qwen_retake");
    assert_eq!(report["choices"][0]["attempt"], 2);
    assert!(!report.to_string().contains("háng"));
}

#[tokio::test]
async fn qwen_simplifies_only_the_synthesis_copy_on_first_read_and_retake() {
    let a = Trial::engine(Mode::Traditional, 1, "qwen3-tts").await;
    let id = a.submit().await;
    a.run(&id, "completed").await;
    let packets = a.tts.lock().unwrap().clone();
    assert_eq!(packets.len(), 2);
    assert_eq!(
        packets[0]["input"],
        "早上六点零五分，书店门口，银行经理撑起一把伞。"
    );
    assert_eq!(
        packets[1]["input"],
        "早上六点零五分，书店门口，银航经理撑起一把伞。"
    );
    let (text, raw): (String, String) = sqlx::query_as(
        "SELECT r.text,d.planner_json FROM audio_renditions d JOIN section_revisions r ON r.id=d.section_revision_id WHERE d.section_id=?",
    ).bind(&a.section).fetch_one(&a.f.w.pool).await.unwrap();
    assert_eq!(text, TRADITIONAL_LINE);
    let frozen: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(frozen["qwen_simplify"], true);
    assert_eq!(frozen["qwen_clock"], true);
    assert!(!raw.contains("零五分"));
    assert!(!raw.contains("书店"));
}

#[tokio::test]
async fn qwen_can_keep_the_first_fix_when_a_second_word_is_flagged() {
    let mut a = Trial::engine(Mode::TwoReadings, 2, "qwen3-tts").await;
    let id = a.submit().await;
    a.run(&id, "completed").await;
    assert_eq!(a.stats(&id).await, (1, 1, 2, 0));
    let packets = a.tts.lock().unwrap().clone();
    assert_eq!(packets.len(), 3);
    assert_eq!(packets[0]["input"], PAIR_LINE);
    let fixed = PAIR_LINE.replace("银行", "银航");
    assert_eq!(packets[1]["input"], fixed);
    assert_eq!(packets[2]["input"], fixed.replace("重新", "崇新"));
    assert_ne!(packets[1]["seed"], packets[2]["seed"]);
    let calls = a.calls.lock().unwrap().clone();
    assert_eq!(calls.iter().filter(|s| s.as_str() == "ab").count(), 2);
    assert_eq!(calls.iter().filter(|s| s.as_str() == "ba").count(), 2);
    let (status, report) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(status, 200);
    assert_eq!(report["choices"][0]["reading_method"], "qwen_homophone");
    assert_eq!(report["choices"][0]["attempt"], 2);
    assert!(!report.to_string().contains("崇新"));
}

#[tokio::test]
async fn qwen_only_tries_the_neutral_particle_after_two_distinct_flagged_takes() {
    for (mode, cap, state, sent) in [
        (Mode::Particle, 1, "paused", 1),
        (Mode::Particle, 2, "completed", 2),
        (Mode::ParticleTie, 2, "paused", 2),
        (Mode::ParticleOnce, 2, "completed", 1),
    ] {
        let mut a = Trial::engine(mode, cap, "qwen3-tts").await;
        let id = a.submit().await;
        a.run(&id, state).await;
        assert_eq!(a.stats(&id).await.2, sent);
        let packets = a.tts.lock().unwrap().clone();
        assert_eq!(packets.len(), 1 + sent as usize);
        assert_eq!(packets[0]["input"], PARTICLE_LINE);
        assert_eq!(packets[1]["input"], PARTICLE_LINE);
        if sent == 2 {
            assert_eq!(packets[2]["input"], "她轻轻的走过草地，四下静悄悄。");
            assert_ne!(packets[1]["seed"], packets[2]["seed"]);
        }
        let calls = a.calls.lock().unwrap().clone();
        let pairs = calls
            .iter()
            .filter(|s| matches!(s.as_str(), "ab" | "ba"))
            .count();
        assert_eq!(pairs, if cap == 1 { 0 } else { 2 });
        let (_, report) =
            a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
                .await;
        if state == "paused" {
            assert_eq!(report["review"]["passage"], PARTICLE_LINE);
        } else if sent == 2 {
            assert_eq!(report["choices"][0]["reading_method"], "qwen_particle");
        } else {
            assert!(report["choices"][0]["reading_method"].is_null());
        }
        assert!(!report.to_string().contains("轻轻的"));
    }
}

#[tokio::test]
async fn qwen_budget_subdivision_audits_both_children_without_a_second_plan() {
    let a = Trial::engine(Mode::LimitReached, 1, "qwen3-tts").await;
    let id = a.submit().await;
    a.run(&id, "completed").await;
    assert_eq!(a.stats(&id).await, (2, 0, 0, 0));
    let packets = a.tts.lock().unwrap();
    assert_eq!(packets.len(), 3);
    assert_eq!(packets[0]["input"], LINE);
    assert_eq!(packets[1]["input"], "银行门口，");
    assert_eq!(packets[2]["input"], "妹妹打开了手里的书。");
    assert_eq!(
        *a.calls.lock().unwrap(),
        ["text", "asr", "listen", "asr", "listen"]
    );
}

#[tokio::test]
async fn a_rejected_qwen_retake_only_retries_as_two_affordable_parts() {
    for (cap, expected, extra) in [(2, "paused", 1), (3, "completed", 3)] {
        let a = Trial::engine(Mode::RetakeLimit, cap, "qwen3-tts").await;
        let id = a.submit().await;
        a.run(&id, expected).await;
        let (checked, replaced, sent, _) = a.stats(&id).await;
        assert_eq!(sent, extra);
        assert_eq!((checked, replaced), if cap == 3 { (1, 1) } else { (0, 0) });
        let packets = a.tts.lock().unwrap().clone();
        assert_eq!(packets.len(), 1 + extra as usize);
        assert_eq!(packets[1]["input"], LINE.replace('行', "航"));
        if cap == 3 {
            assert_eq!(packets[2]["input"], "银航门口，");
            assert_eq!(packets[3]["input"], "妹妹打开了手里的书。");
        }
        let calls = a.calls.lock().unwrap();
        assert_eq!(
            calls.iter().filter(|s| *s == "listen").count(),
            if cap == 3 { 2 } else { 1 }
        );
    }
}

#[tokio::test]
async fn batch_preview_freezes_the_model_and_never_enrolls_with_private_options() {
    let a = Trial::engine(Mode::Clean, 2, "qwen3-tts").await;
    let section = format!("/sections/{}/generate", a.section);
    for (k, value) in [
        ("cosy_seed", json!(7)),
        ("cosy_readings", json!("银行 - hang2")),
        ("cosy_seed_phrases", json!("7 银行")),
        ("cosy_auto", a.input["narration_auto"].clone()),
    ] {
        let mut request = a.input.clone();
        request[k] = value;
        assert_eq!(
            a.h.planner_post(&section, &request, "invalid", GENERIC)
                .await
                .0,
            422
        );
    }
    for bad in [HEADER, &["vs-zh-v1"][..], &[]] {
        assert_eq!(
            a.h.planner_post(&section, &a.input, "invalid", bad).await.0,
            422
        );
    }
    let batch = format!("/books/{}/generate-batch", a.f.book);
    let mut body =
        json!({"scope":{"kind":"book"},"preset_id":a.input["preset_id"],"skip_existing":false});
    let (status, preview) =
        a.h.planner_post(&format!("{batch}/preview"), &body, "preview", GENERIC)
            .await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["automatic"]["items"][0]["id"], a.profile);
    body["narration_auto"] = a.input["narration_auto"].clone();
    assert_eq!(
        a.h.planner_post(&batch, &body, "batch-shared", GENERIC)
            .await
            .0,
        412
    );
    body["narration_auto"]["scope_token"] = preview["automatic"]["scope_token"].clone();
    assert_eq!(
        a.h.planner_post(
            &format!("{batch}/preview"),
            &body,
            "no-auto-preview",
            GENERIC
        )
        .await
        .0,
        422
    );
    let (status, created) =
        a.h.planner_post(&batch, &body, "batch-shared", GENERIC)
            .await;
    assert_eq!(status, 201, "{created}");
    let id: String = sqlx::query_scalar("SELECT job_id FROM tts_auto_jobs")
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    a.run(&id, "completed").await;
    assert_eq!(a.stats(&id).await, (1, 0, 0, 0));
}

#[tokio::test]
async fn cosy_phrasing_retake_preserves_the_submitted_dictionary_and_report() {
    for (manual, expected, method) in [
        (None, LINE.to_owned(), json!("cosy_without_hints")),
        (
            Some("门口 men2 -"),
            LINE.replace('门', "[m][én]"),
            json!("cosy_without_hints"),
        ),
        (
            Some("银行 - hang2"),
            LINE.replace('行', "[h][áng]"),
            Value::Null,
        ),
    ] {
        let mut a = Trial::setup(Mode::Phrasing, 1).await;
        if let Some(rule) = manual {
            a.input["cosy_readings"] = json!(rule);
        }
        let id = a.submit().await;
        a.run(&id, "completed").await;
        let sent = a.tts.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["input"], expected.replace('行', "[h][áng]"));
        assert_eq!(sent[1]["input"], expected);
        assert_ne!(sent[0]["seed"], sent[1]["seed"]);
        let (_, report) =
            a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
                .await;
        assert_eq!(report["summary"]["extra_tts"], 1);
        assert_eq!(report["summary"]["replaced"], 1);
        assert_eq!(report["choices"][0]["issue"], "phrasing");
        assert_eq!(report["choices"][0]["reading_method"], method);
        assert!(!report.to_string().contains("men2"));
    }
}

#[tokio::test]
async fn two_phrasing_findings_and_tied_votes_hold_the_original_at_the_limit() {
    let mut a = Trial::setup(Mode::PhrasingTie, 1).await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    assert_eq!(a.stats(&id).await, (0, 0, 1, 1));
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    let (_, report) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(report["summary"]["requests"], 7);
    assert_eq!(report["review"]["passage"], LINE);
    assert_eq!(report["choices"], json!([]));
}

#[tokio::test]
async fn resumed_narration_cannot_change_the_engine_version_or_spelling_policy() {
    for (field, value) in [
        ("model", json!("cosyvoice")),
        ("version", json!("vs-zh-v1")),
        ("qwen_simplify", json!(false)),
        ("qwen_clock", json!(false)),
    ] {
        let a = Trial::engine(Mode::Clean, 2, "qwen3-tts").await;
        let id = a.submit().await;
        sqlx::query("UPDATE tts_auto_jobs SET effective_plan=(SELECT json_set(planner_json,?,json(?)) FROM tts_jobs WHERE id=?) WHERE job_id=?")
            .bind(format!("$.{field}")).bind(value.to_string()).bind(&id).bind(&id).execute(&a.f.w.pool).await.unwrap();
        a.run(&id, "failed").await;
        assert!(a.tts.lock().unwrap().is_empty());
        assert!(a.calls.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn revoking_a_generic_engine_grant_stops_the_retake() {
    let a = Trial::engine(Mode::Revoke, 2, "qwen3-tts").await;
    let id = a.submit().await;
    a.run(&id, "failed").await;
    assert_eq!(a.tts.lock().unwrap().len(), 1);
    assert_eq!(a.stats(&id).await, (0, 0, 0, 0));
}

#[tokio::test]
async fn only_matching_pronunciation_evidence_saves_the_retake() {
    for (answer, takes) in [("jiao4", 0), ("xiao4", 1), ("", 1)] {
        let a = Trial::engine(Mode::VerifyReading(answer), 1, "qwen3-tts").await;
        let id = a.submit().await;
        a.run(&id, "completed").await;
        assert_eq!(a.stats(&id).await, (1, takes, takes, 0));
        let tts = a.tts.lock().unwrap().clone();
        assert_eq!(tts.len(), takes as usize + 1);
        assert!(tts.iter().all(|p| p["input"] == VERIFY_LINE));
        if takes == 0 {
            assert_eq!(
                a.calls.lock().unwrap().as_slice(),
                ["text", "asr", "listen"]
            );
        }
        let records: Vec<String> = sqlx::query_scalar(
            "SELECT result FROM tts_auto_calls WHERE job_id=? AND kind IN ('asr','listen')",
        )
        .bind(&id)
        .fetch_all(&a.f.w.pool)
        .await
        .unwrap();
        assert_eq!(records.len(), tts.len() * 2);
        assert!(records
            .iter()
            .all(|r| !r.contains("叫队") && !r.contains("校对") && !r.contains("jiao4")));
    }
}
