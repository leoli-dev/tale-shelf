use super::*;
use crate::baseline_tests::queue_contracts::call;
use sqlx::Row;
mod generation;
mod repairs;
fn tag(p: &Value) -> String {
    format!("\"{}\"", p["version"])
}
#[tokio::test]
async fn disabled_preset_cannot_borrow_book_only_identity_and_names_are_bounded() {
    let a = AudioFixture::new().await;
    let p: String = sqlx::query_scalar("SELECT provider_id FROM tts_models WHERE id=?")
        .bind(&a.m)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let input = json!({"provider_id":p,"model_key":"fake-fast","voice_key":"fake-low","name":"A".repeat(40),"options":{},"enabled":false});
    let (s, preset) = a.call("POST", "/admin/tts/presets", input).await;
    assert_eq!(s, StatusCode::CREATED);
    let id = preset["id"].as_str().unwrap();
    let mut names = std::collections::HashSet::new();
    for _ in 0..3 {
        let (s, copy, _) =
            a.f.call(
                "POST",
                &format!("/admin/tts/presets/{id}/duplicate"),
                &a.c,
                &a.t,
                Some(&tag(&preset)),
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{copy}");
        let name = copy["name"].as_str().unwrap();
        assert!(name.chars().count() <= 40);
        assert!(names.insert(name.to_owned()));
        assert_eq!(copy["enabled"], false);
    }
    sqlx::query("INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,?,?,'fake-low','{}',1)").bind(&a.b).bind(id).bind(&a.m).execute(&a.f.pool).await.unwrap();
    let path = format!("/sections/{}/generate", a.s);
    for bad in [
        json!({"preset_id":id}),
        json!({"preset_id":id,"migration_book_id":a.b}),
        json!({"preset_id":id,"model_id":""}),
        json!({"preset_id":id,"options":{}}),
    ] {
        assert_eq!(
            call(
                &a.f,
                &a.c,
                &a.t,
                "POST",
                &path,
                Some("disabled-book-path"),
                bad
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        a.call(
            "PUT",
            &format!("/books/{}/tts-defaults", a.b),
            json!({"preset_id":id})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    sqlx::query("UPDATE tts_presets SET migration_book_id=? WHERE id=?")
        .bind(&a.b)
        .bind(id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &a.f,
            &a.c,
            &a.t,
            "POST",
            &path,
            Some("real-book-only-path"),
            json!({"preset_id":id})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    assert!(a.call("GET", "/tts/presets", Value::Null).await.1["items"]
        .as_array()
        .unwrap()
        .is_empty());
    // Only a migration row bound to this exact default and owned book qualifies.
    sqlx::query("UPDATE book_tts_defaults SET preset_id=NULL")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &a.f,
            &a.c,
            &a.t,
            "POST",
            &path,
            Some("unbound-book-only"),
            json!({"preset_id":id})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES('other','other','other','合成另一读者','unused','user',1,1)").execute(&a.f.pool).await.unwrap();
    sqlx::query("UPDATE books SET owner_id='other' WHERE id=?")
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        call(
            &a.f,
            &a.c,
            &a.t,
            "POST",
            &path,
            Some("foreign-preset-book"),
            json!({"preset_id":id})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        a.call("GET", &format!("/books/{}/tts-defaults", a.b), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn queued_preset_delete_keeps_publication_snapshot() {
    let a = AudioFixture::new().await;
    let p: String = sqlx::query_scalar("SELECT provider_id FROM tts_models WHERE id=?")
        .bind(&a.m)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let(s,preset)=a.call("POST","/admin/tts/presets",json!({"provider_id":p,"model_key":"fake-fast","voice_key":"fake-low","options":{},"name":"入队时的名字"})).await;
    assert_eq!(s, StatusCode::CREATED);
    let id = preset["id"].as_str().unwrap();
    let (s, job) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/sections/{}/generate", a.s),
        Some("queued-preset-delete"),
        json!({"preset_id":id}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, changed, _) =
        a.f.call(
            "PATCH",
            &format!("/admin/tts/presets/{id}"),
            &a.c,
            &a.t,
            Some(&tag(&preset)),
            json!({"name":"后来的名字","options":{"speed":1.5}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        a.f.call(
            "DELETE",
            &format!("/admin/tts/presets/{id}"),
            &a.c,
            &a.t,
            Some(&tag(&changed)),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let queued = worker.claim().await.unwrap().unwrap();
    assert_eq!(queued, job["id"]);
    worker.execute(&queued).await.unwrap();
    let audio = a.list().await;
    assert_eq!(audio["items"][0]["preset_name"], "入队时的名字");
    assert!(audio["items"][0]["preset_id"].is_null());
    assert_eq!(audio["items"][0]["options"]["speed"], 1.0);
}
#[allow(clippy::too_many_arguments)]
async fn wire(
    a: &AudioFixture,
    w: &mut Vec<Value>,
    method: &str,
    path: &str,
    contract: &str,
    etag: Option<&str>,
    input: Value,
) -> Value {
    let (s, v, _) =
        a.f.call(method, path, &a.c, &a.t, etag, input.clone())
            .await;
    assert!(s.is_success(), "{method} {path}: {s} {v}");
    w.push(json!({"path":contract,"method":method.to_lowercase(),"status":s.as_u16(),"request":input,"response":v}));
    v
}
async fn current(a: &AudioFixture, id: &str) -> Value {
    let p: String = sqlx::query_scalar("SELECT provider_id FROM tts_models WHERE id=?")
        .bind(&a.m)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let (_, v) = a
        .call(
            "GET",
            &format!("/admin/tts/providers/{p}/presets"),
            Value::Null,
        )
        .await;
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["presets"].as_array().unwrap())
        .find(|p| p["id"] == id)
        .unwrap()
        .clone()
}
#[tokio::test]
async fn export_contract_fixtures_presets_http_snapshots_defaults_and_legacy() {
    let a = AudioFixture::new().await;
    let mut wires = Vec::new();
    let p: String = sqlx::query_scalar("SELECT provider_id FROM tts_models WHERE id=?")
        .bind(&a.m)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    // Newly configured presets do not depend on compatibility model enablement.
    sqlx::query("UPDATE tts_models SET enabled=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let input = json!({"provider_id":p,"model_key":"fake-fast","voice_key":"fake-low","options":{"speed":0.85},"name":"Slow CASE","note":"睡前","enabled":true});
    let first = wire(
        &a,
        &mut wires,
        "POST",
        "/admin/tts/presets",
        "/admin/tts/presets",
        None,
        input.clone(),
    )
    .await;
    let id = first["id"].as_str().unwrap();
    let mut second_input = input.clone();
    second_input["name"] = json!("标准");
    second_input["options"] = json!({"speed":1.2});
    let second = wire(
        &a,
        &mut wires,
        "POST",
        "/admin/tts/presets",
        "/admin/tts/presets",
        None,
        second_input,
    )
    .await;
    let second_id = second["id"].as_str().unwrap();
    let mut conflict = input.clone();
    conflict["name"] = json!("slow case");
    let (s, v) = a.call("POST", "/admin/tts/presets", conflict).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"]["code"], "PRESET_NAME_TAKEN");
    assert_eq!(v["error"]["field_errors"][0]["key"], "name");
    for patch in [
        json!({"provider_id":"other"}),
        json!({"voice_key":"missing"}),
        json!({"name":null}),
        json!({"options":{"unknown":1}}),
    ] {
        let (s, _, _) =
            a.f.call(
                "PATCH",
                &format!("/admin/tts/presets/{id}"),
                &a.c,
                &a.t,
                Some(&tag(&first)),
                patch,
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(
        a.call(
            "PATCH",
            &format!("/admin/tts/presets/{id}"),
            json!({"note":"新"})
        )
        .await
        .0,
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        a.f.call(
            "PATCH",
            &format!("/admin/tts/presets/{id}"),
            &a.c,
            &a.t,
            Some("\"0\""),
            json!({"note":"新"})
        )
        .await
        .0,
        StatusCode::PRECONDITION_FAILED
    );
    let groups = wire(
        &a,
        &mut wires,
        "GET",
        &format!("/admin/tts/providers/{p}/presets"),
        "/admin/tts/providers/{id}/presets",
        None,
        Value::Null,
    )
    .await;
    assert_eq!(groups["items"].as_array().unwrap().len(), 2);
    let list = wire(
        &a,
        &mut wires,
        "GET",
        "/tts/presets",
        "/tts/presets",
        None,
        Value::Null,
    )
    .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        a.call("GET", &format!("/tts/models/{}/voices", a.m), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    wire(
        &a,
        &mut wires,
        "GET",
        &format!("/admin/tts/models/{}/voices", a.m),
        "/admin/tts/models/{id}/voices",
        None,
        Value::Null,
    )
    .await;
    let preview = wire(
        &a,
        &mut wires,
        "POST",
        "/admin/tts/presets/preview",
        "/admin/tts/presets/preview",
        None,
        input.clone(),
    )
    .await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_presets")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        2
    );
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let demo = worker.claim().await.unwrap().unwrap();
    worker.execute(&demo).await.unwrap();
    assert_eq!(
        a.call(
            "GET",
            &format!("/tts/demos/{}", preview["id"].as_str().unwrap()),
            Value::Null
        )
        .await
        .1["status"],
        "ready"
    );
    wire(
        &a,
        &mut wires,
        "GET",
        &format!("/tts/presets/{id}/demo"),
        "/tts/presets/{id}/demo",
        None,
        Value::Null,
    )
    .await;
    // The user catalog exposes enabled saved presets directly.
    let projection = wire(
        &a,
        &mut wires,
        "GET",
        "/tts/presets",
        "/tts/presets",
        None,
        Value::Null,
    )
    .await;
    assert_eq!(projection["items"][0]["model_id"], a.m);
    let body = json!({"preset_id":id});
    let (s, job) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/sections/{}/generate", a.s),
        Some("preset-single"),
        body.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{job}");
    assert_eq!(job["preset_name"], "Slow CASE");
    let queued = worker.claim().await.unwrap().unwrap();
    worker.execute(&queued).await.unwrap();
    let batch = json!({"scope":{"kind":"book"},"preset_id":second_id,"skip_existing":false});
    let (s, result) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/books/{}/generate-batch", a.b),
        Some("preset-batch"),
        batch.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{result}");
    let queued = worker.claim().await.unwrap().unwrap();
    worker.execute(&queued).await.unwrap();
    let audio = a.list().await;
    assert_eq!(audio["items"].as_array().unwrap().len(), 2);
    let names = audio["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["preset_name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Slow CASE") && names.contains(&"标准"));
    assert_eq!(audio["items"][0]["options"]["speed"], 1.2);
    assert_eq!(audio["items"][1]["options"]["speed"], 0.85);
    let rename = json!({"name":"Renamed","options":{"speed":1.5}});
    let changed = wire(
        &a,
        &mut wires,
        "PATCH",
        &format!("/admin/tts/presets/{id}"),
        "/admin/tts/presets/{id}",
        Some(&tag(&first)),
        rename.clone(),
    )
    .await;
    assert_eq!(
        call(
            &a.f,
            &a.c,
            &a.t,
            "POST",
            &format!("/sections/{}/generate", a.s),
            Some("preset-single"),
            body.clone()
        )
        .await
        .1,
        job
    );
    let default_path = format!("/books/{}/tts-defaults", a.b);
    assert_eq!(
        a.call("PUT", &default_path, json!({"preset_id":id}))
            .await
            .0,
        StatusCode::OK
    );
    let deletion = wire(
        &a,
        &mut wires,
        "DELETE",
        &format!("/admin/tts/presets/{id}"),
        "/admin/tts/presets/{id}",
        Some(&tag(&changed)),
        Value::Null,
    )
    .await;
    assert_eq!(deletion, json!({"deleted":false,"affected_books":1}));
    let (s, unconfirmed, _) =
        a.f.call(
            "DELETE",
            &format!("/admin/tts/presets/{id}?confirm=true&affected_books=0"),
            &a.c,
            &a.t,
            Some(&tag(&changed)),
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(unconfirmed, json!({"deleted":false,"affected_books":1}));
    // Unrelated legacy-only defaults must retain every stored field.
    sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('legacy-book',?,'旧默认',1,1)").bind(&a.u).execute(&a.f.pool).await.unwrap();
    sqlx::query("INSERT INTO book_tts_defaults(book_id,model_id,voice_key,options_json,updated_at_ms) VALUES('legacy-book',?,'fake-low','{ \"speed\":1.0 }',123)").bind(&a.m).execute(&a.f.pool).await.unwrap();
    wire(
        &a,
        &mut wires,
        "DELETE",
        &format!("/admin/tts/presets/{id}?confirm=true&affected_books=1"),
        "/admin/tts/presets/{id}",
        Some(&tag(&changed)),
        Value::Null,
    )
    .await;
    assert_eq!(
        a.call("GET", &default_path, Value::Null).await.1["options"]["speed"],
        1.2
    );
    assert_eq!(
        a.call(
            "GET",
            &format!("/jobs/{}", job["id"].as_str().unwrap()),
            Value::Null
        )
        .await
        .1["preset_name"],
        "Slow CASE"
    );
    assert_eq!(a.list().await["items"][1]["preset_name"], "Slow CASE");
    assert_eq!(
        call(
            &a.f,
            &a.c,
            &a.t,
            "POST",
            &format!("/sections/{}/generate", a.s),
            Some("preset-single"),
            body
        )
        .await
        .1,
        job
    );
    let legacy = sqlx::query("SELECT * FROM book_tts_defaults WHERE book_id='legacy-book'")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(legacy.get::<&str, _>("options_json"), "{ \"speed\":1.0 }");
    assert_eq!(legacy.get::<i64, _>("updated_at_ms"), 123);
    assert!(legacy.get::<Option<&str>, _>("preset_id").is_none());
    let now = current(&a, second_id).await;
    let duplicate = wire(
        &a,
        &mut wires,
        "POST",
        &format!("/admin/tts/presets/{second_id}/duplicate"),
        "/admin/tts/presets/{id}/duplicate",
        Some(&tag(&now)),
        Value::Null,
    )
    .await;
    assert_eq!(duplicate["enabled"], false);
    let dup_id = duplicate["id"].as_str().unwrap();
    let enabled = wire(
        &a,
        &mut wires,
        "PATCH",
        &format!("/admin/tts/presets/{dup_id}"),
        "/admin/tts/presets/{id}",
        Some(&tag(&duplicate)),
        json!({"enabled":true,"options":{"speed":0.65}}),
    )
    .await;
    let default = wire(
        &a,
        &mut wires,
        "PUT",
        &format!("/admin/tts/presets/{dup_id}/site-default"),
        "/admin/tts/presets/{id}/site-default",
        Some(&tag(&enabled)),
        Value::Null,
    )
    .await;
    assert_eq!(default["is_site_default"], true);
    // Deleted book defaults follow later site-default changes rather than pinning.
    assert_eq!(
        a.call("GET", &default_path, Value::Null).await.1["options"]["speed"],
        0.65
    );
    assert!(a.call("GET", &default_path, Value::Null).await.1["preset_id"].is_null());
    let n = current(&a, second_id).await;
    let order = json!({"provider_id":p,"preset_ids":[dup_id,second_id],"versions":{dup_id:default["version"],second_id:n["version"]}});
    wire(
        &a,
        &mut wires,
        "PUT",
        "/admin/tts/presets/order",
        "/admin/tts/presets/order",
        None,
        order.clone(),
    )
    .await;
    assert_eq!(
        a.call("PUT", "/admin/tts/presets/order", order).await.0,
        StatusCode::PRECONDITION_FAILED
    );
    // Provider and model availability changes hide rows without deleting settings.
    for sql in [
        "UPDATE tts_providers SET enabled=0",
        "UPDATE tts_models SET present=0",
    ] {
        sqlx::query(sql).execute(&a.f.pool).await.unwrap();
        assert!(a.call("GET", "/tts/presets", Value::Null).await.1["items"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            a.call(
                "GET",
                &format!("/admin/tts/providers/{p}/presets"),
                Value::Null
            )
            .await
            .0,
            StatusCode::OK
        );
        sqlx::query("UPDATE tts_providers SET enabled=1")
            .execute(&a.f.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_models SET present=1")
            .execute(&a.f.pool)
            .await
            .unwrap();
    }
    assert_eq!(
        a.call("GET", "/tts/presets", Value::Null).await.1["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // Old expanded generation is rejected; saved-preset generation and historical playback remain usable.
    let legacy = a.call("GET", &default_path, Value::Null).await.1;
    let (s,old)=call(&a.f,&a.c,&a.t,"POST",&format!("/sections/{}/generate",a.s),Some("old-after-delete"),json!({"model_id":legacy["model_id"],"voice_key":legacy["voice_key"],"options":legacy["options"]})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{old}");
    let (s, old) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/sections/{}/generate", a.s),
        Some("preset-after-delete"),
        json!({"preset_id":second_id}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{old}");
    let queued = worker.claim().await.unwrap().unwrap();
    worker.execute(&queued).await.unwrap();
    let all = a.list().await;
    let file = all["items"][0]["file_url"].as_str().unwrap();
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(file)
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    sqlx::query("UPDATE users SET role='user' WHERE id=?")
        .bind(&a.u)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("POST", "/admin/tts/presets", input.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        a.call(
            "GET",
            &format!("/admin/tts/providers/{p}/presets"),
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE tts_models SET enabled=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call(
            "GET",
            &format!("/admin/tts/models/{}/voices", a.m),
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        a.call("GET", &format!("/tts/models/{}/voices", a.m), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    wire(
        &a,
        &mut wires,
        "POST",
        "/tts/demos",
        "/tts/demos",
        None,
        json!({"preset_id":second_id}),
    )
    .await;
    assert_eq!(
        a.call(
            "POST",
            "/tts/demos",
            json!({"model_id":a.m,"voice_key":"fake-low"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let root = std::path::Path::new(&path).parent().unwrap();
        let mut studio = json!({});
        crate::tts::adapters::voicestudio::annotate(&mut studio, "voicestudio", "moss-tts-nano");
        std::fs::write(
            root.join("preset-dto.json"),
            json!({"StudioPolicy":studio["studio_policy"],"Preset":first,"PresetInput":input,"PresetEdit":rename}).to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join("preset-wire.json"),
            serde_json::to_vec(&wires).unwrap(),
        )
        .unwrap();
    }
}

/// 保存书籍默认值和预览批量任务时，既要校验声音归属，也要检查目标来源的克隆策略。
#[tokio::test]
async fn book_defaults_and_batch_preview_enforce_provider_clone_policy() {
    let a = AudioFixture::new().await;
    // A 5 s reference: valid for the fake provider (min 3 s), rejected by
    // MiniMax (min 10 s) and by any xAI combination.
    let reference = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,language,file_path,byte_size,file_sha256,duration_ms,transcript,version,created_at_ms,updated_at_ms) VALUES(?,?,'T16 合成参考','zh',?,1,?,5000,'',1,1,1)")
        .bind(&reference)
        .bind(&a.u)
        .bind(format!("reference_voices/{reference}.wav"))
        .bind("0".repeat(64))
        .execute(&a.f.pool)
        .await
        .unwrap();
    for (kind, expected) in [
        ("minimax", "REFERENCE_VOICE_INELIGIBLE"),
        ("xai", "REFERENCE_VOICE_UNSUPPORTED"),
    ] {
        let provider = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,?, '合成来源','https://synthetic.invalid',1,100,60,1,1)")
            .bind(&provider)
            .bind(kind)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let model = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,enabled,capabilities_json,option_schema_json,default_options_json,present,created_at_ms,updated_at_ms) VALUES(?,?, 'synthetic-model','合成模型',1,?,?,?,1,1,1)")
            .bind(&model)
            .bind(&provider)
            .bind(r#"{"max_input_chars":5000,"count_rule":"chars","timestamps":"none","languages":["zh"]}"#)
            .bind(r#"{"fields":[]}"#)
            .bind("{}")
            .execute(&a.f.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,present,updated_at_ms) VALUES(?,?,'','synthetic-voice','合成声音','builtin',1,1)")
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&provider)
            .execute(&a.f.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) VALUES(?,?,?,'synthetic-voice','{}',?,1,1,1)")
            .bind(&model)
            .bind(&provider)
            .bind("synthetic-model")
            .bind(format!("T16预设{}",&provider[..8]))
            .execute(&a.f.pool)
            .await
            .unwrap();
        let (s, b) = a
            .call(
                "PUT",
                &format!("/books/{}/tts-defaults", a.b),
                json!({"preset_id":model,"reference_voice_id":reference}),
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{kind} {b}");
        assert_eq!(b["error"]["code"], expected, "{kind}");
        let (s, b) = a
            .call(
                "POST",
                &format!("/books/{}/generate-batch/preview", a.b),
                json!({"scope":{"kind":"book"},"skip_existing":true,"preset_id":model,"reference_voice_id":reference}),
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{kind} {b}");
        assert_eq!(b["error"]["code"], expected, "{kind}");
    }
    // The fake provider accepts the same 5 s reference.
    let preset = a.selection(&a.m, "fake-low", json!({})).await;
    let (s, b) = a
        .call(
            "PUT",
            &format!("/books/{}/tts-defaults", a.b),
            json!({"preset_id":preset["preset_id"].as_str().unwrap(),"reference_voice_id":reference}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["reference_voice_id"], reference);
}
