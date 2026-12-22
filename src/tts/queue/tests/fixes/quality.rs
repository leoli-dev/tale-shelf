use super::*;
use uuid::Uuid;

pub(in crate::tts::queue::tests) async fn post(
    h: &Http,
    path: &str,
    body: &Value,
    version: i64,
    key: &str,
) -> (u16, Value) {
    let response = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1{path}"))
                .header("origin", "https://localhost")
                .header("cookie", &h.cookie)
                .header("x-csrf-token", &h.csrf)
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .header("x-quality-external-stt-and-charges-consent", version)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    (
        response.status().as_u16(),
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap(),
    )
}

pub(in crate::tts::queue::tests) async fn configure(f: &Fixture, model: &str) {
    sqlx::query("UPDATE stt_settings SET enabled=1,generation_quality=1,model=?,endpoint_url='http://quality-stt:8000/v1/audio/transcriptions',segment_max_seconds=10")
        .bind(model).execute(&f.w.pool).await.unwrap();
}

pub(super) async fn contract() -> Vec<Value> {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let mut wires = vec![];
    let policy = "/jobs/quality-policy";
    let (s, v) = h.call("GET", policy, None, Value::Null).await;
    assert_eq!(s, 200);
    assert_eq!(v["recipient"], Value::Null);
    wires.push(json!({"path":policy,"method":"get","status":200,"response":v}));
    let section = f.section("风吹过小桥").await;
    let generate = format!("/sections/{section}/generate");
    let input = json!({"preset_id":f.model});
    let key = Uuid::new_v4().to_string();
    assert_eq!(post(&h, &generate, &input, 1, &key).await.0, 422);
    configure(&f, "offline").await;
    // No network access in CI. Block locally at the STT health gate.
    sqlx::query("UPDATE stt_settings SET health_status='auth_failed'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (s, v) = post(&h, &generate, &input, 1, &key).await;
    assert_eq!(s, 201);
    assert_eq!(post(&h, &generate, &input, 1, &key).await.1, v);
    assert_eq!(post(&h, &generate, &input, 2, &key).await.0, 422);
    let id = v["id"].as_str().unwrap();
    f.run(id).await;
    assert_eq!(f.status(id).await, "paused");
    let path = format!("/jobs/{id}/quality");
    let (s, v) = h.call("GET", &path, None, Value::Null).await;
    assert_eq!(s, 200);
    assert_eq!(v["state"], "unavailable");
    assert_eq!(v["requests"], 0);
    assert_eq!(v["current_revision"], true);
    assert!(v["model_key"].is_string());
    assert!(v["reference_voice_id"].is_null());
    let audio = h
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            None,
            Value::Null,
        )
        .await
        .1;
    assert_eq!(audio["active_jobs"][0]["quality"]["state"], "unavailable");
    wires.push(json!({"path":"/jobs/{id}/quality","method":"get","status":200,"response":v}));
    let (s, err) = h
        .call("GET", &format!("{path}/wrong/preview"), None, Value::Null)
        .await;
    assert_eq!(s, 404);
    wires.push(json!({"path":"/jobs/{id}/quality/{digest}/preview","method":"get","status":404,"response":err}));
    let body = json!({"digest":v["digest"],"requests":0,"action":"retry"});
    assert_eq!(h.call("POST", &path, None, body.clone()).await.0, 422);
    let key = Uuid::new_v4().to_string();
    let (s, result) = post(&h, &path, &body, 1, &key).await;
    assert_eq!(s, 200);
    assert_eq!(post(&h, &path, &body, 1, &key).await.1, result);
    wires.push(json!({"path":"/jobs/{id}/quality","method":"post","request":body,"status":200,"response":result}));
    // A takeover must leave an uncertain window for explicit reauthorization.
    f.w.claim().await.unwrap().unwrap();
    sqlx::query("UPDATE tts_quality SET state='reserved',requests=1")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.recover().await.unwrap();
    f.run(id).await;
    let status = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(status["requests"], 1);
    assert_eq!(status["state"], "unavailable");
    assert_eq!(post(&h, &path, &body, 1, "old-request").await.0, 422);
    f.control(id, "cancel").await;
    assert!(
        apply_control(&mut f.w.pool.acquire().await.unwrap(), &f.user, id, "retry")
            .await
            .is_err()
    );
    let (s, job) = post(&h, &generate, &input, 1, "recovery-contract").await;
    assert_eq!(s, 201);
    let id = job["id"].as_str().unwrap();
    f.run(id).await;
    sqlx::query("UPDATE tts_quality SET state='review',original_windows=1 WHERE job_id=?")
        .bind(id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let path = format!("/jobs/{id}/quality");
    let view = h.call("GET", &path, None, Value::Null).await.1;
    let request = repair(&view);
    let (status, response) = post(
        &h,
        &format!("{path}/recovery"),
        &request,
        1,
        "exhaust-contract",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(response["status"], "exhausted");
    wires.push(json!({"path":"/jobs/{id}/quality/recovery","method":"post","request":request,"status":200,"response":response}));
    let job = f.add("合成质检样例").await;
    f.run(&job).await;
    let (source, revision): (String, String) =
        sqlx::query_as("SELECT result_rendition_id,section_revision_id FROM tts_jobs WHERE id=?")
            .bind(job)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    let input = json!({"revision_id":revision,"confirm_audio_and_charges":true});
    let (s, response) = post(
        &h,
        &format!("/jobs/audio/{source}/check"),
        &input,
        1,
        "check-original",
    )
    .await;
    assert_eq!(s, 200);
    wires.push(json!({"path":"/jobs/audio/{id}/check","method":"post","request":input,"status":200,"response":response}));
    wires
}

#[tokio::test]
async fn quality_batch_opt_in_and_revocation() {
    let f = Fixture::new().await;
    let h = Http::new(&f).await;
    configure(&f, "normal").await;
    f.section("第一节").await;
    f.section("第二节").await;
    let input = json!({"scope":{"kind":"book"},"skip_existing":false,"preset_id":f.model});
    let (s, v) = post(
        &h,
        &format!("/books/{}/generate-batch", f.book),
        &input,
        1,
        "batch-test",
    )
    .await;
    assert_eq!(s, 201);
    assert_eq!(v["queued"], 2);
    sqlx::query("UPDATE stt_settings SET version=2")
        .execute(&f.w.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        let id = f.w.claim().await.unwrap().unwrap();
        f.w.execute(&id).await.unwrap();
        assert_eq!(f.status(&id).await, "paused");
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM tts_quality WHERE requests=0 AND state='unavailable'"
        )
        .fetch_one(&f.w.pool)
        .await
        .unwrap(),
        2
    );
}

async fn counts() -> Value {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get("http://quality-stt:8000/")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}
async fn start(f: &Fixture, h: &Http, section: &str, model: &str) -> String {
    configure(f, model).await;
    let (s, v) = post(
        h,
        &format!("/sections/{section}/generate"),
        &json!({"preset_id":f.model}),
        1,
        &Uuid::new_v4().to_string(),
    )
    .await;
    assert_eq!(s, 201);
    v["id"].as_str().unwrap().into()
}

#[tokio::test]
#[ignore = "needs a fresh tests/quality-stt.py on an isolated Docker network"]
async fn quality_sidecar() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    configure(&f, "legacy").await;
    let old = f.add("🌙风穿过竹林来云").await;
    f.run(&old).await;
    assert_eq!(f.status(&old).await, "completed");
    assert_eq!(counts().await, json!({}));
    let (section, previous): (String, String) =
        sqlx::query_as("SELECT section_id,id FROM audio_renditions")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    sqlx::query("UPDATE sections SET selected_rendition_id=?")
        .bind(&previous)
        .execute(&f.w.pool)
        .await
        .unwrap();
    for (action, model) in [("missing", "gap"), ("repeat", "repeat"), ("approve", "gap")] {
        let sid = if model == "repeat" {
            f.section("请坐下吧").await
        } else {
            section.clone()
        };
        let id = start(&f, &h, &sid, model).await;
        f.run(&id).await;
        let path = format!("/jobs/{id}/quality");
        let v = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(v["state"], "review");
        assert_eq!(v["diagnostic"]["kind"], model);
        assert_eq!(f.status(&id).await, "paused");
        assert!(apply_control(
            &mut f.w.pool.acquire().await.unwrap(),
            &f.user,
            &id,
            "resume"
        )
        .await
        .is_err());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            1
        );
        let preview = format!("/api/v1{path}/{}/preview", v["digest"].as_str().unwrap());
        if action == "missing" {
            sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,auth_version,created_at_ms,updated_at_ms)
                SELECT 'other','other','other','other',password_hash,'user',auth_version,1,1 FROM users WHERE id=?")
                .bind(&f.user).execute(&f.w.pool).await.unwrap();
            sqlx::query("UPDATE auth_sessions SET user_id='other' WHERE user_id=?")
                .bind(&f.user)
                .execute(&f.w.pool)
                .await
                .unwrap();
            for endpoint in [&path, preview.strip_prefix("/api/v1").unwrap()] {
                assert_eq!(h.call("GET", endpoint, None, Value::Null).await.0, 404);
            }
            assert_eq!(
                post(
                    &h,
                    &path,
                    &json!({"digest":v["digest"],"action":"approve","requests":1}),
                    1,
                    "not-owner"
                )
                .await
                .0,
                404
            );
            sqlx::query("UPDATE auth_sessions SET user_id=? WHERE user_id='other'")
                .bind(&f.user)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        let media = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&preview)
                    .header("cookie", &h.cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(media.status(), 200);
        assert_eq!(media.headers()["cache-control"], "private, no-store");
        let original: String =
            sqlx::query_scalar("SELECT preview_path FROM tts_quality WHERE job_id=?")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        let file = f.w.files.resolve(&original).unwrap();
        f.w.cleanup().await.unwrap();
        assert!(file.exists());
        assert_eq!(
            post(
                &h,
                &path,
                &json!({"digest":"wrong","action":action,"requests":1}),
                1,
                "bad-hash"
            )
            .await
            .0,
            422
        );
        let decision = json!({"digest":v["digest"],"action":action,"requests":1});
        for _ in 0..2 {
            assert_eq!(post(&h, &path, &decision, 1, &id).await.0, 200);
        }
        let (a, b) = tokio::join!(f.w.cleanup(), f.w.cleanup());
        a.unwrap();
        b.unwrap();
        assert!(!file.exists());
        let bytes = to_bytes(media.into_body(), 1_000_000).await.unwrap();
        assert_eq!(v["digest"], format!("{:x}", sha2::Sha256::digest(bytes)));
        if action == "approve" {
            f.run(&id).await;
            assert_eq!(f.status(&id).await, "completed");
        } else {
            assert_eq!(f.status(&id).await, "failed");
            assert!(apply_control(
                &mut f.w.pool.acquire().await.unwrap(),
                &f.user,
                &id,
                "retry"
            )
            .await
            .is_err());
            assert_eq!(
                sqlx::query_scalar::<_, String>(
                    "SELECT selected_rendition_id FROM sections WHERE id=?"
                )
                .bind(&section)
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
                previous
            );
        }
    }
    assert_eq!(counts().await, json!({"gap":2,"repeat":1}));
    recovery_sidecar().await;
    stt_repair_limit().await;
    let normal = start(&f, &h, &section, "normal").await;
    f.run(&normal).await;
    assert_eq!(f.status(&normal).await, "completed");
    let empty = start(&f, &h, &section, "empty").await;
    f.run(&empty).await;
    assert_eq!(f.status(&empty).await, "paused");
    f.control(&empty, "cancel").await;
    let long = f.section(&("风".repeat(70) + &"云".repeat(20))).await;
    let id = start(&f, &h, &long, "restart").await;
    f.run(&id).await;
    let path = format!("/jobs/{id}/quality");
    let v = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(v["state"], "unavailable");
    assert_eq!(v["windows_done"], 1);
    assert_eq!(v["requests"], 2);
    sqlx::query("CREATE TRIGGER no_resynthesis BEFORE UPDATE ON tts_job_chunks BEGIN SELECT RAISE(ABORT,'unexpected synthesis'); END").execute(&f.w.pool).await.unwrap();
    assert_eq!(
        post(
            &h,
            &path,
            &json!({"action":"retry","digest":v["digest"],"requests":2}),
            1,
            "retry-once"
        )
        .await
        .0,
        200
    );
    f.run(&id).await;
    assert_eq!(counts().await["restart"], 3);
    assert_eq!(f.status(&id).await, "completed");
    sqlx::query("DROP TRIGGER no_resynthesis")
        .execute(&f.w.pool)
        .await
        .unwrap();
    for (mode, text, expected) in [
        ("variation", "风穿过竹林来云".to_owned(), "completed"),
        ("numbers", "今年2025年".to_owned(), "completed"),
        ("intentional", "慢走，慢走！".to_owned(), "completed"),
        ("homophone", "林清到站".to_owned(), "completed"),
        ("negation", "请不要走".to_owned(), "completed"),
        (
            "scattered",
            "🌙起，甲乙丙丁戊己庚辛壬癸。春夏秋冬东南西北上下，止".to_owned(),
            "completed",
        ),
        ("silent_first", "风".repeat(90), "completed"),
        ("silent_last", "风".repeat(90), "completed"),
        ("seam", "风".repeat(70) + &"云".repeat(20), "completed"),
        (
            "seam_gap",
            "风".repeat(70) + "穿过竹林" + &"云".repeat(16),
            "paused",
        ),
        ("all_empty", "风".repeat(90), "paused"),
        ("unrelated", "晨光微暖".to_owned(), "paused"),
    ] {
        let sid = f.section(&text).await;
        let id = start(&f, &h, &sid, mode).await;
        let before = counts().await[mode].as_i64().unwrap_or(0);
        f.run(&id).await;
        assert_eq!(f.status(&id).await, expected, "{mode}");
        // Zero recovery spend alone would miss a duplicate initial pass.
        let (windows, requests): (i64, i64) =
            sqlx::query_as("SELECT original_windows,requests FROM tts_quality WHERE job_id=?")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        assert!(windows > 0, "{mode}");
        assert_eq!(requests, windows, "{mode}");
        assert_eq!(
            counts().await[mode].as_i64().unwrap() - before,
            windows,
            "{mode}"
        );
        // Includes both accepted controls and single-pass discrepancies.
        // Neither may spend recovery requests or register a synthesis.
        let recovery: (i64, i64, i64) = sqlx::query_as(
            "SELECT extra_tts,extra_stt,(SELECT count(*) FROM tts_quality_sends WHERE job_id=?)
             FROM tts_quality WHERE job_id=?",
        )
        .bind(&id)
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
        assert_eq!(recovery, (0, 0, 0), "{mode}");
        if expected == "paused" {
            let v = h
                .call("GET", &format!("/jobs/{id}/quality"), None, Value::Null)
                .await
                .1;
            assert_eq!(
                v["state"],
                if mode == "all_empty" {
                    "unavailable"
                } else {
                    "review"
                }
            );
            if mode == "seam_gap" {
                assert_eq!(v["diagnostic"]["kind"], "gap");
                assert_eq!(v["diagnostic"]["start_utf16"], 70);
                assert_eq!(v["diagnostic"]["end_utf16"], 74);
            }
            f.control(&id, "cancel").await;
        }
    }
    for mutation in [
        "UPDATE tts_presets SET voice_key='different'",
        "UPDATE tts_presets SET enabled=0",
        "DELETE FROM tts_presets",
    ] {
        let f = Fixture::new().await;
        let h = Http::new(&f).await;
        let id = start(&f, &h, &f.section("风穿过竹林来云").await, "frozen").await;
        sqlx::query(mutation).execute(&f.w.pool).await.unwrap();
        f.run(&id).await;
        assert_eq!(f.status(&id).await, "completed", "{mutation}");
    }
    assert_eq!(counts().await["frozen"], 3);

    // A result committed before the admin grant changes is still valid
    // for this exact MP3. No new recognition is necessary.
    {
        let mut f = Fixture::new().await;
        let h = Http::new(&f).await;
        let id = start(
            &f,
            &h,
            &f.section("风穿过竹林来云").await,
            "revoke_after_pass",
        )
        .await;
        let gate = Arc::new(crate::tts::worker::PublicationCheckpoints::default());
        f.w.publication_checkpoints = Some(gate.clone());
        let intervene = async {
            tokio::time::timeout(std::time::Duration::from_secs(15), gate.before.notified())
                .await
                .unwrap();
            sqlx::query("UPDATE stt_settings SET version=version+1,generation_quality=0,enabled=0")
                .execute(&f.w.pool)
                .await
                .unwrap();
            gate.enter.notify_one();
            gate.apply.notify_one();
        };
        tokio::join!(f.run(&id), intervene);
        assert_eq!(f.status(&id).await, "completed");
        assert_eq!(counts().await["revoke_after_pass"], 1);
    }
    for change in ["disable", "revoke", "failed", "digest"] {
        let f = Fixture::new().await;
        let mut h = Http::new(&f).await;
        let id = start(&f, &h, &f.section("风穿过竹林来云").await, "review_again").await;
        f.run(&id).await;
        let path = format!("/jobs/{id}/quality");
        let v = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(v["state"], "review");
        let preview: String = sqlx::query_scalar("SELECT preview_path FROM tts_quality")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        let file = f.w.files.resolve(&preview).unwrap();
        assert!(file.exists());
        if change == "failed" {
            sqlx::query("UPDATE tts_jobs SET status='failed'")
                .execute(&f.w.pool)
                .await
                .unwrap();
        } else {
            if change == "revoke" {
                sqlx::query("UPDATE tts_voices SET present=0")
                    .execute(&f.w.pool)
                    .await
                    .unwrap();
                assert_eq!(
                    h.call(
                        "GET",
                        &format!("{path}/{}/preview", v["digest"].as_str().unwrap()),
                        None,
                        Value::Null
                    )
                    .await
                    .0,
                    404
                );
            } else {
                sqlx::raw_sql("UPDATE stt_settings SET version=version+1,generation_quality=0,enabled=0; DELETE FROM tts_presets").execute(&f.w.pool).await.unwrap();
            }
            let decision = json!({"digest":v["digest"],"requests":1,"action":"approve"});
            let code = h.call("POST", &path, None, decision).await.0;
            if change == "revoke" {
                assert_eq!(code, 422);
            } else {
                assert_eq!(code, 200);
                if change == "digest" {
                    sqlx::query("UPDATE tts_quality SET digest=hex(zeroblob(32))")
                        .execute(&f.w.pool)
                        .await
                        .unwrap();
                }
                f.run(&id).await;
            }
        }
        assert_eq!(
            f.status(&id).await,
            if change == "disable" {
                "completed"
            } else {
                "failed"
            }
        );
        f.w.cleanup().await.unwrap();
        assert!(!file.exists());
    }
    assert_eq!(counts().await["review_again"], 4);
    {
        let f = Fixture::new().await;
        let h = Http::new(&f).await;
        let id = start(&f, &h, &f.section("风穿过竹林来云").await, "denied").await;
        f.run(&id).await;
        assert_eq!(f.status(&id).await, "paused");
        let observed: (String, String, i64) = sqlx::query_as(
            "SELECT health_status,error_message,attempts FROM stt_settings,tts_jobs",
        )
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
        assert_eq!(
            observed,
            ("auth_failed".into(), "质检暂不可用，识别认证失败".into(), 0)
        );
        let other = start(&f, &h, &f.section("下一节").await, "denied").await;
        f.run(&other).await;
        assert_eq!(f.status(&other).await, "paused");
        assert_eq!(counts().await["denied"], 1);
    }
    for mode in ["slow_cancel", "slow_revoke"] {
        let id = start(&f, &h, &section, mode).await;
        f.w.claim().await.unwrap().unwrap();
        let intervene = async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while counts().await[mode] != 1 {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            if mode == "slow_cancel" {
                f.control(&id, "cancel").await;
            } else {
                sqlx::query("UPDATE stt_settings SET version=version+1,generation_quality=0")
                    .execute(&f.w.pool)
                    .await
                    .unwrap();
            }
        };
        let (done, _) = tokio::join!(f.w.execute(&id), intervene);
        done.unwrap();
        assert_eq!(
            f.status(&id).await,
            if mode == "slow_cancel" {
                "canceled"
            } else {
                "paused"
            }
        );
    }
}

