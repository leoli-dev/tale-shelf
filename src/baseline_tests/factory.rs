use super::{tts::*, *};
use axum::{http::HeaderMap, routing::get};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

pub(super) async fn mock(
    secret: String,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let route = get(move |h: HeaderMap| async move {
        seen.fetch_add(1, Ordering::SeqCst);
        let status = if h["authorization"] == format!("Bearer {secret}") {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::UNAUTHORIZED
        };
        (status, [("x-taleshelf-speech-factory", "0.6")], secret)
    });
    let handle = tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/v1/tasks/{task}", route))
            .await
            .unwrap();
    });
    (base, count, handle)
}

#[tokio::test]
async fn factory_admin_lifecycle_and_user_isolation() {
    let f = fixture_with_http(true, "127.0.0.1").await;
    let (c, t) = admin(&f).await;
    let token = uuid::Uuid::new_v4().to_string();
    let replacement = uuid::Uuid::new_v4().to_string();
    let (base, first, server) = mock(token.clone()).await;
    let (next, second, target) = mock(replacement.clone()).await;
    let create = json!({"kind":"factory","label":"专属来源","base_url":format!("{base}/v1/"),"secret":token});
    let route = "/admin/tts/providers";
    for patch in [
        json!({"secret":null}),
        json!({"secret":" "}),
        json!({"chunk_chars":100}),
        json!({"request_timeout_s":30}),
        json!({"max_concurrency":2}),
        json!({"settings":{"auth_header":"pin"}}),
        json!({"settings":{"ca_path":"/tmp"}}),
        json!({"settings":{"use_custom_ca":true}}),
        json!({"settings":{"insecure":true}}),
    ] {
        let mut bad = create.clone();
        bad.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert_eq!(f.call("POST", route, &c, &t, None, bad).await.0, 422);
    }
    assert_eq!(first.load(Ordering::SeqCst), 0);
    let (status, p, _) = f.call("POST", route, &c, &t, None, create).await;
    assert_eq!(status, 201);
    assert!(!p.to_string().contains(&token));
    assert_eq!(p["has_secret"], true);
    assert_eq!(p["base_url"], base);
    assert_eq!(p["kind_display_name"], "Speech Factory");
    assert_eq!(p["max_concurrency"], 1);
    assert_eq!(p["health_status"], "ok");
    let cipher: Vec<u8> = sqlx::query_scalar("SELECT secret_envelope FROM tts_providers")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&cipher).contains(&token));
    let id = p["id"].as_str().unwrap();
    let path = format!("{route}/{id}");
    let one = Some("\"1\"");
    let two = Some("\"2\"");
    let three = Some("\"3\"");
    for patch in [
        json!({"kind":"voicestudio"}),
        json!({"base_url":next}),
        json!({"secret":null}),
        json!({"settings":{"use_custom_ca":true}}),
    ] {
        assert_eq!(f.call("PATCH", &path, &c, &t, one, patch).await.0, 422);
    }
    assert_eq!(
        f.call("PATCH", &path, &c, &t, None, json!({"enabled":false}))
            .await
            .0,
        428
    );
    assert_eq!(first.load(Ordering::SeqCst), 1);
    assert_eq!(second.load(Ordering::SeqCst), 0);
    let (_, edited, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            one,
            json!({"base_url":next,"secret":replacement}),
        )
        .await;
    assert!(!edited.to_string().contains(&replacement));
    assert_eq!(edited["health_status"], "ok");
    assert_eq!(edited["version"], 2);
    assert_eq!(second.load(Ordering::SeqCst), 1);
    let models = f
        .call("GET", &format!("{path}/models"), &c, &t, None, Value::Null)
        .await
        .1;
    let items = models["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["model_key"], "qwen3-tts");
    assert_eq!(items[1]["model_key"], "cosyvoice3");
    assert_eq!(items[2]["model_key"], "breeze-tts-2");
    assert_eq!(items[2]["display_name"], "Breeze TTS 2");
    for m in items {
        assert_eq!(m["clone_supported"], true);
        assert_ne!(m["clone_enabled"], true);
        assert_eq!(m["capabilities"]["languages"], json!(["zh"]));
        assert_eq!(m["default_options"], json!({"speed":1.0}));
        assert!(m["model_demo"].is_null() && m["default_voice_key"].is_null());
        assert!(m.get("studio_policy").is_none());
    }
    let key = items[0]["id"].as_str().unwrap();
    let model = format!("/admin/tts/models/{key}");
    for patch in [
        json!({"default_voice_key":"default"}),
        json!({"default_options":{"speed":2}}),
        json!({"default_options":{"max_failed_char_percent":null}}),
    ] {
        assert_eq!(f.call("PATCH", &model, &c, &t, None, patch).await.0, 422);
    }
    let options = json!({"speed":1.25,"max_failed_char_percent":0.25});
    let (status, m, _) = f
        .call(
            "PATCH",
            &model,
            &c,
            &t,
            None,
            json!({"enabled":true,"clone_enabled":true,"default_options":options}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(m["default_options"], options);
    let (status, detail, _) = f.call("GET", &path, &c, &t, None, Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(detail["model_count"], 3);
    assert_eq!(detail["enabled_model_count"], 1);
    assert_eq!(
        f.call(
            "POST",
            &format!("{path}/voices"),
            &c,
            &t,
            None,
            json!({"voice_key":"default","display_name":"default"})
        )
        .await
        .0,
        422
    );
    assert_eq!(f.call("POST","/admin/tts/presets",&c,&t,None,json!({"provider_id":id,"model_key":"qwen3-tts","name":"test","voice_key":"default","options":{}})).await.0,422);
    let (status, clone_models, _) = f
        .call("GET", "/tts/clone-models", &c, &t, None, Value::Null)
        .await;
    assert_eq!(status, 200);
    assert_eq!(clone_models["items"].as_array().unwrap().len(), 1);
    let factory_model = clone_models["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model_id"] == key)
        .expect("granted Factory models are visible to the owner");
    assert_eq!(factory_model["provider_kind"], "factory");
    assert_eq!(factory_model["requires_transcript"], true);
    assert_eq!(factory_model["default_options"], options);
    assert_eq!(factory_model["option_schema"]["fields"][0]["key"], "speed");
    assert!(!clone_models.to_string().contains(&token));
    for url in ["/tts/presets", "/queue"] {
        let (status, body, _) = f.call("GET", url, &c, &t, None, Value::Null).await;
        assert_eq!(status, 200);
        assert!(!body.to_string().contains(id) && !body.to_string().contains(key));
    }
    for suffix in ["test", "refresh"] {
        let (status, body, _) = f
            .call(
                "POST",
                &format!("{path}/{suffix}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, 200);
        assert!(!body.to_string().contains(&replacement));
    }
    assert_eq!(second.load(Ordering::SeqCst), 3);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT (SELECT count(*) FROM tts_jobs)+(SELECT count(*) FROM tts_voices)+(SELECT count(*) FROM tts_presets)+(SELECT count(*) FROM reference_voice_bindings)").fetch_one(&f.pool).await.unwrap(),0);
    assert_eq!(
        f.call("PATCH", &path, &c, &t, two, json!({"enabled":false}))
            .await
            .0,
        412
    );
    let (_, off, _) = f
        .call("PATCH", &path, &c, &t, three, json!({"enabled":false}))
        .await;
    assert_eq!(off["enabled"], false);
    assert_eq!(
        f.call("DELETE", &path, &c, &t, three, Value::Null).await.0,
        412
    );
    assert_eq!(
        f.call("DELETE", &path, &c, &t, Some("\"4\""), Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_models")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        0
    );
    server.abort();
    target.abort();
}

#[tokio::test]
async fn factory_admin_resource_job_reports_phase_and_percent_without_chunk_counts() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let admin = sqlx::query_scalar::<_, String>("SELECT id FROM users WHERE username='admin'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let blank = "0".repeat(64);
    let mut tx = f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('book-f',?,'Factory 书',1,1)")
        .bind(&admin).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO chapters(id,book_id,position,title,created_at_ms,updated_at_ms) VALUES('chapter-f','book-f',0,'Factory 章',1,1)")
        .execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES('section-f','chapter-f',0,'Factory 节','revision-f',1,1)")
        .execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES('revision-f','section-f',1,'甲乙丙丁',4,?,'paste',?,1)")
        .bind(&blank).bind(&admin).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,settings_json,max_concurrency,chunk_chars,request_timeout_s,enabled,created_at_ms,updated_at_ms) VALUES('fac-admin','factory','Factory 管理','https://factory.invalid','{}',1,100,300,1,1,1)")
        .execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,attempts,chunks_total,chunks_done,chars_total,chars_done,created_at_ms,updated_at_ms) VALUES('job-f',?,'section','book-f','section-f','revision-f','fac-admin','qwen3-tts','','{\"speed\":1.0}','retry_wait',1,0,0,0,4,0,1,1)")
        .bind(&admin).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_factory_jobs(job_id,owner_id,revision_id,provider_id,provider_version,model_id,model_key,reference_id,reference_version,reference_hash,origin,ca_sha256,text_sha256,config_sha256,options,readings,breaks) VALUES('job-f',?,'revision-f','fac-admin',1,'model-f','qwen3-tts','reference-f',1,?,'https://factory.invalid','',?,?,'{\"speed\":1.0}','[]','[]')")
        .bind(&admin).bind(&blank).bind(&blank).bind(&blank).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_factory_attempts(task_id,job_id,attempt_no,current,phase,expected_sha256,request_sha256,remote_phase,percent) VALUES('task-f','job-f',2,1,'poll',?,?,'synthesis_qa',42)")
        .bind(&blank).bind(&blank).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let (status, list, _) = f
        .call(
            "GET",
            "/admin/resources?kind=job",
            &cookie,
            session["csrf_token"].as_str().unwrap(),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "job-f")
        .expect("factory job listed");
    assert_eq!(item["detail"], "qwen3-tts · 第 2 轮 · 合成与质检 · 42%");
    assert_eq!(item["state"], "factory_running");
    assert!(!list.to_string().contains("块"));
}
