use super::{synthetic, Trial};
use crate::tts::factory::testdata;
use axum::http::StatusCode;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;

const CHUNK_MS: u64 = 250;

struct Docs {
    summary: Value,
    timeline: String,
    quality: String,
    total_chars: u64,
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn mixed_chunks(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut chunks = Vec::new();
    for (start, end) in testdata::long_lines(text) {
        let kid = chars
            .get(testdata::KID_START..testdata::KID_END)
            .is_some_and(|slice| slice.iter().collect::<String>() == "kid");
        if kid && start <= testdata::KID_START && testdata::KID_END <= end {
            chunks.push((start, testdata::KID_START));
            chunks.push((testdata::KID_START, testdata::KID_END));
            chunks.push((testdata::KID_END, end));
        } else {
            chunks.push((start, end));
        }
    }
    chunks
}

fn counted(slice: &[char]) -> u64 {
    slice.iter().filter(|c| c.is_alphanumeric()).count() as u64
}

fn pause_for(raw: &str, last: bool) -> u64 {
    if last {
        return 0;
    }
    if raw.ends_with('\n') || raw.ends_with('\r') {
        return 220;
    }
    const END: &str = "。？！；!?;…";
    const CLOSE: &str = "」』】）》”’）\"";
    if raw
        .chars()
        .rev()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| END.contains(c) || CLOSE.contains(c))
    {
        100
    } else {
        0
    }
}