#[tokio::test]
async fn quality_snapshot_invalidated_under_publication_lock() {
    use crate::tts::worker::PublicationCheckpoints;
    for (change,code) in [
        ("UPDATE sections SET current_revision_id='new-revision'","QUALITY_STALE"),
        ("UPDATE tts_models SET present=0","INVALID_REQUEST"),
        ("UPDATE tts_voices SET present=0","INVALID_REQUEST"),
        ("UPDATE tts_providers SET kind='voicestudio'; INSERT INTO tts_private_voice_ids SELECT provider_id,voice_key FROM tts_jobs","INVALID_REQUEST"),
        ("UPDATE tts_models SET clone_enabled=0","CLONE_MODEL_UNAVAILABLE"),
        ("UPDATE tts_quality SET digest=hex(zeroblob(32))","QUALITY_CHANGED")
    ]{
        let mut f=Fixture::new().await;
        let reference=if code=="CLONE_MODEL_UNAVAILABLE" {Some(f.add_reference(5000,"合成","测试").await)} else {None};
        let id=f.add_with_reference("风穿过竹林来云",reference.as_deref()).await;
        configure(&f,"blocked").await;
        sqlx::raw_sql("UPDATE stt_settings SET health_status='auth_failed';
            INSERT INTO tts_quality(job_id,stt_version) SELECT id,1 FROM tts_jobs;
            INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
            SELECT 'new-revision',section_id,2,'新',1,hex(zeroblob(32)),'paste',created_by,2 FROM section_revisions")
            .execute(&f.w.pool).await.unwrap();
        let gate=Arc::new(PublicationCheckpoints::default());
        f.w.publication_checkpoints=Some(gate.clone());
        let intervene=async{
            tokio::time::timeout(std::time::Duration::from_secs(15),gate.before.notified()).await.unwrap();
            sqlx::raw_sql(change).execute(&f.w.pool).await.unwrap();
            gate.enter.notify_one();
            gate.apply.notify_one();
        };
        tokio::join!(f.run(&id),intervene);
        assert_eq!(f.status(&id).await,"failed","{change}");
        let observed:(String,String,i64,i64,i64)=sqlx::query_as("SELECT error_code,state,requests,(SELECT count(*) FROM tts_job_chunks),(SELECT count(*) FROM audio_renditions) FROM tts_jobs JOIN tts_quality ON job_id=id").fetch_one(&f.w.pool).await.unwrap();
        assert_eq!(observed,(code.into(),"invalidated".into(),0,0,0));
        assert!(apply_control(&mut f.w.pool.acquire().await.unwrap(),&f.user,&id,"retry").await.is_err());
    }
}

#[tokio::test]
async fn quality_preflight_failure_does_not_reserve() {
    let f = Fixture::new().await;
    let h = Http::new(&f).await;
    let id = start(&f, &h, &f.section("风穿过竹林来云").await, "local").await;
    sqlx::query("UPDATE stt_settings SET endpoint_url='http://localhost/v1/audio/transcriptions'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "paused");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT requests FROM tts_quality")
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        0
    );
}

