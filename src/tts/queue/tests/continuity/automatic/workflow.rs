use super::*;
const SETTINGS: &str = "/admin/speech-workflow";
const PENDING: &str = "/narration-reviews";
mod finish;
impl Trial {
    async fn configure(&mut self, fields: Value) -> Value {
        let (status, mut body) = self.h.call("GET", SETTINGS, None, Value::Null).await;
        assert_eq!(status, 200, "{body}");
        let version = body.as_object_mut().unwrap().remove("version").unwrap();
        assert_eq!(body["settings"]["listen"], "off");
        body["settings"]["mode"] = json!("standard");
        for (k, v) in fields.as_object().unwrap() {
            body["settings"][k] = v.clone()
        }
        let etag = format!("\"{version}\"");
        let (code, out) = self
            .h
            .call("PUT", SETTINGS, Some(&etag), body.clone())
            .await;
        assert_eq!(code, 200, "{out}");
        assert_eq!(self.h.call("PUT", SETTINGS, Some(&etag), body).await.0, 412);
        let key = if self.header == HEADER {
            "cosy_auto"
        } else {
            "narration_auto"
        };
        self.input[key]["profile_id"] = json!("site-workflow");
        self.input[key]["profile_version"] = out["version"].clone();
        let (code, policy) = self
            .h
            .call("GET", "/speech-workflow", None, Value::Null)
            .await;
        assert_eq!(code, 200);
        assert_eq!(policy["ready"], true, "{policy}");
        assert_eq!(policy["version"], out["version"]);
        assert!(!policy.to_string().contains("synthetic-auto-test"));
        policy
    }
    async fn pending(&mut self) -> Vec<Value> {
        let (code, out) = self.h.call("GET", PENDING, None, Value::Null).await;
        assert_eq!(code, 200, "{out}");
        out["items"].as_array().unwrap().clone()
    }
}
fn analysis() -> Value {
    json!({"service":"openai","model":"analysis-test"})
}

fn selections(items: &[Value]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|p| {
                json!({
                    "part":p["part"],"digest":p["takes"][0]["digest"],
                    "last_attempt":p["takes"].as_array().unwrap().last().unwrap()["attempt"]
                })
            })
            .collect(),
    )
}
fn listen(items: &[Value]) -> Value {
    json!({"selections":selections(items),"confirm_openai_audio":true,"workflow_version":items[0]["listen_version"]})
}

mod existing;