fn build_docs(
    task_id: &str,
    request_sha: &str,
    spec: &Value,
    text: &str,
    audio_sha: &str,
    warn_kid: bool,
) -> Docs {
    let chars: Vec<char> = text.chars().collect();
    let chunks = mixed_chunks(text);
    let total_chars: u64 = chunks
        .iter()
        .map(|&(start, end)| counted(&chars[start..end]).max(1))
        .sum();
    let kid_index = chunks
        .iter()
        .position(|&(start, end)| (start, end) == (testdata::KID_START, testdata::KID_END))
        .unwrap();
    let failed_chars = if warn_kid {
        counted(&chars[testdata::KID_START..testdata::KID_END])
    } else {
        0
    };
    let failed_segments = u64::from(warn_kid);
    let failed_percent = if warn_kid {
        (100 * failed_chars) as f64 / total_chars as f64
    } else {
        0.0
    };
    let max_failed = spec
        .get("max_failed_char_percent")
        .and_then(Value::as_f64)
        .unwrap_or(10.0);
    let summary = json!({
        "total_chars":total_chars,
        "failed_chars":failed_chars,
        "failed_segments":failed_segments,
        "failed_char_percent":failed_percent,
        "max_failed_char_percent":max_failed
    });
    let revision = spec["revision_id"].as_str().unwrap();
    let model = spec["model"].as_str().unwrap();
    let speed = spec["speed"].as_f64().unwrap();
    let text_sha = sha(text.as_bytes());
    let link = json!({
        "version":1,"task_id":task_id,"revision_id":revision,
        "request_sha256":request_sha,"text_sha256":text_sha,"audio_sha256":audio_sha
    });
    let duration_ms = CHUNK_MS * chunks.len() as u64;
    let samples = duration_ms * 24;
    let mut timeline_chunks = Vec::new();
    let mut details = Vec::new();
    let mut pauses = 0u64;
    let mut unaligned = 0u64;
    for (index, &(start, end)) in chunks.iter().enumerate() {
        let raw: String = chars[start..end].iter().collect();
        let pause = pause_for(&raw, index + 1 == chunks.len());
        pauses += pause;
        let aligned = !raw
            .chars()
            .any(|c| c.is_alphanumeric() && !('\u{3400}'..='\u{9fff}').contains(&c));
        if !aligned {
            unaligned += 1;
        }
        let start_ms = index as u64 * CHUNK_MS;
        let end_ms = start_ms + CHUNK_MS;
        timeline_chunks.push(json!({
            "start_char":start,"end_char":end,"start_ms":start_ms,"end_ms":end_ms
        }));
        let mut detail = json!({
            "chunk":index,"attempt":1,"aligned":aligned,"marks":0,"homophones":0,
            "particles":0,"pause_ms":pause
        });
        if warn_kid && index == kid_index {
            detail["warning"] = json!({
                "start_char":start,"end_char":end,"start_ms":start_ms,"end_ms":end_ms,
                "reasons":["pace"],"chars":counted(&chars[start..end]),"repair_round":0
            });
        }
        details.push(detail);
    }
    let mut timeline = link.clone();
    timeline.as_object_mut().unwrap().extend(
        json!({
            "granularity":"chunk","offset_unit":"unicode_codepoint","time_unit":"millisecond",
            "sample_rate":24000,"samples":samples,"duration_ms":duration_ms,
            "chunks":timeline_chunks
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let mut quality = link;
    quality.as_object_mut().unwrap().extend(
        json!({
            "policy":"section-zh-v4","summary":summary,
            "verdict":if warn_kid {"passed_with_warnings"} else {"passed"},
            "model":model,"speed":speed,
            "asr":"SenseVoice","phones":"HanziFlow","scope":"post_speed_pcm",
            "segments":chunks.len(),"attempts":chunks.len(),"retakes":0,"earlier_rounds":[],
            "reused":0,"explicit_marks":0,"unaligned_unmarked":unaligned,
            "speech_samples":samples - 24 * pauses,"details":details
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    Docs {
        summary,
        timeline: timeline.to_string(),
        quality: quality.to_string(),
        total_chars,
    }
}

fn mixed_ready(mut queued: Value, upload: &Value, mp3: &[u8], warn_kid: bool) -> (Value, Docs) {
    let spec = &upload["spec"];
    let text = spec["text"].as_str().unwrap();
    let audio_sha = sha(mp3);
    let task_id = queued["task_id"].as_str().unwrap().to_owned();
    let request_sha = queued["request_sha256"].as_str().unwrap().to_owned();
    let docs = build_docs(&task_id, &request_sha, spec, text, &audio_sha, warn_kid);
    let chunks = mixed_chunks(text).len() as u64;
    let failed = u64::from(warn_kid);
    let resource = uuid::Uuid::new_v4().to_string();
    queued["status"] = json!("succeeded");
    queued["phase"] = json!("ready");
    queued["resource_id"] = json!(resource);
    queued["progress"] = json!({
        "percent":100,"approved":chunks - failed,"total":chunks,"attempts":chunks
    });
    queued["result"] = json!({
        "duration_ms":CHUNK_MS * chunks,
        "quality":docs.summary,
        "parts":{
            "audio":{"bytes":mp3.len(),"sha256":audio_sha},
            "timeline":{"bytes":docs.timeline.len(),"sha256":sha(docs.timeline.as_bytes())},
            "quality":{"bytes":docs.quality.len(),"sha256":sha(docs.quality.as_bytes())}
        }
    });
    (queued, docs)
}

async fn publish_ready(t: &mut Trial, id: &str, task: &Value, mp3: &[u8], docs: &Docs) {
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(id)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let worker = t.f.w.clone();
    assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
    let job = id.to_owned();
    let handle = tokio::spawn(async move { worker.execute(&job).await.unwrap() });
    let lookup = t.server.next("GET").await;
    assert_eq!(lookup.part, None);
    assert_eq!(lookup.id, task["task_id"].as_str().unwrap());
    lookup.reply(200, task.clone());
    let resource = task["resource_id"].as_str().unwrap().to_owned();
    let audio = t.server.next("GET").await;
    assert_eq!(audio.part.as_deref(), Some("audio"));
    assert_eq!(audio.id, resource);
    audio.reply_bytes("audio/mpeg", mp3.to_vec());
    let timeline = t.server.next("GET").await;
    assert_eq!(timeline.part.as_deref(), Some("timeline"));
    assert_eq!(timeline.id, resource);
    timeline.reply_bytes("application/json", docs.timeline.as_bytes().to_vec());
    let quality = t.server.next("GET").await;
    assert_eq!(quality.part.as_deref(), Some("quality"));
    assert_eq!(quality.id, resource);
    quality.reply_bytes("application/json", docs.quality.as_bytes().to_vec());
    handle.await.unwrap();
    t.server.empty();
}

async fn model_id(t: &Trial, key: &str) -> String {
    sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? AND model_key=?")
        .bind(&t.provider)
        .bind(key)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap()
}

async fn revision(t: &Trial, section: &str) -> String {
    sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
        .bind(section)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn breeze_rejects_incompatible_transcripts_and_surfaces_context_limit() {
    let mut t = Trial::new().await;
    t.model = model_id(&t, "breeze-tts-2").await;
    let marked = t.f.add_reference(5000, "[S1]测试逐字稿", "标记样音").await;
    let (_, models) = t
        .http
        .call("GET", "/tts/clone-models", None, Value::Null)
        .await;
    for m in models["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["provider_kind"] == "factory")
    {
        let excluded = m["incompatible_reference_ids"].as_array().unwrap();
        assert_eq!(
            excluded.contains(&json!(marked)),
            m["model_key"] == "breeze-tts-2"
        );
        assert!(!excluded.contains(&json!(t.reference)));
    }
    let section = t.f.section("甲乙丙丁").await;
    let (status, body) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "breeze-marked",
            &[],
            json!({"model_id":t.model,"reference_voice_id":marked}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "REFERENCE_VOICE_INELIGIBLE");
    assert_eq!(
        body["error"]["diagnostic"]["kind"],
        "reference_reserved_marker"
    );
    assert!(!body.to_string().contains("测试逐字稿"));
    assert_eq!(t.count("tts_factory_jobs").await, 0);

    let id = t.add().await;
    let mut task = t.submit(&id).await;
    task["status"] = json!("failed");
    task["phase"] = json!("failed");
    task["error"] = json!({"code":"breeze_context_too_long","issues":[],"diagnostic":{"reason":"private text"}});
    t.poll(&id, 200, task).await;
    let (_, job) = t
        .http
        .call("GET", &format!("/jobs/{id}"), None, Value::Null)
        .await;
    assert_eq!(job["status"], "failed");
    assert_eq!(job["error_code"], "FACTORY_BREEZE_CONTEXT_TOO_LONG");
    assert_eq!(job["failure_preview"]["code"], "breeze_context_too_long");
    assert!(job["error_message"]
        .as_str()
        .unwrap()
        .contains("更短的参考音"));
    assert!(job["reuse_until_ms"].is_null());
    assert!(!job.to_string().contains("private text"));
    t.server.empty();
}

#[tokio::test]
async fn mixed_single_generation_for_all_models_preserves_original_counts_and_coordinates() {
    let mut t = Trial::new().await;
    let text = testdata::long_mixed();
    let chunks = mixed_chunks(&text).len() as u64;
    let mp3 = synthetic::mp3(24 * CHUNK_MS * chunks);
    for key in ["qwen3-tts", "cosyvoice3", "breeze-tts-2"] {
        let model = model_id(&t, key).await;
        let section = t.f.section(&text).await;
        let rev = revision(&t, &section).await;
        let request = json!({
            "model_id":model,
            "reference_voice_id":t.reference,
            "revision_id":rev
        });
        let (status, job) = t
            .http
            .call_key(
                "POST",
                &format!("/sections/{section}/generate"),
                &format!("mixed-single-{key}"),
                &[],
                request.clone(),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{key}: {job}");
        let id = job["id"].as_str().unwrap().to_owned();
        let (call, handle) = t.run(&id, "POST").await;
        let upload = call.upload.clone().unwrap();
        assert_eq!(upload["spec"]["text"], text);
        assert_eq!(upload["spec"]["revision_id"], rev);
        assert_eq!(upload["spec"]["model"], key);
        assert_eq!(upload["spec"]["readings"], json!([]));
        assert_eq!(upload["spec"]["breaks"], json!([]));
        assert_eq!(upload["spec"]["reference_text"], "测试逐字稿");
        let queued = call.queued();
        call.reply(202, queued.clone());
        handle.await.unwrap();
        let (ready, docs) = mixed_ready(queued, &upload, &mp3, true);
        t.poll(&id, 200, ready.clone()).await;
        publish_ready(&mut t, &id, &ready, &mp3, &docs).await;
        let stored: (String, String, i64, String, String) = sqlx::query_as(
            "SELECT r.revision_id,r.text_sha256,fr.warning_count,fr.verdict,fr.summary_json
             FROM tts_jobs j JOIN tts_factory_jobs r ON r.job_id=j.id
             JOIN audio_renditions a ON a.id=j.result_rendition_id
             JOIN tts_factory_reports fr ON fr.rendition_id=a.id
             WHERE j.id=?",
        )
        .bind(&id)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
        assert_eq!(stored.0, rev);
        assert_eq!(stored.1, sha(text.as_bytes()));
        assert_eq!(stored.2, 1);
        assert_eq!(stored.3, "passed_with_warnings");
        let summary: Value = serde_json::from_str(&stored.4).unwrap();
        assert_eq!(summary["total_chars"], docs.total_chars);
        assert_eq!(summary["failed_chars"], 3);
        assert_eq!(revision(&t, &section).await, rev);
        let rendition: String =
            sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
                .bind(&id)
                .fetch_one(&t.f.w.pool)
                .await
                .unwrap();
        let (status, _, body) = t
            .http
            .raw_get(&format!("/audio/{rendition}/quality/warnings"), &[])
            .await;
        assert_eq!(status, StatusCode::OK);
        let warnings: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(warnings["total"], 1);
        assert_eq!(warnings["items"][0]["start_char"], testdata::KID_START);
        assert_eq!(warnings["items"][0]["end_char"], testdata::KID_END);
        assert_eq!(warnings["items"][0]["start_utf16"], testdata::KID_START);
        assert_eq!(warnings["items"][0]["end_utf16"], testdata::KID_END);
        assert_eq!(warnings["items"][0]["start_ms"], 7 * CHUNK_MS);
        assert_eq!(warnings["items"][0]["end_ms"], 8 * CHUNK_MS);
        assert_eq!(warnings["items"][0]["reasons"], json!(["pace"]));
        assert!(!String::from_utf8_lossy(&body).contains("kid"));
        let (status, _, body) = t
            .http
            .raw_get(&format!("/audio/{rendition}/quality"), &[])
            .await;
        assert_eq!(status, StatusCode::OK);
        let quality: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(quality["summary"]["total_chars"], docs.total_chars);
        assert!(!String::from_utf8_lossy(&body).contains("录入：kid"));
        let (status, _, body) = t
            .http
            .raw_get(&format!("/audio/{rendition}/reports/timeline"), &[])
            .await;
        assert_eq!(status, StatusCode::OK);
        let timeline: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(timeline["chunks"][7]["start_char"], testdata::KID_START);
        assert_eq!(timeline["chunks"][7]["end_char"], testdata::KID_END);
        assert!(!String::from_utf8_lossy(&body).contains("kid"));
        let (status, job_view) = t
            .http
            .call("GET", &format!("/jobs/{id}"), None, Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(job_view["status"], "completed");
        assert_eq!(job_view["quality_summary"]["total_chars"], docs.total_chars);
        assert!(!job_view.to_string().contains("录入：kid"));
        assert!(!job_view.to_string().contains("测试逐字稿"));
    }
}

#[tokio::test]
async fn mixed_batch_reports_invalid_section_and_old_service_422_is_specific() {
    let mut t = Trial::new().await;
    let text = testdata::long_mixed();
    let invalid = t.f.section("甲乙\u{7}丙").await;
    let invalid_revision = revision(&t, &invalid).await;
    let valid = t.f.section(&text).await;
    for key in ["qwen3-tts", "cosyvoice3", "breeze-tts-2"] {
        let model = model_id(&t, key).await;
        let batch = json!({
            "model_id":model,
            "reference_voice_id":t.reference,
            "scope":{"kind":"sections","section_ids":[valid,invalid]},
            "skip_existing":false
        });
        let (status, body) = t
            .http
            .call_key(
                "POST",
                &format!("/books/{}/generate-batch/preview", t.f.book),
                &format!("mixed-batch-invalid-{key}"),
                &[],
                batch.clone(),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{key}: {body}");
        assert_eq!(body["error"]["code"], "FACTORY_SECTION_INVALID");
        assert_eq!(body["error"]["diagnostic"]["field"], "text");
        assert_eq!(
            body["error"]["diagnostic"]["kind"],
            "text_control_character"
        );
        assert_eq!(body["error"]["diagnostic"]["section_id"], invalid);
        assert_eq!(body["error"]["diagnostic"]["revision_id"], invalid_revision);
        assert_eq!(body["error"]["diagnostic"]["start_char"], 2);
        assert_eq!(body["error"]["diagnostic"]["end_char"], 3);
        assert!(!body.to_string().contains("甲乙"));
        assert!(!body.to_string().contains("kid"));
        assert_eq!(t.count("tts_batches WHERE book_id IS NOT NULL").await, 0);
    }
    for key in ["qwen3-tts", "cosyvoice3", "breeze-tts-2"] {
        let model = model_id(&t, key).await;
        let section = t.f.section(&text).await;
        let batch = json!({
            "model_id":model,
            "reference_voice_id":t.reference,
            "scope":{"kind":"sections","section_ids":[section]},
            "skip_existing":true
        });
        let (status, preview) = t
            .http
            .call_key(
                "POST",
                &format!("/books/{}/generate-batch/preview", t.f.book),
                &format!("mixed-batch-preview-{key}"),
                &[],
                batch.clone(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{key}: {preview}");
        assert_eq!(preview["will_queue"], 1);
        let (status, submitted) = t
            .http
            .call_key(
                "POST",
                &format!("/books/{}/generate-batch", t.f.book),
                &format!("mixed-batch-submit-{key}"),
                &[],
                batch,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{key}: {submitted}");
        assert_eq!(submitted["queued"], 1);
        let job: String = sqlx::query_scalar(
            "SELECT id FROM tts_jobs WHERE section_id=? AND provider_id=? AND status='queued'",
        )
        .bind(&section)
        .bind(&t.provider)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
        let (call, handle) = t.run(&job, "POST").await;
        let upload = call.upload.clone().unwrap();
        assert_eq!(upload["spec"]["text"], text);
        assert_eq!(upload["spec"]["model"], key);
        assert_eq!(upload["spec"]["readings"], json!([]));
        call.reply(422, json!({"code":"invalid_section_or_reference"}));
        handle.await.unwrap();
        let row: (String, String, String, Option<String>) = sqlx::query_as(
            "SELECT j.status,j.error_code,j.error_message,a.phase
             FROM tts_jobs j JOIN tts_factory_attempts a ON a.job_id=j.id AND a.current=1
             WHERE j.id=?",
        )
        .bind(&job)
        .fetch_one(&t.f.w.pool)
        .await
        .unwrap();
        assert_eq!(row.0, "failed");
        assert_eq!(row.1, "FACTORY_UPLOAD_REJECTED");
        assert_eq!(row.3.as_deref(), Some("rejected"));
        assert!(row.2.contains("invalid_section_or_reference"));
        assert!(row.2.contains("旧版本"));
        assert!(row.2.contains("尚未支持未标注的英文"));
        assert!(row.2.contains("设置读音"));
        assert!(row.2.contains("调整停顿"));
        assert!(row.2.contains("参考录音"));
        assert!(!row.2.contains("录入：kid"));
        assert!(!row.2.contains("测试逐字稿"));
        t.server.empty();
    }
}

#[tokio::test]
async fn mixed_single_diagnostics_and_retry_keep_original_input() {
    let mut t = Trial::new().await;
    let text = testdata::long_mixed();
    let section = t.f.section(&text).await;
    let rev = revision(&t, &section).await;
    let qwen = model_id(&t, "qwen3-tts").await;
    let rejected = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "mixed-invalid-break",
            &[],
            json!({
                "model_id":qwen,
                "reference_voice_id":t.reference,
                "revision_id":rev,
                "breaks":[{"end_char":testdata::KID_START + 1,"pause_ms":100}]
            }),
        )
        .await;
    assert_eq!(
        rejected.0,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        rejected.1
    );
    assert_eq!(rejected.1["error"]["code"], "FACTORY_SECTION_INVALID");
    let diagnostic = &rejected.1["error"]["diagnostic"];
    assert_eq!(diagnostic["field"], "breaks");
    assert_eq!(diagnostic["kind"], "break_inside_word");
    assert_eq!(diagnostic["break_index"], 0);
    assert_eq!(diagnostic["start_char"], testdata::KID_START);
    assert_eq!(diagnostic["end_char"], testdata::KID_END);
    assert_eq!(diagnostic["section_id"], section);
    assert_eq!(diagnostic["revision_id"], rev);
    assert!(!rejected.1.to_string().contains("录入：kid"));
    assert_eq!(t.count("tts_jobs WHERE section_id IS NOT NULL").await, 0);

    sqlx::query("UPDATE reference_voices SET transcript=? WHERE id=?")
        .bind("甲\u{7}乙")
        .bind(&t.reference)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let bad_reference = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{section}/generate"),
            "mixed-invalid-reference",
            &[],
            json!({
                "model_id":qwen,
                "reference_voice_id":t.reference,
                "revision_id":rev
            }),
        )
        .await;
    assert_eq!(
        bad_reference.0,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        bad_reference.1
    );
    assert_eq!(
        bad_reference.1["error"]["code"],
        "REFERENCE_VOICE_INELIGIBLE"
    );
    assert_eq!(
        bad_reference.1["error"]["diagnostic"]["field"],
        "reference_text"
    );
    assert_eq!(
        bad_reference.1["error"]["diagnostic"]["kind"],
        "reference_control_character"
    );
    assert_eq!(bad_reference.1["error"]["diagnostic"]["start_char"], 1);
    assert!(!bad_reference.1.to_string().contains("甲\u{7}乙"));
    assert_eq!(t.count("tts_jobs WHERE section_id IS NOT NULL").await, 0);

    // Restore the reference and check the frozen retry path rebuilds the
    // original mixed text without readings or changes to the revision.
    sqlx::query("UPDATE reference_voices SET transcript='测试逐字稿' WHERE id=?")
        .bind(&t.reference)
        .execute(&t.f.w.pool)
        .await
        .unwrap();
    let retry_text = "第一段\n录入：kid";
    let retry_section = t.f.section(retry_text).await;
    let retry_rev = revision(&t, &retry_section).await;
    let (status, job) = t
        .http
        .call_key(
            "POST",
            &format!("/sections/{retry_section}/generate"),
            "mixed-retry",
            &[],
            json!({
                "model_id":qwen,
                "reference_voice_id":t.reference,
                "revision_id":retry_rev
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let (call, handle) = t.run(&id, "POST").await;
    let first_upload = call.upload.clone().unwrap();
    let task = call.queued();
    call.reply(202, task.clone());
    handle.await.unwrap();
    let mut blocked = task.clone();
    blocked["status"] = json!("failed");
    blocked["phase"] = json!("failed");
    blocked["progress"] = json!({"percent":50,"approved":1,"total":2,"attempts":10});
    blocked["error"] = json!({
        "code":"quality_blocked",
        "issues":[{"start_char":4,"end_char":10,"reasons":["transcript"]}],
        "reuse_until_ms":crate::auth::now_ms() + 3600000,
        "quality":{
            "total_chars":8,"failed_chars":5,"failed_segments":1,
            "failed_char_percent":62.5,"max_failed_char_percent":10.0
        }
    });
    t.poll(&id, 200, blocked).await;
    let failed = t.attempt(&id).await;
    assert_eq!(failed.get::<&str, _>("phase"), "reusable");
    let attempt_no: i64 = failed.get("attempt_no");
    let (status, retried) = t
        .http
        .call_key(
            "POST",
            &format!("/jobs/{id}/retry"),
            "mixed-retry-round",
            &[],
            json!({"attempt_no":attempt_no}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    let (call, handle) = t.run(&id, "POST").await;
    assert_eq!(call.upload.as_ref().unwrap()["spec"]["text"], retry_text);
    assert_eq!(call.upload.as_ref().unwrap()["spec"]["readings"], json!([]));
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["revision_id"],
        retry_rev
    );
    assert_eq!(
        call.upload.as_ref().unwrap()["spec"]["text"],
        first_upload["spec"]["text"]
    );
    let child = call.queued();
    assert_ne!(child["task_id"], task["task_id"]);
    call.reply(202, child);
    handle.await.unwrap();
    assert_eq!(t.attempt(&id).await.get::<i64, _>("attempt_no"), 2);
    assert_eq!(revision(&t, &retry_section).await, retry_rev);
    assert_eq!(
        t.count("tts_jobs WHERE section_id IS NOT NULL AND status='completed'")
            .await,
        0
    );
}