pub(in crate::tts::queue::tests) fn repair(v: &Value) -> Value {
    let r = &v["recovery"];
    let segment = &r["segments"][0];
    json!({"action":"repair","approval":{"section_revision_id":v["section_revision_id"],"generation":r["generation"],"digest":v["digest"],"requests":v["requests"],"extra_tts":r["extra_tts"],"provider_version":r["provider_version"],"confirm_tts_charges":true,"start_char":segment["start_char"],"end_char":segment["end_char"],"defect":"missing"}})
}

async fn recovery_sidecar() {
    for model in ["repair_gap", "repair_pass"] {
        let f = Fixture::new().await;
        let mut h = Http::new(&f).await;
        let section = f.section("风穿过。竹林来云。").await;
        let id = start(&f, &h, &section, model).await;
        f.run(&id).await;
        let path = format!("/jobs/{id}/quality");
        let endpoint = format!("{path}/recovery");
        let view = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(view["state"], "review");
        let body = repair(&view);
        for (field, value) in [
            ("generation", json!(1)),
            ("requests", json!(0)),
            ("confirm_tts_charges", json!(false)),
            ("defect", json!("difference")),
            ("end_char", json!(0)),
            ("provider_version", json!(99)),
            ("digest", json!("0".repeat(64))),
        ] {
            let mut bad = body.clone();
            bad["approval"][field] = value;
            assert_eq!(post(&h, &endpoint, &bad, 1, "bad-repair").await.0, 422);
        }
        for _ in 0..2 {
            assert_eq!(
                post(&h, &endpoint, &body, 1, "repair-test").await.1["status"],
                "queued"
            )
        }
        assert_eq!(post(&h, &endpoint, &body, 1, "repair-twice").await.0, 422);
        // Simulate a pause between split leaves, then a fresh worker process.
        sqlx::query(
            "CREATE TRIGGER pause_first AFTER UPDATE OF chunks_done ON tts_jobs
            WHEN new.chunks_done=1 BEGIN UPDATE tts_jobs SET control='pause' WHERE id=new.id; END",
        )
        .execute(&f.w.pool)
        .await
        .unwrap();
        f.run(&id).await;
        assert_eq!(f.status(&id).await, "paused");
        let first: String =
            sqlx::query_scalar("SELECT file_path FROM tts_job_chunks WHERE ordinal=0")
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        f.w.cleanup().await.unwrap();
        assert!(f.w.files.resolve(&first).unwrap().exists());
        f.control(&id, "resume").await;
        let mut next = f.w.clone();
        next.id = Uuid::new_v4().to_string();
        assert_eq!(next.claim().await.unwrap(), Some(id.clone()));
        next.execute(&id).await.unwrap();
        let after = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(after["recovery"]["extra_tts"], 2);
        assert_eq!(after["recovery"]["extra_stt"], 1);
        assert_eq!(after["requests"], 2);
        assert_eq!(after["recovery"]["rounds"][0]["strategy"], "split");
        if model == "repair_pass" {
            assert_eq!(f.status(&id).await, "completed");
            let leaves = &after["recovery"]["leaves"];
            assert_eq!(leaves[0]["end_char"], leaves[1]["start_char"]);
            assert_eq!(leaves[1]["end_char"], 9);
            assert_eq!(leaves[1]["upstream_confirmed"], false);
            continue;
        }
        assert_eq!(after["state"], "review");
        assert_eq!(
            post(&h, &endpoint, &repair(&after), 1, "exhausted").await.1["status"],
            "exhausted"
        );
        assert_eq!(f.status(&id).await, "failed");
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM audio_renditions),(SELECT count(*) FROM tts_job_chunks)",
        )
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
        assert_eq!(counts, (0, 0));
        f.w.cleanup().await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions")
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            0
        );
        let other: String =
            sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='fake-slow'")
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        let choice = json!({"section_revision_id":view["section_revision_id"],"preset_id":other,"selection_version":1});
        let quote = post(
            &h,
            &endpoint,
            &json!({"action":"quote","choice":choice}),
            1,
            "quote-test",
        )
        .await
        .1;
        assert_eq!(quote["status"], "quote");
        let confirm = json!({"action":"regenerate","choice":choice,"quote":quote["quote"],"confirm_full_section_and_charges":true,"confirm_reference_upload":false});
        let (s, response) = post(&h, &endpoint, &confirm, 1, "confirm-test").await;
        assert_eq!(s, 200);
        assert_eq!(
            post(&h, &endpoint, &confirm, 1, "confirm-test").await.1,
            response
        );
        assert_eq!(post(&h, &endpoint, &confirm, 1, "second-key").await.0, 422);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs")
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            2
        );
    }
}