#[tokio::test]
async fn workflow_needs_no_credentials_and_enforces_mandatory_consent() {
    let mut a = Trial::setup(Mode::Clean, 0).await;
    sqlx::query("DELETE FROM tts_jobs WHERE status='paused'")
        .execute(&a.f.w.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM reading_models")
        .execute(&a.f.w.pool)
        .await
        .unwrap();
    let policy = a.configure(json!({"mode":"required","retake":false})).await;
    assert_eq!(policy["sends_data"], false);
    let mut no = a.input.clone();
    no.as_object_mut().unwrap().remove("cosy_auto");
    let path = format!("/sections/{}/generate", a.section);
    assert_eq!(
        a.h.planner_post(&path, &no, "no-consent", HEADER).await.0,
        422
    );
    assert_eq!(
        a.h.planner_post(
            &path,
            &json!({"preset_id":no["preset_id"]}),
            "no-header",
            &[]
        )
        .await
        .0,
        422
    );
    let id = a.submit().await;
    a.run(&id, "completed").await;
    assert!(a.calls.lock().unwrap().is_empty());
    assert_eq!(a.stats(&id).await, (1, 0, 0, 0));
}
#[tokio::test]
async fn workflow_off_and_clean_escalation_policies_never_send_audio() {
    for listen in ["off", "fallback", "suspect", "always"] {
        let mut a = Trial::setup(Mode::Clean, 0).await;
        a.configure(json!({"listen":listen,"analyze":analysis()}))
            .await;
        let id = a.submit().await;
        a.run(&id, "completed").await;
        let calls = a.calls.lock().unwrap().clone();
        if listen == "always" {
            assert_eq!(calls, ["text", "listen"])
        } else {
            assert_eq!(calls, ["text"])
        }
    }
}
#[tokio::test]
async fn workflow_multiple_pending_parts_continue_then_publish_without_resynthesis() {
    let mut a = Trial::setup(Mode::Multiple, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let items = a.pending().await;
    let count = a.tts.lock().unwrap().len();
    assert!(count > 1);
    assert_eq!(items.len(), count);
    assert_eq!(a.stats(&id).await, (count as i64, 0, 0, 0));
    assert_eq!(a.calls.lock().unwrap().as_slice(), vec!["text"; count]);
    for (index, item) in items.iter().enumerate() {
        assert_eq!(item["part"], index + 1);
        let digest = &item["takes"][0]["digest"];
        let path = format!("{PENDING}/{id}/{}", index + 1);
        let body = json!({"action":"accept","attempt":0,"digest":digest});
        let resp = a.h.call("POST", &path, None, body.clone()).await;
        assert_eq!(resp.0, 200, "{:?}", resp.1);
        assert_eq!(
            resp.1["status"],
            if index + 1 == count {
                "queued"
            } else {
                "paused"
            }
        );
        assert_ne!(a.h.call("POST", &path, None, body).await.0, 200);
    }
    a.run(&id, "completed").await;
    assert_eq!(a.tts.lock().unwrap().len(), count);
    assert!(a.pending().await.is_empty());
}
#[tokio::test]
async fn workflow_owner_can_regenerate_a_target_and_accept_only_the_auditioned_take() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    a.configure(json!({"analyze":analysis(),"limit":1})).await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let item = a.pending().await.remove(0);
    assert_eq!(item["takes"].as_array().unwrap().len(), 2, "{item}");
    let path = format!("{PENDING}/{id}/1");
    let body = json!({"action":"regenerate","attempt":0,"digest":item["takes"][0]["digest"],"rule":"银行 - hang2","confirm_synthesis":true,"remaining":item["remaining"]});
    let mut bad = body.clone();
    bad["rule"] = json!("不存在 - - zai4");
    assert_eq!(a.h.call("POST", &path, None, bad).await.0, 422);
    let resp = a.h.call("POST", &path, None, body.clone()).await;
    assert_eq!(resp.0, 200, "{:?}", resp.1);
    assert_ne!(a.h.call("POST", &path, None, body.clone()).await.0, 200);
    a.run(&id, "paused").await;
    assert_ne!(a.h.call("POST", &path, None, body).await.0, 200);
    let item = a.pending().await.remove(0);
    assert_eq!(item["takes"].as_array().unwrap().len(), 3);
    assert_eq!(item["remaining"], 2);
    assert!(item["takes"][0]["evidence"]["signal"]["duration_ms"].is_number());
    assert_eq!(item["takes"][0]["evidence"]["transcript"], Value::Null);
    assert_eq!(item["takes"][2]["evidence"], json!({}));
    assert!(a.tts.lock().unwrap().last().unwrap()["input"]
        .as_str()
        .unwrap()
        .contains("[h]"));
    let digest = item["takes"][2]["digest"].as_str().unwrap();
    let audio = format!("{path}/3/{digest}");
    assert_eq!(a.h.auto_preview(&audio).await.len(), 32);
    let choice = json!({"action":"accept","attempt":3,"digest":digest});
    let mut bad = choice.clone();
    bad["digest"] = json!("0".repeat(64));
    assert_eq!(a.h.call("POST", &path, None, bad).await.0, 404);
    assert_eq!(a.h.call("POST", &path, None, choice).await.0, 200);
    assert_eq!(a.h.call("GET", &audio, None, Value::Null).await.0, 404);
    a.run(&id, "completed").await;
    assert_eq!(a.stats(&id).await, (1, 1, 1, 0));
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text", "text"]);
}

#[tokio::test]
async fn enrollment_invalidates_only_when_an_active_dependency_changes() {
    for with_provider in [false, true] {
        let mut a = Trial::setup(Mode::Clean, 0).await;
        a.configure(if with_provider {
            json!({"analyze":analysis()})
        } else {
            json!({})
        })
        .await;
        let id = a.submit().await;
        let mut tx = a.f.w.pool.begin().await.unwrap();
        assert!(crate::tts::reading_ai::automatic::authorized(&mut tx, &id)
            .await
            .unwrap());
        // Neither adding an independent detector nor editing the follow-along
        // model changes the destinations of this in-flight generation.
        sqlx::query("INSERT INTO reading_models(id,name,model,service,base_url,enabled,shared,version,timeout_seconds,max_output_tokens)
          VALUES('unused','unused','hanziflow','hanziflow','http://example.invalid/v1',1,1,1,30,512)")
          .execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE stt_settings SET version=version+1,routes=json_set(routes,'$.alignment.model','mock-model')")
          .execute(&mut *tx).await.unwrap();
        assert!(crate::tts::reading_ai::automatic::authorized(&mut tx, &id)
            .await
            .unwrap());
        sqlx::query("UPDATE reading_models SET version=version+1 WHERE service='openai'")
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(
            crate::tts::reading_ai::automatic::authorized(&mut tx, &id)
                .await
                .unwrap(),
            !with_provider
        );
        tx.commit().await.unwrap();
        a.run(&id, if with_provider { "failed" } else { "completed" })
            .await;
        assert!(a.calls.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn unavailable_retake_keeps_original_on_resume_and_never_repeats_reserved_send() {
    let mut a = Trial::setup(Mode::UnavailableRetake, 0).await;
    a.configure(json!({"analyze":analysis(),"retake":true,"limit":1}))
        .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    assert!(a.pending().await.is_empty());
    a.f.control(&id, "resume").await;
    a.run(&id, "paused").await;
    assert_eq!(a.tts.lock().unwrap().len(), 2);
    let part = a.pending().await.remove(0);
    assert_eq!(part["takes"].as_array().unwrap().len(), 1);
    let path = format!("{PENDING}/{id}/1");
    let decision = json!({"action":"accept","attempt":0,"digest":part["takes"][0]["digest"]});
    assert_eq!(a.h.call("POST", &path, None, decision).await.0, 200);
    a.run(&id, "completed").await;
    assert_eq!(a.stats(&id).await, (1, 0, 1, 0));
    assert_eq!(a.calls.lock().unwrap().as_slice(), ["text"]);
}

#[tokio::test]
async fn last_resort_listening_starts_after_local_rechecks_and_needs_both_votes() {
    for listen in ["fallback", "suspect", "off"] {
        let mut a = Trial::setup(Mode::Repair, 0).await;
        a.configure(json!({"analyze":analysis(),"limit":1,"listen":listen}))
            .await;
        let id = a.submit().await;
        a.run(
            &id,
            if listen == "off" {
                "paused"
            } else {
                "completed"
            },
        )
        .await;
        let calls = a.calls.lock().unwrap().clone();
        if listen == "off" {
            assert_eq!(calls, ["text", "text"]);
        } else {
            assert_eq!(
                &calls[..4],
                if listen == "fallback" {
                    ["text", "text", "listen", "listen"]
                } else {
                    ["text", "listen", "text", "listen"]
                }
            );
            assert_eq!(calls.len(), 6);
            assert!(calls[4..].contains(&"ab".to_owned()) && calls[4..].contains(&"ba".to_owned()));
        }
    }
}

#[tokio::test]
async fn export_contract_fixtures_workflow_and_review_queue() {
    let mut a = Trial::setup(Mode::Unsure, 0).await;
    let addr = a.url;
    let base = format!("http://speech.fixture.invalid:{}/v1", addr.port());
    let hf = json!({"service":"hanziflow","base_url":base,"name":"Detector","model":"hanziflow",
      "max_output_tokens":512,"timeout_seconds":15,"enabled":true,"shared":true,"api_key_action":"keep"});
    let saved = a.h.call("POST", "/admin/reading-models", None, hf).await;
    assert_eq!(saved.0, 201, "{}", saved.1);
    let policy = a.configure(json!({"analyze":analysis(),"limit":1})).await;
    let (status, admin) = a.h.call("GET", SETTINGS, None, Value::Null).await;
    assert_eq!(status, 200);
    let version = format!("\"{}\"", admin["version"]);
    let consent = json!({"consent":true});
    let probe = "/admin/speech-workflow/test/hanziflow";
    assert_eq!(
        a.h.call("POST", probe, Some(&version), json!({"consent":false}))
            .await
            .0,
        422
    );
    let result = crate::stt::TEST_SPEECH_ADDR
        .scope(
            addr,
            a.h.call("POST", probe, Some(&version), consent.clone()),
        )
        .await;
    assert_eq!(result.0, 200, "{}", result.1);
    assert!(result.1["message"].as_str().unwrap().contains("2 个"));
    let id = a.submit().await;
    a.run(&id, "paused").await;
    let (status, queue) = a.h.call("GET", PENDING, None, Value::Null).await;
    assert_eq!(status, 200);
    let part = &queue["items"][0];
    let take = &part["takes"][0];
    assert!(part["takes"].as_array().unwrap().len() > 1);
    let choice = json!({"action":"accept","attempt":0,"digest":take["digest"]});
    let accepted =
        a.h.call("POST", &format!("{PENDING}/{id}/1"), None, choice.clone())
            .await;
    assert_eq!(accepted.0, 200);
    let mut more = Trial::setup(Mode::Multiple, 0).await;
    more.configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let another = more.submit().await;
    more.run(&another, "paused").await;
    let items = more.pending().await;
    let originals = json!({"confirm_originals":true,"selections":selections(&items[..1])});
    let bulk = more
        .h
        .call(
            "POST",
            &format!("{PENDING}/{another}/originals"),
            None,
            originals.clone(),
        )
        .await;
    assert_eq!(bulk.0, 200, "{}", bulk.1);
    more.configure(json!({"listen":"suspect"})).await;
    let request = listen(&more.pending().await);
    let queued = more
        .h
        .call(
            "POST",
            &format!("{PENDING}/{another}/listen"),
            None,
            request.clone(),
        )
        .await;
    assert_eq!(queued.0, 200, "{}", queued.1);
    let mut local = Trial::setup(Mode::Unsure, 0).await;
    local
        .configure(json!({"analyze":analysis(),"retake":false}))
        .await;
    let held = local.submit().await;
    local.run(&held, "paused").await;
    let finish = finish::request(&local.pending().await, "best");
    let scheduled = local
        .h
        .call(
            "POST",
            &format!("{PENDING}/{held}/finish"),
            None,
            finish.clone(),
        )
        .await;
    assert_eq!(scheduled.0, 200, "{}", scheduled.1);
    local.f.control(&held, "pause").await;
    let (code, paused) = local
        .h
        .call("GET", &format!("/jobs/{held}/narration"), None, Value::Null)
        .await;
    assert_eq!(code, 200, "{paused}");
    let resolution = json!({"confirm":true, "action":"review",
        "remaining":paused["summary"]["finishing"]["remaining"],
        "paused_at_ms":paused["activity"]["paused_at_ms"]});
    let released = local
        .h
        .call(
            "POST",
            &format!("/jobs/{held}/narration/resolve"),
            None,
            resolution.clone(),
        )
        .await;
    assert_eq!(released.0, 200, "{} {paused}", released.1);
    let edit = json!({"settings":admin["settings"],"stt":admin["stt"]});
    let dto = json!({"WorkflowEdit":edit,"WorkflowSettings":admin["settings"],"WorkflowAdmin":admin,
        "TextRoute":admin["settings"]["analyze"],"SttRoute":admin["stt"]["automatic"],"SttRouting":admin["stt"],
        "ReviewSelections":originals["selections"],"ReviewOriginals":originals,"ReviewListen":request,"ReviewFinish":finish,
        "WorkflowPolicy":policy,"ReviewPart":part,"ReviewTake":take,"ReviewDecision":choice});
    let wires = json!([
        {"method":"get","path":SETTINGS,"status":200,"response":admin},
        {"method":"put","path":SETTINGS,"status":200,"request":edit,"response":admin},
        {"method":"get","path":"/speech-workflow","status":200,"response":policy},
        {"method":"post","path":"/admin/speech-workflow/test/{target}","status":200,"request":consent,"response":result.1},
        {"method":"get","path":PENDING,"status":200,"response":queue},
        {"method":"post","path":"/narration-reviews/{id}/originals","status":200,"request":originals,"response":bulk.1},
        {"method":"post","path":"/narration-reviews/{id}/listen","status":200,"request":request,"response":queued.1},
        {"method":"post","path":"/narration-reviews/{id}/finish","status":200,"request":finish,"response":scheduled.1},
        {"method":"get","path":"/jobs/{id}/narration","status":200,"response":paused},
        {"method":"post","path":"/jobs/{id}/narration/resolve","status":200,"request":resolution,"response":released.1},
        {"method":"post","path":"/narration-reviews/{id}/{part}","status":200,"request":choice,"response":accepted.1}
    ]);
    if let Ok(root) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let root = std::path::Path::new(&root);
        std::fs::write(root.with_file_name("workflow-dto.json"), dto.to_string()).unwrap();
        std::fs::write(root.with_file_name("workflow-wire.json"), wires.to_string()).unwrap();
    }
}

#[tokio::test]
async fn workflow_uses_separate_compatible_models_and_never_reuses_a_key_at_a_changed_url() {
    let mut a = Trial::setup(Mode::Clean, 0).await;
    let addr = a.url;
    let base = format!("http://speech.fixture.invalid:{}/v1", addr.port());
    let mut local = json!({"service":"local","base_url":base,"name":"Local","model":"local-default",
        "max_output_tokens":1536,"timeout_seconds":15,"enabled":true,"shared":true,
        "api_key_action":"replace","api_key":"synthetic-auto-test"});
    let saved =
        a.h.call("POST", "/admin/reading-models", None, local.clone())
            .await;
    assert_eq!(saved.0, 201, "{}", saved.1);
    assert!(!saved.1.to_string().contains("synthetic-auto-test"));
    assert_eq!(
        a.h.call("POST", "/admin/reading-models", None, local.clone())
            .await
            .0,
        422
    );
    local["api_key_action"] = json!("keep");
    local.as_object_mut().unwrap().remove("api_key");
    local["base_url"] = json!("http://other.invalid/v1");
    let path = format!("/admin/reading-models/{}", saved.1["id"].as_str().unwrap());
    assert_eq!(a.h.call("PUT", &path, Some("\"1\""), local).await.0, 422);
    let policy = a
        .configure(json!({
            "segment":{"service":"local","model":"local-layout"},
            "annotate":{"service":"local","model":"local-reading"},
            "analyze":analysis(),"retake":false
        }))
        .await;
    let disclosure = policy["steps"].to_string();
    assert!(disclosure.contains("speech.fixture.invalid") && disclosure.contains("api.openai.com"));
    assert!(!disclosure.contains("astra") && !disclosure.contains("local-default"));
    let id = a.submit().await;
    crate::stt::TEST_SPEECH_ADDR
        .scope(addr, a.run(&id, "completed"))
        .await;
    assert_eq!(
        a.calls.lock().unwrap().as_slice(),
        ["local-layout", "local-reading", "text"]
    );
    assert!(a.tts.lock().unwrap()[0]["input"]
        .as_str()
        .unwrap()
        .contains("[h]"));
}

#[tokio::test]
async fn workflow_stt_purposes_have_independent_destinations_and_a_shared_quality_grant() {
    let mut a = Trial::setup(Mode::Clean, 0).await;
    let (_, mut body) = a.h.call("GET", SETTINGS, None, Value::Null).await;
    let version = format!(
        "\"{}\"",
        body.as_object_mut().unwrap().remove("version").unwrap()
    );
    body["allow_quality"] = json!(true);
    body["stt"]["manual"] = json!({"service":"openai","model":"gpt-transcribe"});
    assert_eq!(
        a.h.call("PUT", SETTINGS, Some(&version), body.clone())
            .await
            .0,
        422
    );
    body["stt"]["manual"]["model"] = json!("whisper-1");
    body["stt"]["automatic"] = json!({"service":"openai","model":"gpt-transcribe"});
    let (status, result) =
        a.h.call("PUT", SETTINGS, Some(&version), body.clone())
            .await;
    assert_eq!(status, 200, "{result}");
    let mut c = a.f.w.pool.acquire().await.unwrap();
    let local = crate::stt::Config::load(&mut c).await.unwrap();
    assert!(local.view.generation_quality && !local.official() && local.envelope.is_none());
    for (role, model) in [
        ("automatic", "gpt-transcribe"),
        ("manual", "whisper-1"),
        ("alignment", ""),
    ] {
        let route = crate::stt::Config::routed(&mut c, role).await.unwrap();
        if role == "alignment" {
            assert!(!route.official() && route.view.endpoint_url == local.view.endpoint_url);
        } else {
            assert!(route.official());
            assert_eq!(route.view.model, model);
            assert_eq!(
                route.view.endpoint_url,
                "https://api.openai.com/v1/audio/transcriptions"
            );
            assert_eq!(
                route.secret().unwrap().unwrap().as_str(),
                "synthetic-auto-test"
            );
        }
    }
    drop(c);
    body["settings"]["mode"] = json!("standard");
    body["settings"]["transcribe"] = json!(true);
    body["allow_quality"] = json!(false);
    let version = format!("\"{}\"", result["version"]);
    assert_eq!(a.h.call("PUT", SETTINGS, Some(&version), body).await.0, 422);
    assert!(a.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn workflow_upgrade_preserves_encrypted_connections_but_revokes_legacy_listening() {
    use crate::tts::reading_ai::workflow as policy;
    use sqlx::{Connection, Row};
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join("before-workflow");
    fs::create_dir(&scripts).unwrap();
    for m in crate::db::MIGRATOR.iter().filter(|m| m.version <= 39) {
        fs::write(
            scripts.join(format!("{:04}_old.sql", m.version)),
            m.sql.as_bytes(),
        )
        .unwrap();
    }
    let db = dir.path().join("existing.sqlite");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&db)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(scripts.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let ring = ensure_test_keyring();
    let mut old = vec![];
    for shared in [true, false] {
        let id = uuid::Uuid::new_v4();
        let encrypted =
            tts::secrets::encrypt(&ring, id, "reading-ai", "synthetic-old-connection").unwrap();
        sqlx::query("INSERT INTO reading_models(id,name,model,secret_envelope,enabled,shared,version,timeout_seconds,max_output_tokens,repair_limit)
            VALUES(?,'Test','prior-text',?,1,?,4,60,1536,6)").bind(id.to_string()).bind(&encrypted).bind(shared).execute(&pool).await.unwrap();
        old.push((id, encrypted));
    }
    let key = tts::secrets::encrypt(
        &ring,
        uuid::Uuid::parse_str(crate::stt::ID).unwrap(),
        "stt",
        "synthetic-local-recognizer",
    )
    .unwrap();
    sqlx::query("UPDATE stt_settings SET model='existing-stt',endpoint_url='http://speech.fixture.invalid/v1/audio/transcriptions',
        enabled=1,generation_quality=1,secret_envelope=?").bind(&key).execute(&pool).await.unwrap();
    pool.close().await;
    crate::db::migrate(&db).await.unwrap();
    let mut c = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
    )
    .await
    .unwrap();
    let site = policy::Site::load(&mut c).await.unwrap();
    assert_eq!(site.settings.mode, policy::Mode::Disabled);
    assert_eq!(site.settings.listen, policy::Listen::Off);
    assert_eq!(site.settings.tone_policy, Some(policy::TonePolicy::Lenient));
    assert!(!site.settings.tones);
    for (i, (id, envelope)) in old.iter().enumerate() {
        let r = sqlx::query("SELECT * FROM reading_models WHERE id=?")
            .bind(id.to_string())
            .fetch_one(&mut c)
            .await
            .unwrap();
        assert_eq!(
            r.get::<&str, _>("service"),
            if i == 0 { "openai" } else { "archived" }
        );
        assert_eq!(r.get::<bool, _>("enabled"), i == 0);
        assert_eq!(r.get::<bool, _>("shared"), i == 0);
        assert_eq!(r.get::<i64, _>("version"), 5);
        assert_eq!(r.get::<i64, _>("repair_limit"), 0);
        assert_eq!(r.get::<Vec<u8>, _>("secret_envelope"), *envelope);
        assert_eq!(
            tts::secrets::decrypt(&ring, *id, "reading-ai", envelope)
                .unwrap()
                .as_str(),
            "synthetic-old-connection"
        );
    }
    for role in ["manual", "automatic", "alignment"] {
        let stt = crate::stt::Config::routed(&mut c, role).await.unwrap();
        assert_eq!(stt.view.model, "existing-stt");
        assert!(stt.view.enabled && stt.view.generation_quality && !stt.official());
        assert_eq!(stt.envelope.as_ref(), Some(&key));
        assert_eq!(
            stt.secret().unwrap().unwrap().as_str(),
            "synthetic-local-recognizer"
        );
    }
}

#[tokio::test]
async fn cancel_during_plan_page_discards_prefix_without_dispatch() {
    let mut a = Trial::setup(Mode::Long, 0).await;
    a.configure(json!({"mode":"required","retake":false})).await;
    let id = a.submit().await;
    let pool = &a.f.w.pool;
    sqlx::query("CREATE TRIGGER cancel_page AFTER INSERT ON tts_job_chunks WHEN new.ordinal=255 BEGIN UPDATE tts_jobs SET control='cancel' WHERE id=new.job_id; END")
        .execute(pool).await.unwrap();
    a.run(&id, "canceled").await;
    assert!(a.tts.lock().unwrap().is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_job_chunks WHERE job_id=?")
            .bind(&id)
            .fetch_one(&a.f.w.pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
            .fetch_one(&a.f.w.pool)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn required_long_section_replays_windows_reviews_late_audio_and_publishes_once() {
    let mut a = Trial::setup(Mode::Long, 0).await;
    a.configure(
        json!({"mode":"required","segment":analysis(),"annotate":analysis(),"retake":false}),
    )
    .await;
    let id = a.submit().await;
    let pool = a.f.w.pool.clone();
    a.run(&id, "paused").await;
    assert_eq!(a.calls.lock().unwrap().len(), 1);
    assert!(a.tts.lock().unwrap().is_empty());

    // Commit one page then pause. Expire the next lease on page two.
    // Neither prefix may authorize a synthesis or a publication.
    sqlx::query("CREATE TRIGGER stop_page AFTER INSERT ON tts_job_chunks WHEN new.ordinal=127 BEGIN UPDATE tts_jobs SET control='pause' WHERE id=new.job_id; END").execute(&pool).await.unwrap();
    a.f.control(&id, "resume").await;
    a.run(&id, "paused").await;
    let prefix = async || {
        sqlx::query_as::<_,(i64,i64)>("SELECT chunks_total,(SELECT count(*) FROM tts_job_chunks WHERE job_id=j.id) FROM tts_jobs j WHERE j.id=?").bind(&id).fetch_one(&pool).await.unwrap()
    };
    assert_eq!(prefix().await, (0, 128));
    sqlx::query("CREATE TRIGGER expire_page AFTER INSERT ON tts_job_chunks WHEN new.ordinal=255 BEGIN UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=new.job_id; END").execute(&pool).await.unwrap();
    a.f.control(&id, "resume").await;
    a.run(&id, "running").await;
    assert_eq!(prefix().await, (0, 256));
    assert!(a.tts.lock().unwrap().is_empty());
    a.f.w.recover().await.unwrap();

    // Paid work committed before the pause remains reusable.
    sqlx::query("CREATE TRIGGER paid_page AFTER UPDATE OF status ON tts_job_chunks WHEN new.ordinal=127 AND new.status='done' BEGIN UPDATE tts_jobs SET control='pause' WHERE id=new.job_id; END").execute(&pool).await.unwrap();
    a.run(&id, "paused").await;
    assert_eq!(a.tts.lock().unwrap().len(), 128);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    a.f.control(&id, "resume").await;
    a.run(&id, "paused").await;
    assert_eq!(a.calls.lock().unwrap().len(), 6);
    let mut items = Vec::new();
    let mut cursor = 0;
    loop {
        let (status, page) =
            a.h.call(
                "GET",
                &format!("{PENDING}?job={id}&after={cursor}"),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, 200);
        items.extend_from_slice(page["items"].as_array().unwrap());
        let Some(next) = page["next"].as_i64() else {
            break;
        };
        assert!(next > cursor);
        cursor = next;
    }
    assert_eq!(items.len(), 34);
    assert_eq!(items[0]["part"], 513);
    let digest = items[0]["takes"][0]["digest"].as_str().unwrap();
    let path = format!("{PENDING}/{id}/513");
    assert_eq!(
        a.h.auto_preview(&format!("{path}/0/{digest}")).await.len(),
        32
    );
    let choice = json!({"action":"accept","attempt":0,"digest":digest});
    assert_eq!(a.h.call("POST", &path, None, choice).await.0, 200);
    // A separate no-listening grant spans two worker pages of held recordings.
    let body = finish::request(&items[1..], "best");
    let before = a.tts.lock().unwrap().len();
    assert_eq!(
        a.h.call("POST", &format!("{PENDING}/{id}/finish"), None, body)
            .await
            .0,
        200
    );
    a.run(&id, "completed").await;
    assert_eq!(a.tts.lock().unwrap().len(), before);
    assert_eq!(a.calls.lock().unwrap().len(), 6);
    let count = a.tts.lock().unwrap().len();
    assert!(count > 512);
    assert_eq!(a.stats(&id).await, (count as i64, 0, 0, 0));
    let (status, report) =
        a.h.call("GET", &format!("/jobs/{id}/narration"), None, Value::Null)
            .await;
    assert_eq!(status, 200);
    assert_eq!(report["total"], count);
    assert_eq!(report["summary"]["requests"], 6);
    let results: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT chunk_map_json,planner_json,duration_ms FROM audio_renditions WHERE section_id=?",
    )
    .bind(&a.section)
    .fetch_all(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(results.len(), 1);
    let (map, plan, ms) = &results[0];
    assert!(*ms > 4000 * count as i64);
    let policy: Value = serde_json::from_str(plan).unwrap();
    assert_eq!(
        policy["phrasing"],
        json!({"protect":[12161],"prefer":[12163]})
    );
    let spans: Vec<Value> = serde_json::from_str(map).unwrap();
    assert_eq!(spans.len(), count);
    let mut full = String::new();
    for (packet, span) in a.tts.lock().unwrap().iter().zip(spans) {
        let input = packet["input"].as_str().unwrap();
        assert!(input.chars().count() <= 88);
        assert_eq!(span["start_char"], full.chars().count());
        full.push_str(input);
        assert_eq!(span["end_char"], full.chars().count());
    }
    assert_eq!(full, long_source());
    let (asset, path, size): (String, String, i64) =
        sqlx::query_as("SELECT id,file_path,byte_size FROM audio_renditions")
            .fetch_one(&pool)
            .await
            .unwrap();
    let file = tokio::fs::File::open(a.f.w.files.resolve(&path).unwrap())
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("range", format!("bytes={}-", size - 64).parse().unwrap());
    let response = crate::audio::serve::opened(file, &asset, headers, Method::GET)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        axum::body::to_bytes(response.into_body(), 64)
            .await
            .unwrap()
            .len(),
        64
    );

    // Simulate a dense report on this completed job, including a late page.
    sqlx::query("UPDATE tts_auto_calls SET result=json_set(result,'$.tone_note',json('true')) WHERE job_id=? AND kind='decision' AND ordinal<512").bind(&id).execute(&pool).await.unwrap();
    let mut after = 0;
    for page in 1..=5 {
        let (status, body) =
            a.h.call(
                "GET",
                &format!("/jobs/{id}/narration?after={after}"),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, 200);
        assert_eq!(body["summary"]["checked"], count);
        if page <= 4 {
            after = page * 128;
            assert_eq!(body["next"], after);
            assert_eq!(body["tone_notes"].as_array().unwrap().len(), 128);
        } else {
            assert_eq!(body["choices"][0]["part"], 513);
            assert_eq!(body["choices"][33]["part"], 546);
            assert_eq!(body["choices"][33]["finish"], "only");
            assert!(body["next"].is_null());
        }
    }
}

#[tokio::test]
async fn long_section_replays_windows_and_keeps_manual_plan_when_hints_split_seed() {
    let mut a = Trial::setup(Mode::LongSeed, 0).await;
    a.configure(
        json!({"mode":"required","segment":analysis(),"annotate":analysis(),"retake":false}),
    )
    .await;
    // The second window fits one packet until every 行 expands to [h][áng].
    a.input["cosy_seed_phrases"] = json!(format!("77 {SEED_ANCHOR}"));
    a.input["cosy_readings"] = json!("音乐 - yue4");
    let id = a.submit().await;
    a.run(&id, "paused").await;
    assert_eq!(a.calls.lock().unwrap().len(), 1);
    a.f.control(&id, "resume").await;
    a.run(&id, "completed").await;
    assert_eq!(a.calls.lock().unwrap().len(), 2);
    let result: String = sqlx::query_scalar(
        "SELECT result FROM tts_auto_calls WHERE job_id=? AND ordinal=-2 AND kind='reading'",
    )
    .bind(&id)
    .fetch_one(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()[1],
        json!(["银行 - hang2"])
    );
    let (original, effective, count, expected): (String, String, i64, Option<String>) =
        sqlx::query_as(
            "SELECT j.planner_json,a.effective_plan,a.readings,a.expected_readings
             FROM tts_jobs j JOIN tts_auto_jobs a ON a.job_id=j.id WHERE j.id=?",
        )
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(effective, original);
    assert_eq!((count, expected), (0, None));
    let packets = a.tts.lock().unwrap();
    assert_eq!(packets.len(), 2);
    assert_eq!(packets[0]["seed"], 123);
    assert!(packets[0]["input"].as_str().unwrap().contains('['));
    assert_eq!(packets[1]["seed"], 77);
    assert_eq!(packets[1]["input"], SEED_ANCHOR);
}

#[tokio::test]
async fn required_long_batch_binds_preview_and_revokes_between_windows() {
    let mut a = Trial::setup(Mode::Long, 0).await;
    a.configure(
        json!({"mode":"required","segment":analysis(),"annotate":analysis(),"retake":false}),
    )
    .await;
    let id = submit_long_batch(&a).await;
    a.run(&id, "paused").await;
    sqlx::query("UPDATE reading_models SET enabled=0,shared=0,version=version+1")
        .execute(&a.f.w.pool)
        .await
        .unwrap();
    a.f.control(&id, "resume").await;
    a.run(&id, "failed").await;
    assert_eq!(a.calls.lock().unwrap().len(), 1);
    assert!(a.tts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn long_section_migration_preserves_sparse_review_cursors_and_cleanup() {
    use sqlx::{Connection, Executor};
    let mut c = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    for m in crate::db::MIGRATOR.iter().filter(|m| m.version <= 42) {
        c.execute(m.sql.as_ref()).await.unwrap();
    }
    // Only the parent job is synthetic. Exercise both historic tables and
    // their actual release triggers with live paths and an unsettled call.
    c.execute("PRAGMA foreign_keys=OFF;
    INSERT INTO tts_auto_jobs(job_id,profile_id,profile_version,provider_version,repair_limit) VALUES('j','site-workflow',1,1,1);
    INSERT INTO tts_auto_calls(rowid,job_id,ordinal,attempt,kind,fingerprint,file_path) VALUES(9,'j',-1,0,'reading','old',NULL),(55,'j',127,0,'candidate','hash','held.mp3');
    INSERT INTO tts_review_listens VALUES('j',127,0,1,'pending');
    PRAGMA foreign_keys=ON;").await.unwrap();
    c.execute(include_str!(
        "../../../../../../migrations/0043_long_narration.sql"
    ))
    .await
    .unwrap();
    c.execute(include_str!(
        "../../../../../../migrations/0044_narration_finish.sql"
    ))
    .await
    .unwrap();
    let grant: Option<String> = sqlx::query_scalar("SELECT finish_mode FROM tts_auto_jobs")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert!(grant.is_none());
    c.execute("INSERT INTO tts_finish_parts(rowid,job_id,ordinal,first_try,tries,use_text) VALUES(73,'j',511,3,2,1)")
        .await
        .unwrap();
    c.execute(
        "PRAGMA foreign_keys=OFF;
        INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,planner_sends,qwen_split)
        VALUES('j',0,0,1,'done',1,0),('j',1,1,2,'pending',2,0),('j',2,2,3,'pending',0,0),
              ('j',3,3,4,'pending',3,0),('j',4,4,5,'pending',1,1);
        PRAGMA foreign_keys=ON;",
    )
    .await
    .unwrap();
    c.execute(include_str!(
        "../../../../../../migrations/0045_streaming_narration.sql"
    ))
    .await
    .unwrap();
    let sends: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT planner_sends,sending FROM tts_job_chunks WHERE job_id='j' ORDER BY ordinal",
    )
    .fetch_all(&mut c)
    .await
    .unwrap();
    assert_eq!(
        sends,
        [(1, false), (2, true), (0, false), (3, true), (1, true)]
    );

    let grant: (i64, i64, i64, i64, bool) =
        sqlx::query_as("SELECT rowid,ordinal,first_try,tries,use_text FROM tts_finish_parts")
            .fetch_one(&mut c)
            .await
            .unwrap();
    assert_eq!(grant, (73, 511, 3, 2, true));
    c.execute("INSERT INTO tts_finish_parts VALUES('j',8051,3,2,1,NULL,NULL)")
        .await
        .unwrap();
    assert!(c
        .execute("INSERT INTO tts_finish_parts VALUES('j',8052,5,2,1,NULL,NULL)")
        .await
        .is_err());
    let rows: Vec<i64> = sqlx::query_scalar("SELECT rowid FROM tts_auto_calls ORDER BY rowid")
        .fetch_all(&mut c)
        .await
        .unwrap();
    assert_eq!(rows, [9, 55]);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT outcome FROM tts_review_listens")
            .fetch_one(&mut c)
            .await
            .unwrap(),
        "pending"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions")
            .fetch_one(&mut c)
            .await
            .unwrap(),
        0
    );
    c.execute("INSERT INTO tts_auto_calls(job_id,ordinal,attempt,kind,fingerprint) VALUES('j',-42,0,'reading','new'),('j',8051,0,'decision','new');
    INSERT INTO tts_review_listens VALUES('j',8051,0,1,'selected');
    DELETE FROM tts_auto_calls WHERE rowid=55;").await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT rel_path FROM file_deletions")
            .fetch_one(&mut c)
            .await
            .unwrap(),
        "held.mp3"
    );
}

#[tokio::test]
async fn long_section_uncertain_window_is_never_resent() {
    let mut a = Trial::setup(Mode::Long, 0).await;
    a.configure(
        json!({"mode":"required","segment":analysis(),"annotate":analysis(),"retake":false}),
    )
    .await;
    let id = a.submit().await;
    a.run(&id, "paused").await;
    sqlx::query(
        "UPDATE tts_auto_calls SET result=NULL WHERE job_id=? AND ordinal=-1 AND kind='reading'",
    )
    .bind(&id)
    .execute(&a.f.w.pool)
    .await
    .unwrap();
    a.f.control(&id, "resume").await;
    a.run(&id, "paused").await;
    let reason: String = sqlx::query_scalar("SELECT error_code FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    assert_eq!(reason, "AUTO_UNCERTAIN");
    assert_eq!(a.calls.lock().unwrap().len(), 1);
    assert!(a.tts.lock().unwrap().is_empty());
}

async fn submit_long_batch(a: &Trial) -> String {
    let path = format!("/books/{}/generate-batch", a.f.book);
    let mut body =
        json!({"scope":{"kind":"book"},"preset_id":a.input["preset_id"],"skip_existing":false});
    let (status, preview) =
        a.h.planner_post(&format!("{path}/preview"), &body, "preview", HEADER)
            .await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["will_queue"], 1);
    body["cosy_auto"] = a.input["cosy_auto"].clone();
    assert_eq!(
        a.h.planner_post(&path, &body, "long-batch", HEADER).await.0,
        412
    );
    body["cosy_auto"]["scope_token"] = preview["automatic"]["scope_token"].clone();
    let (status, result) = a.h.planner_post(&path, &body, "long-batch", HEADER).await;
    assert_eq!(status, 201, "{result}");
    let id: String = sqlx::query_scalar("SELECT job_id FROM tts_auto_jobs")
        .fetch_one(&a.f.w.pool)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn required_long_batch_separate_routes_publish_without_intervention() {
    let mut a = Trial::setup(Mode::LongBatch, 0).await;
    a.configure(json!({"mode":"required","segment":analysis(),"annotate":{"service":"openai","model":"annotation-test"},"retake":false})).await;
    let id = submit_long_batch(&a).await;
    a.run(&id, "completed").await;
    assert_eq!(a.calls.lock().unwrap().len(), 4);
    let count = a.tts.lock().unwrap().len();
    assert!(count > 128);
    assert_eq!(a.stats(&id).await, (count as i64, 0, 0, 0));
    let results: Vec<i64> = sqlx::query_scalar(
        "SELECT json_array_length(chunk_map_json) FROM audio_renditions WHERE section_id=?",
    )
    .bind(&a.section)
    .fetch_all(&a.f.w.pool)
    .await
    .unwrap();
    assert_eq!(results, [count as i64]);
}