#[tokio::test]
async fn quality_recovery_batch_uses_neighbors_and_requires_release() {
    let f = Fixture::new().await;
    let h = Http::new(&f).await;
    configure(&f, "unused").await;
    for _ in 0..5 {
        f.section("批次").await;
    }
    let input = json!({"scope":{"kind":"book"},"skip_existing":false,"preset_id":f.model});
    let (s, v) = post(
        &h,
        &format!("/books/{}/generate-batch", f.book),
        &input,
        1,
        "hold-test",
    )
    .await;
    assert_eq!(s, 201);
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM tts_jobs ORDER BY batch_ordinal")
        .fetch_all(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET voice_key='fake-high' WHERE id=?")
        .bind(&ids[4])
        .execute(&f.w.pool)
        .await
        .unwrap();
    for index in [2, 0, 1] {
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        recovery::exhaust(&mut tx, &ids[index]).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(
            f.status(&ids[3]).await,
            if index == 1 { "paused" } else { "queued" }
        );
    }
    assert_eq!(f.status(&ids[4]).await, "queued");
    let resume = format!("/batches/{}/resume", v["batch_id"].as_str().unwrap());
    assert_eq!(
        post(&h, &resume, &Value::Null, 1, "batch-resume").await.0,
        200
    );
    assert_eq!(f.status(&ids[3]).await, "paused");
    assert!(apply_control(
        &mut f.w.pool.acquire().await.unwrap(),
        &f.user,
        &ids[3],
        "resume"
    )
    .await
    .is_err());
    assert_eq!(f.w.claim().await.unwrap().as_ref(), Some(&ids[4]));
    let body = json!({"action":"release","batch_id":v["batch_id"]});
    assert_eq!(
        post(
            &h,
            &format!("/jobs/{}/quality/recovery", ids[3]),
            &body,
            1,
            "release-hold"
        )
        .await
        .0,
        200
    );
    assert_eq!(f.status(&ids[3]).await, "queued");
}

#[tokio::test]
async fn quality_recovery_uncertain_takeover_and_cleanup() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = start(&f, &h, &f.section("甲。乙。").await, "unused").await;
    sqlx::query("UPDATE stt_settings SET health_status='auth_failed'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    let path: String = sqlx::query_scalar("SELECT file_path FROM tts_job_chunks")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::raw_sql("UPDATE stt_settings SET health_status='ok'; UPDATE tts_quality SET state='review',original_windows=1").execute(&f.w.pool).await.unwrap();
    let endpoint = format!("/jobs/{id}/quality");
    let mut body = repair(&h.call("GET", &endpoint, None, Value::Null).await.1);
    let endpoint = format!("{endpoint}/recovery");
    assert_eq!(
        post(&h, &endpoint, &body, 1, "uncertain-first").await.0,
        200
    );
    // A failed unlink must survive the orphan scan and be retried.
    let file = f.w.files.resolve(&path).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    f.w.cleanup().await.unwrap();
    let report = format!("/jobs/{id}/quality");
    assert_eq!(
        h.call("GET", &report, None, Value::Null).await.1["recovery"]["pending_deletions"],
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions")
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        1
    );
    std::fs::remove_dir(&file).unwrap();
    f.w.files.write_atomic(&path, b"synthetic").unwrap();
    f.w.cleanup().await.unwrap();
    assert!(file.exists());
    sqlx::query("UPDATE file_deletions SET retry_at_ms=0 WHERE attempts=1")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.cleanup().await.unwrap();
    assert!(!file.exists());
    assert_eq!(
        h.call("GET", &report, None, Value::Null).await.1["recovery"]["pending_deletions"],
        0
    );
    assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
    sqlx::raw_sql("UPDATE tts_jobs SET lease_expires_at_ms=0; UPDATE tts_quality SET inflight=1,extra_tts=1; INSERT INTO tts_quality_sends(job_id,generation,request,ordinal) SELECT job_id,1,1,0 FROM tts_quality").execute(&f.w.pool).await.unwrap();
    let mut next = f.w.clone();
    next.id = Uuid::new_v4().to_string();
    next.recover().await.unwrap();
    assert!(next.claim().await.unwrap().is_none());
    assert!(apply_control(
        &mut f.w.pool.acquire().await.unwrap(),
        &f.user,
        &id,
        "resume"
    )
    .await
    .is_err());
    body["action"] = json!("retry_repair");
    body["approval"]["generation"] = json!(1);
    body["approval"]["extra_tts"] = json!(1);
    assert_eq!(
        post(&h, &endpoint, &body, 1, "uncertain-retry").await.0,
        200
    );
    assert_eq!(next.claim().await.unwrap(), Some(id.clone()));
    f.w.fail(
        &id,
        Some(0),
        Some(1),
        tts::AdapterError::Timeout(String::new()),
    )
    .await
    .unwrap();
    assert_eq!(f.status(&id).await, "running");
    sqlx::query("UPDATE tts_quality SET extra_tts=5")
        .execute(&f.w.pool)
        .await
        .unwrap();
    next.execute(&id).await.unwrap();
    assert_eq!(f.status(&id).await, "failed");
    let totals: (i64, i64, i64) = sqlx::query_as(
        "SELECT exhausted,extra_tts,(SELECT count(*) FROM tts_job_chunks) FROM tts_quality",
    )
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(totals, (1, 5, 0));
}

#[tokio::test]
async fn quality_recovery_native_planning_preserves_original_and_skips_ineffective_steps() {
    for (steps, planned) in [(16, false), (32, false), (16, true)] {
        let f = Fixture::new().await;
        let mut h = Http::new(&f).await;
        configure(&f, "unused").await;
        let id = f.add("🌙甲。乙。丙。丁。戊。").await;
        if planned {
            sqlx::query("UPDATE tts_jobs SET planner_json=?").bind(json!({"version":"vs-zh-v1","model":"omnivoice","chunk_chars":100,"max_input_chars":100,"rule":"chars"}).to_string()).execute(&f.w.pool).await.unwrap();
        }
        // Plan only. No request is made to the synthetic VoiceStudio configuration.
        sqlx::raw_sql("UPDATE tts_providers SET kind='voicestudio';
 DELETE FROM tts_presets; UPDATE tts_models SET model_key='omnivoice' WHERE model_key='fake-fast';
 UPDATE tts_jobs SET model_key='omnivoice',status='paused',chunks_done=1,chunks_total=1,chars_done=11;
 UPDATE tts_voices SET model_key='omnivoice' WHERE model_key='fake-fast'").execute(&f.w.pool).await.unwrap();
        sqlx::query("UPDATE tts_jobs SET options_json=?")
            .bind(json!({"language":"zh","speed":1.25,"seed":42,"num_step":steps}).to_string())
            .execute(&f.w.pool)
            .await
            .unwrap();
        crate::tts::queue::quality::enroll(&mut f.w.pool.acquire().await.unwrap(), &id, Some(1))
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path) VALUES(?,0,0,11,'done','synthetic')").bind(&id).execute(&f.w.pool).await.unwrap();
        let path = format!("/jobs/{id}/quality");
        let mut expected = vec!["seed"];
        if steps == 16 {
            expected.push("steps")
        }
        expected.extend(["split", "exhausted"]);
        let mut changed = None;
        for (index, strategy) in expected.into_iter().enumerate() {
            sqlx::raw_sql("UPDATE tts_jobs SET status='paused',chunks_done=chunks_total,chars_done=11;
 UPDATE tts_job_chunks SET status='done',file_path='synthetic-'||ordinal;
 UPDATE tts_quality SET state='review',original_windows=1,digest=lower(hex(zeroblob(32))),requests=requests+1").execute(&f.w.pool).await.unwrap();
            let v = h.call("GET", &path, None, Value::Null).await.1;
            assert_eq!(v["recovery"]["segments"].as_array().unwrap().len(), 1);
            let (status, _) = post(
                &h,
                &format!("{path}/recovery"),
                &repair(&v),
                1,
                &format!("strategy-{index}"),
            )
            .await;
            assert_eq!(status, 200);
            let after = h.call("GET", &path, None, Value::Null).await.1;
            if strategy == "exhausted" {
                assert_eq!(after["recovery"]["exhausted"], true);
                assert_eq!(after["recovery"]["rounds"].as_array().unwrap().len(), index);
                continue;
            }
            let round = &after["recovery"]["rounds"][index];
            assert_eq!(round["strategy"], strategy);
            assert_ne!(round["seed"], 42);
            assert_eq!(changed.get_or_insert(round["seed"].clone()), &round["seed"]);
            if index > 0 {
                assert_eq!(round["num_step"], 32)
            }
            if strategy == "split" {
                let spans: Vec<(i64, i64)> = sqlx::query_as(
                    "SELECT start_char,end_char FROM tts_job_chunks ORDER BY ordinal",
                )
                .fetch_all(&f.w.pool)
                .await
                .unwrap();
                assert_eq!(spans, vec![(0, 3), (3, 5), (5, 7), (7, 11)]);
            }
        }
    }
}

#[tokio::test]
async fn quality_recovery_missing_binding_never_registers_again() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    configure(&f, "unused").await;
    let reference = f.add_reference(5000, "合成修复绑定", "绑定").await;
    let id = f
        .add_with_reference("第一句。第二句。", Some(&reference))
        .await;
    crate::tts::queue::quality::enroll(&mut f.w.pool.acquire().await.unwrap(), &id, Some(1))
        .await
        .unwrap();
    sqlx::query("UPDATE stt_settings SET health_status='auth_failed'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    let hash: String = sqlx::query_scalar("SELECT reference_hash FROM tts_jobs")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let rel: String = sqlx::query_scalar("SELECT file_path FROM reference_voices")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let file = f.w.files.resolve(&rel).unwrap();
    let before = std::fs::read(&file).unwrap();
    sqlx::raw_sql("UPDATE stt_settings SET health_status='ok'; UPDATE tts_quality SET state='review',original_windows=1").execute(&f.w.pool).await.unwrap();
    let path = format!("/jobs/{id}/quality");
    let body = repair(&h.call("GET", &path, None, Value::Null).await.1);
    assert_eq!(
        post(&h, &format!("{path}/recovery"), &body, 1, "repair-binding")
            .await
            .0,
        200
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT reference_hash FROM tts_jobs WHERE chunks_done=0")
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        hash
    );
    sqlx::query("DELETE FROM reference_voice_bindings")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "failed");
    f.w.cleanup().await.unwrap();
    assert_eq!(tts::adapters::fake::ensure_calls(&hash), 1);
    assert_eq!(std::fs::read(file).unwrap(), before);
}

async fn stt_repair_limit() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = start(&f, &h, &f.section("风穿过。竹林来云。").await, "repair_gap").await;
    f.run(&id).await;
    let path = format!("/jobs/{id}/quality");
    let view = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(
        post(
            &h,
            &format!("{path}/recovery"),
            &repair(&view),
            1,
            "limit-test"
        )
        .await
        .0,
        200
    );
    // Revocation before dispatch leaves counters untouched and requires fresh consent.
    sqlx::query("UPDATE stt_settings SET version=2")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    let paused = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(paused["recovery"]["extra_tts"], 0);
    assert_eq!(paused["recovery"]["needs_reauthorization"], true);
    let mut body = repair(&view);
    body["approval"]["generation"] = json!(1);
    body["action"] = json!("retry_repair");
    assert_eq!(
        post(&h, &format!("{path}/recovery"), &body, 1, "reconsent")
            .await
            .0,
        422
    );
    assert_eq!(
        post(&h, &format!("{path}/recovery"), &body, 2, "reconsent")
            .await
            .0,
        200
    );
    // Persisted near-limit state plus an interrupted response. The next
    // explicitly authorized retry may not send request four.
    sqlx::query("UPDATE tts_quality SET extra_stt=2,requests=3")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE stt_settings SET model='empty_repair'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    let unavailable = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(unavailable["state"], "unavailable");
    assert_eq!(unavailable["recovery"]["extra_stt"], 3);
    let retry = json!({"action":"retry","digest":unavailable["digest"],"requests":4});
    assert_eq!(post(&h, &path, &retry, 2, "retry-limit").await.0, 200);
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "failed");
    assert_eq!(counts().await["empty_repair"], 1);
}

// A frozen review without any external recognition. Use an actual batch so
// both the per-job and batch resume routes operate on the very same job.
async fn frozen_review() -> (Fixture, Http, String, Value) {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    configure(&f, "unused").await;
    f.section("合成甲。合成乙。").await;
    let input = json!({"scope":{"kind":"book"},"skip_existing":false,"preset_id":f.model});
    let (s, _) = post(
        &h,
        &format!("/books/{}/generate-batch", f.book),
        &input,
        1,
        "frozen-batch",
    )
    .await;
    assert_eq!(s, 201);
    let id: String = sqlx::query_scalar("SELECT id FROM tts_jobs")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::raw_sql(
        "UPDATE tts_jobs SET status='paused',chunks_total=1,chunks_done=1,chars_done=8;
    INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path)
      SELECT id,0,0,8,'done','synthetic' FROM tts_jobs;
    UPDATE tts_quality SET state='review',digest=lower(hex(zeroblob(32))),original_windows=2,
      candidate_ms=15000,requests=1",
    )
    .execute(&f.w.pool)
    .await
    .unwrap();
    let view = h
        .call("GET", &format!("/jobs/{id}/quality"), None, Value::Null)
        .await
        .1;
    (f, h, id, repair(&view))
}

#[tokio::test]
async fn quality_recovery_before_send_requires_fresh_consent() {
    for version in [1, 2] {
        let (f, mut h, id, mut body) = frozen_review().await;
        let path = format!("/jobs/{id}/quality");
        let endpoint = format!("{path}/recovery");
        assert_eq!(post(&h, &endpoint, &body, 1, "begin-repair").await.0, 200);
        sqlx::query("UPDATE stt_settings SET health_status='auth_failed',version=?")
            .bind(version)
            .execute(&f.w.pool)
            .await
            .unwrap();
        f.run(&id).await;
        let paused = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(paused["recovery"]["needs_reauthorization"], true);
        assert_eq!(paused["recovery"]["uncertain"], false);
        body["action"] = json!("retry_repair");
        body["approval"]["generation"] = json!(1);
        assert_eq!(
            post(&h, &endpoint, &body, version, "unhealthy").await.0,
            422
        );
        sqlx::query("UPDATE stt_settings SET health_status='ok'")
            .execute(&f.w.pool)
            .await
            .unwrap();
        let batch: String = sqlx::query_scalar("SELECT batch_id FROM tts_jobs")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        assert!(apply_control(
            &mut f.w.pool.acquire().await.unwrap(),
            &f.user,
            &id,
            "resume"
        )
        .await
        .is_err());
        assert_eq!(
            post(
                &h,
                &format!("/batches/{batch}/resume"),
                &Value::Null,
                version,
                "batch-resume"
            )
            .await
            .0,
            200
        );
        assert_eq!(f.status(&id).await, "paused");
        // Even an independently requeued row cannot be claimed.
        sqlx::query("UPDATE tts_jobs SET status='queued'")
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert!(f.w.claim().await.unwrap().is_none());
        f.w.recover().await.unwrap();
        assert_eq!(f.status(&id).await, "paused");
        let mut bad = body.clone();
        bad["approval"]["confirm_tts_charges"] = json!(false);
        assert_eq!(
            post(&h, &endpoint, &bad, version, "no-fees-confirmed")
                .await
                .0,
            422
        );
        if version == 2 {
            assert_eq!(post(&h, &endpoint, &body, 1, "obsolete").await.0, 422);
        }
        assert_eq!(h.call("GET", &path, None, Value::Null).await.1, paused);
        assert_eq!(
            post(&h, &endpoint, &body, version, "fresh-consent").await.0,
            200
        );
        assert_eq!(f.w.claim().await.unwrap(), Some(id));
        let counts: (i64, i64, i64) = sqlx::query_as(
            "SELECT extra_tts,extra_stt,(SELECT count(*) FROM tts_quality_sends) FROM tts_quality",
        )
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
        assert_eq!(counts, (0, 0, 0));
    }
}

#[tokio::test]
async fn quality_recovery_full_window_preflight() {
    for (retry, used, duration, expected) in [
        (false, 5, 15000, "exhausted"),
        (false, 4, 15000, "queued"),
        (true, 5, 15000, "exhausted"),
        (true, 4, 15000, "queued"),
        (true, 4, 25000, "exhausted"),
    ] {
        let (f, h, id, mut body) = frozen_review().await;
        let endpoint = format!("/jobs/{id}/quality/recovery");
        if retry {
            assert_eq!(post(&h, &endpoint, &body, 1, "begin-repair").await.0, 200);
            sqlx::query("UPDATE tts_jobs SET status='paused',error_code='QUALITY_UNCERTAIN'")
                .execute(&f.w.pool)
                .await
                .unwrap();
            body["action"] = json!("retry_repair");
            body["approval"]["generation"] = json!(1);
        }
        sqlx::query("UPDATE tts_quality SET extra_stt=?,candidate_ms=?")
            .bind(used)
            .bind(duration)
            .execute(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(
            post(&h, &endpoint, &body, 1, "preflight").await.1["status"],
            expected
        );
        let totals: (i64, i64, i64) =
            sqlx::query_as("SELECT extra_tts,extra_stt,exhausted FROM tts_quality")
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(totals, (0, used, i64::from(expected == "exhausted")));
        if expected == "exhausted" {
            assert!(f.w.claim().await.unwrap().is_none());
        }
    }
}

#[tokio::test]
async fn quality_recovery_inflight_last_leaf_controls() {
    for action in [
        "pause",
        "queue",
        "cancel",
        "takeover",
        "revoke",
        "generation",
    ] {
        let (f, h, id, body) = frozen_review().await;
        let endpoint = format!("/jobs/{id}/quality/recovery");
        sqlx::query("UPDATE tts_quality SET extra_tts=4")
            .execute(&f.w.pool)
            .await
            .unwrap();
        let mut body = body;
        body["approval"]["extra_tts"] = json!(4);
        assert_eq!(post(&h, &endpoint, &body, 1, "begin-repair").await.0, 200);
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let run = tts::adapters::fake::IN_FLIGHT.scope(barrier.clone(), f.run(&id));
        let control = async {
            barrier.wait().await;
            barrier.wait().await;
            barrier.wait().await;
            let stmt = match action {
                "queue" => "INSERT INTO user_queue_state SELECT owner_id,1,1 FROM tts_jobs",
                "takeover" => "UPDATE tts_jobs SET lease_expires_at_ms=0",
                "revoke" => "UPDATE stt_settings SET version=version+1",
                "generation" => "UPDATE tts_quality SET generation=generation+1",
                _ => {
                    f.control(&id, action).await;
                    "SELECT 1"
                }
            };
            sqlx::query(stmt).execute(&f.w.pool).await.unwrap();
            if action == "takeover" {
                f.w.recover().await.unwrap();
            }
            barrier.wait().await;
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::join!(run, control)
        })
        .await
        .unwrap();
        let stats: (i64, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT extra_tts,extra_stt,exhausted,
          (SELECT count(*) FROM tts_quality_sends WHERE outcome='done'),
          (SELECT count(*) FROM audio_renditions) FROM tts_quality",
        )
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
        let success = matches!(action, "pause" | "queue");
        assert_eq!(stats, (6, 0, 0, if success { 2 } else { 1 }, 0));
        let files: Vec<String> =
            sqlx::query_scalar("SELECT file_path FROM tts_job_chunks WHERE file_path IS NOT NULL")
                .fetch_all(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(
            files.len(),
            if success {
                2
            } else if action == "cancel" {
                0
            } else {
                1
            }
        );
        if !success {
            assert_eq!(
                f.status(&id).await,
                match action {
                    "cancel" => "canceled",
                    "generation" => "running",
                    _ => "paused",
                }
            );
            continue;
        }
        assert!(f.w.claim().await.unwrap().is_none());
        f.w.cleanup().await.unwrap();
        assert!(files.iter().all(|p| f.w.files.resolve(p).unwrap().exists()));
        if action == "pause" {
            f.control(&id, "resume").await;
        } else {
            sqlx::query("UPDATE user_queue_state SET paused=0")
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        // Refuse STT locally after resume. All paid leaves must be reused.
        sqlx::query("UPDATE stt_settings SET health_status='auth_failed'")
            .execute(&f.w.pool)
            .await
            .unwrap();
        f.run(&id).await;
        let row: (String, i64, i64, Option<i64>) =
            sqlx::query_as("SELECT state,extra_tts,exhausted,inflight FROM tts_quality")
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(row, ("unavailable".into(), 6, 0, None));
    }
}

#[tokio::test]
async fn quality_recovery_reference_quote_requires_scoped_consent() {
    let (f, mut h, id, body) = frozen_review().await;
    let endpoint = format!("/jobs/{id}/quality/recovery");
    let reference = f.add_reference(5000, "合成换模", "合成参考").await;
    let provider = Uuid::new_v4().to_string();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    recovery::exhaust(&mut tx, &id).await.unwrap();
    sqlx::query("INSERT INTO book_tts_defaults(book_id,preset_id,updated_at_ms) VALUES(?,?,1)")
        .bind(&f.book)
        .bind(&f.model)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','其他来源','internal:',1,100,60,1,1)").bind(&provider).execute(&mut *tx).await.unwrap();
    tts::catalog::upsert(&mut tx, &provider, tts::adapters::fake::catalog())
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET clone_enabled=1 WHERE provider_id=?")
        .bind(&provider)
        .execute(&mut *tx)
        .await
        .unwrap();
    let models: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? ORDER BY model_key")
            .bind(&provider)
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    let (status, catalog) = h.call("GET", "/tts/clone-models", None, Value::Null).await;
    assert_eq!(status, 200);
    for model in &models {
        let item = catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["model_id"] == *model)
            .unwrap();
        let key: String = sqlx::query_scalar("SELECT model_key FROM tts_models WHERE id=?")
            .bind(model)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(item["model_key"], key);
        assert!(item["languages"].as_array().unwrap().contains(&json!("zh")));
    }
    let mut choice = json!({"section_revision_id":body["approval"]["section_revision_id"],"reference_voice_id":reference,"model_id":models[0],"selection_version":1});
    assert_eq!(
        post(
            &h,
            &endpoint,
            &json!({"action":"quote","choice":choice}),
            1,
            "same-model"
        )
        .await
        .0,
        422
    );
    choice["model_id"] = json!(models[1]);
    let quote_request = json!({"action":"quote","choice":choice});
    sqlx::query("UPDATE reference_voices SET language='ja' WHERE id=?")
        .bind(&reference)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        post(&h, &endpoint, &quote_request, 1, "bad-language")
            .await
            .0,
        422
    );
    sqlx::query("UPDATE reference_voices SET language='zh' WHERE id=?")
        .bind(&reference)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let quote = post(&h, &endpoint, &quote_request, 1, "quote-first")
        .await
        .1;
    assert_eq!(quote["provider_id"], provider);
    assert_eq!(quote["reference_upload_possible"], true);
    assert_eq!(quote["charges_unknown"], true);
    assert_eq!(quote["characters"], 8);
    let mut confirm = json!({"action":"regenerate","choice":choice,"quote":quote["quote"],"confirm_full_section_and_charges":true,"confirm_reference_upload":true});
    for flag in [
        "confirm_full_section_and_charges",
        "confirm_reference_upload",
    ] {
        let mut denied = confirm.clone();
        denied[flag] = json!(false);
        assert_eq!(
            post(&h, &endpoint, &denied, 1, "missing-consent").await.0,
            422
        );
    }
    let csrf = std::mem::take(&mut h.csrf);
    assert_eq!(
        post(&h, &endpoint, &confirm, 1, "missing-csrf").await.0,
        403
    );
    h.csrf = csrf;
    sqlx::raw_sql("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,auth_version,created_at_ms,updated_at_ms)
        SELECT 'other','other','other','other',password_hash,'user',auth_version,1,1 FROM users;
        UPDATE auth_sessions SET user_id='other' WHERE user_id IS NOT NULL").execute(&f.w.pool).await.unwrap();
    assert_eq!(post(&h, &endpoint, &confirm, 1, "wrong-owner").await.0, 404);
    sqlx::query("UPDATE auth_sessions SET user_id=? WHERE user_id='other'")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_providers SET version=version+1 WHERE id=?")
        .bind(&provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        post(&h, &endpoint, &confirm, 1, "stale-provider").await.0,
        422
    );
    confirm["quote"] = post(&h, &endpoint, &quote_request, 1, "quote-again")
        .await
        .1["quote"]
        .clone();
    sqlx::query("UPDATE reference_voices SET version=2")
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(
        post(&h, &endpoint, &confirm, 1, "stale-reference").await.0,
        412
    );
    confirm["choice"]["selection_version"] = json!(2);
    let new_quote = post(
        &h,
        &endpoint,
        &json!({"action":"quote","choice":confirm["choice"]}),
        1,
        "quote-current",
    )
    .await
    .1;
    confirm["quote"] = new_quote["quote"].clone();
    assert_eq!(
        post(&h, &endpoint, &confirm, 2, "wrong-stt-version")
            .await
            .0,
        422
    );
    assert!(f.w.claim().await.unwrap().is_none());
    let (s, result) = post(&h, &endpoint, &confirm, 1, "confirm-valid").await;
    assert_eq!(s, 200);
    assert_eq!(
        post(&h, &endpoint, &confirm, 1, "confirm-valid").await.1,
        result
    );
    assert_eq!(
        post(&h, &endpoint, &confirm, 1, "confirm-twice").await.0,
        422
    );
    let row: (i64, String, i64, String, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM tts_jobs),provider_id,reference_version,
        (SELECT preset_id FROM book_tts_defaults),(SELECT count(*) FROM reference_voice_bindings)
        FROM tts_jobs WHERE id=? AND reference_hash IS NOT NULL AND chunks_total=0",
    )
    .bind(result["job_id"].as_str().unwrap())
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(row, (2, provider, 2, f.model.clone(), 0));
    // A post-confirmation content edit may not trigger an upload.
    sqlx::query("UPDATE reference_voices SET transcript='改动',version=3")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let new_id = result["job_id"].as_str().unwrap();
    f.run(new_id).await;
    assert_eq!(f.status(new_id).await, "failed");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM reference_voice_bindings")
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn quality_recovery_upgrade_0029_preserves_review_and_selected_audio() {
    upgrade_review(29).await;
}

#[tokio::test]
async fn local_upgrade_0030_backfills_completed_digest_and_preserves_review() {
    upgrade_review(30).await;
}

async fn upgrade_review(version: i64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("upgrade.sqlite");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let prefix = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            db::MIGRATOR
                .iter()
                .filter(|m| m.version <= version)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prefix.run(&pool).await.unwrap();
    let id = Uuid::new_v4().to_string();
    let chunk = format!("audio/tmp-jobs/{id}/0.mp3");
    let preview = format!("audio/quality/{id}/{}.mp3", Uuid::new_v4());
    let old = format!(
        "audio/{}/{}/{}.mp3",
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4()
    );
    let files = Arc::new(Files::open(&dir.path().join("media")).unwrap());
    for rel in [&chunk, &preview, &old] {
        files.write_atomic(rel, b"synthetic").unwrap();
    }
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql("
    INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms)
      VALUES('u','u','u','u','unused','admin',1,1);
    INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('b','u','b',1,1);
    INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES('c','b','c',0,1,1);
    INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES('s','c',0,'s','r',1,1);
    INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
      VALUES('r','s',1,'合成测试',4,lower(hex(zeroblob(32))),'paste','u',1);
    INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms)
      VALUES('p','fake','p','internal:',1,100,60,1,1);
    INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES('audio/tmp-jobs/legacy/2.mp3',1)
    ").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,provider_id,provider_kind,provider_label,
        model_key,model_display_name,voice_key,voice_display_name,options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms)
        VALUES('a','b','s','r','p','fake','p','fake-fast','m','fake-low','v','{}',?,9,1000,'[]','u',1)").bind(&old).execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE sections SET selected_rendition_id='a'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,
        options_json,status,queue_rank,chunks_total,chunks_done,created_at_ms,updated_at_ms)
        VALUES(?,'u','section','b','s','r','p','fake-fast','fake-low','{}','paused',0,1,1,1,1)").bind(&id).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path,duration_ms) VALUES(?,0,0,4,'done',?,1000)")
        .bind(&id).bind(&chunk).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_quality(job_id,stt_version,state,digest,requests,preview_path) VALUES(?,1,'review',lower(hex(zeroblob(32))),2,?)")
        .bind(&id).bind(&preview).execute(&mut *tx).await.unwrap();
    if version == 30 {
        sqlx::raw_sql("INSERT INTO tts_quality_segments SELECT job_id,start_char,end_char FROM tts_job_chunks; INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,
         options_json,status,queue_rank,chunks_total,chunks_done,created_at_ms,updated_at_ms,result_rendition_id)
         VALUES('prior','u','section','b','s','r','p','fake-fast','fake-low','{}','completed',0,1,1,1,1,'a');
         INSERT INTO tts_quality(job_id,stt_version,state,digest,requests,generation,provider_version,identity_hash,extra_tts,extra_stt,original_windows)
         VALUES('prior',1,'approved',lower(hex(zeroblob(32))),3,1,1,'snapshot',2,1,1);").execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    if version == 30 {
        sqlx::query("DELETE FROM tts_jobs WHERE id='prior'")
            .execute(&pool)
            .await
            .unwrap();
        let stored:(String,String,i64,i64)=sqlx::query_as("SELECT media_sha256,media_check->>'state',repair_budget->>'tts',repair_budget->>'locked' FROM audio_renditions WHERE id='a'").fetch_one(&pool).await.unwrap();
        assert_eq!(stored, ("0".repeat(64), "approved".into(), 2, 1));
    }
    assert!(sqlx::query_scalar::<_,bool>("SELECT NOT EXISTS(SELECT 1 FROM tts_jobs WHERE planner_json IS NOT NULL) AND NOT EXISTS(SELECT 1 FROM audio_renditions WHERE planner_json IS NOT NULL) AND NOT EXISTS(SELECT 1 FROM tts_job_chunks WHERE planner_sends<>0)").fetch_one(&pool).await.unwrap());
    let row: (String, i64, i64, i64, i64, Option<i64>) = sqlx::query_as(
        "SELECT state,requests,generation,start_char,end_char,provider_version
        FROM tts_quality JOIN tts_quality_segments USING(job_id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("review".into(), 2, 0, 0, 4, None));
    let w = Worker::new(pool, files);
    assert!(w.claim().await.unwrap().is_none());
    w.cleanup().await.unwrap();
    assert!(w.files.resolve(&chunk).unwrap().exists());
    assert!(w.files.resolve(&preview).unwrap().exists());
    let reader = w.files.snapshot_guard().await.unwrap();
    let mut tx = w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    apply_control(&mut tx, "u", &id, "cancel").await.unwrap();
    tx.commit().await.unwrap();
    w.cleanup().await.unwrap();
    assert!(w.files.resolve(&chunk).unwrap().exists());
    assert!(w.files.resolve(&preview).unwrap().exists());
    drop(reader);
    w.cleanup().await.unwrap();
    assert!(!w.files.resolve(&chunk).unwrap().exists());
    assert!(!w.files.resolve(&preview).unwrap().exists());
    assert_eq!(
        std::fs::read(w.files.resolve(&old).unwrap()).unwrap(),
        b"synthetic"
    );
    let result:(String,i64)=sqlx::query_as("SELECT selected_rendition_id,(SELECT count(*) FROM file_deletions)
        FROM sections JOIN audio_renditions ON selected_rendition_id=audio_renditions.id WHERE synthesis_report IS NULL")
        .fetch_one(&w.pool).await.unwrap();
    assert_eq!(result, ("a".into(), 0));
}

#[tokio::test]
async fn quality_report_scopes_rendition_and_reference_to_owner() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("🌙甲乙").await;
    f.run(&id).await;
    let section: String = sqlx::query_scalar("SELECT section_id FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let path = format!("/sections/{section}/audio");
    let report = format!("/jobs/{id}/quality");
    let audio = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(audio["items"][0].get("quality_job_id"), Some(&Value::Null));
    let voice = f.add_reference(5000, "合成", "合成").await;
    sqlx::query("UPDATE tts_jobs SET reference_voice_id=?")
        .bind(&voice)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tts_quality(job_id,stt_version,state,diagnostic) VALUES(?,1,'approved',?)",
    )
    .bind(&id)
    .bind(json!({"kind":"gap","start_utf16":2,"end_utf16":3,"left":1,"right":2}).to_string())
    .execute(&f.w.pool)
    .await
    .unwrap();
    let audio = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(audio["items"][0]["quality_job_id"], id);
    let view = h.call("GET", &report, None, Value::Null).await.1;
    assert_eq!(view["reference_voice_id"], voice);
    assert_eq!(view["diagnostic"]["start_char"], 1);
    assert_eq!(view["diagnostic"]["end_char"], 2);
    sqlx::raw_sql("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms)
        VALUES('other','other','other','other','unused','admin',1,1);
        UPDATE reference_voices SET owner_id='other'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let view = h.call("GET", &report, None, Value::Null).await.1;
    assert_eq!(view.get("reference_voice_id"), Some(&Value::Null));
    sqlx::query("UPDATE tts_jobs SET owner_id='other'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(h.call("GET", &report, None, Value::Null).await.0, 404);
    let audio = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(audio["items"][0].get("quality_job_id"), Some(&Value::Null));
}
mod local;
