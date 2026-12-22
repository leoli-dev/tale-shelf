use super::*;

async fn source(a: &AudioFixture) -> String {
    sqlx::query_scalar("SELECT provider_id FROM tts_models WHERE id=?")
        .bind(&a.m)
        .fetch_one(&a.f.pool)
        .await
        .unwrap()
}
#[tokio::test]
async fn projected_defaults_keep_legacy_alternate_cache_distinct_and_publish_normalized_clip_identity(
) {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    let (s, legacy) = a
        .call(
            "POST",
            "/tts/demos",
            json!({"model_id":a.m,"voice_key":"fake-high","options":{}}),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let job = worker.claim().await.unwrap().unwrap();
    worker.execute(&job).await.unwrap();
    let legacy_ready = a
        .call(
            "GET",
            &format!("/tts/demos/{}", legacy["id"].as_str().unwrap()),
            Value::Null,
        )
        .await
        .1;
    assert_eq!(legacy_ready["options"]["speed"], 1.0);
    preset(&a, &p, "投影默认慢读", 0.85).await;
    let projection = a.call("GET", "/tts/presets", Value::Null).await.1;
    assert_eq!(projection["items"][0]["options"]["speed"], 0.85);
    let voices = a
        .call(
            "GET",
            &format!("/admin/tts/models/{}/voices?q=fake-high", a.m),
            Value::Null,
        )
        .await
        .1;
    assert_eq!(voices["items"][0]["demo"]["id"], legacy["id"]);
    assert_eq!(voices["items"][0]["demo"]["options"]["speed"], 1.0);
    let (s, projected) = a
        .call(
            "POST",
            "/tts/demos",
            json!({"model_id":a.m,"voice_key":"fake-high","options":{"speed":0.85}}),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert_ne!(projected["id"], legacy["id"]);
    assert_eq!(projected["options"]["speed"], 0.85);
    let job = worker.claim().await.unwrap().unwrap();
    worker.execute(&job).await.unwrap();
    let ready = a
        .call(
            "GET",
            &format!("/tts/demos/{}", projected["id"].as_str().unwrap()),
            Value::Null,
        )
        .await
        .1;
    assert_eq!(ready["status"], "ready");
    assert_eq!(ready["options"]["speed"], 0.85);
}
async fn extra_source(a: &AudioFixture, label: &str) -> Value {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake',?,'internal:',1,100,60,2,2)").bind(&id).bind(label).execute(&a.f.pool).await.unwrap();
    let mut tx = a.f.pool.begin().await.unwrap();
    crate::tts::catalog::upsert(&mut tx, &id, crate::tts::adapters::fake::catalog())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    a.call("GET", &format!("/admin/tts/providers/{id}"), Value::Null)
        .await
        .1
}
async fn preset(a: &AudioFixture, p: &str, name: &str, speed: f64) -> Value {
    let(s,v)=a.call("POST","/admin/tts/presets",json!({"provider_id":p,"model_key":"fake-fast","voice_key":"fake-low","options":{"speed":speed},"name":name})).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v
}
async fn new_book(a: &AudioFixture, title: &str) -> String {
    let (s, v) = a.call("POST", "/books", json!({"title":title})).await;
    assert_eq!(s, StatusCode::CREATED);
    v["id"].as_str().unwrap().to_owned()
}
async fn assign(a: &AudioFixture, book: &str, id: &str) {
    assert_eq!(
        a.call(
            "PUT",
            &format!("/books/{book}/tts-defaults"),
            json!({"preset_id":id})
        )
        .await
        .0,
        StatusCode::OK
    );
}
#[tokio::test]
async fn permutation_preserves_reusable_rank_gaps_and_unmoved_versions() {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    let mut ids = Vec::new();
    for name in ["A1", "B1", "A2", "B2", "A3"] {
        let created = preset(&a, &p, name, 1.0).await;
        ids.push(created["id"].as_str().unwrap().to_owned());
    }
    for (id, rank) in ids.iter().zip([1_i64, 5, 10, 40, 90]) {
        sqlx::query("UPDATE tts_presets SET sort_order=? WHERE id=?")
            .bind(rank)
            .bind(id)
            .execute(&a.f.pool)
            .await
            .unwrap();
    }
    let snapshot = || {
        sqlx::query_as::<_, (String, i64, i64, i64)>(
            "SELECT id,sort_order,version,updated_at_ms FROM tts_presets ORDER BY id",
        )
        .fetch_all(&a.f.pool)
    };
    let before = snapshot().await.unwrap();
    let versions: std::collections::HashMap<_, _> = before
        .iter()
        .map(|(id, _, v, _)| (id.clone(), *v))
        .collect();
    let mut reordered = ids.clone();
    reordered.swap(2, 4);
    let body = json!({"provider_id":p,"preset_ids":reordered,"versions":versions});
    assert_eq!(
        a.call("PUT", "/admin/tts/presets/order", body).await.0,
        StatusCode::OK
    );
    let after = snapshot().await.unwrap();
    for old in &before {
        let now = after.iter().find(|r| r.0 == old.0).unwrap();
        if old.0 == ids[2] {
            assert_eq!(now.1, 90);
            assert_eq!(now.2, old.2 + 1);
        } else if old.0 == ids[4] {
            assert_eq!(now.1, 10);
            assert_eq!(now.2, old.2 + 1);
        } else {
            assert_eq!(now, old);
        }
    }
    let versions: std::collections::HashMap<_, _> =
        after.iter().map(|(id, _, v, _)| (id.clone(), *v)).collect();
    assert_eq!(
        a.call(
            "PUT",
            "/admin/tts/presets/order",
            json!({"provider_id":p,"preset_ids":reordered,"versions":versions})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(snapshot().await.unwrap(), after);
    let untouched = before.iter().find(|r| r.0 == ids[1]).unwrap();
    assert_eq!(
        a.f.call(
            "PATCH",
            &format!("/admin/tts/presets/{}", ids[1]),
            &a.c,
            &a.t,
            Some(&format!("\"{}\"", untouched.2)),
            json!({"note":"未移动的编辑仍然有效"})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn unavailable_designation_falls_through_without_reassignment_and_count_confirmation_tracks_real_references(
) {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    let first = preset(&a, &p, "指定默认", 0.85).await;
    let other = extra_source(&a, "可用备用来源").await;
    let other = other["id"].as_str().unwrap();
    let next = preset(&a, other, "可用备用", 1.2).await;
    let read_path = format!("/books/{}/tts-defaults", a.b);
    let read = || a.call("GET", &read_path, Value::Null);
    for (table, key) in [
        ("tts_providers", "enabled"),
        ("tts_models", "present"),
        ("tts_voices", "present"),
    ] {
        let condition = if table == "tts_providers" {
            "id"
        } else {
            "provider_id"
        };
        sqlx::query(&format!("UPDATE {table} SET {key}=0 WHERE {condition}=?"))
            .bind(&p)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let d = read().await.1;
        assert!(d["preset_id"].is_null());
        assert_eq!(d["effective_preset_id"], next["id"]);
        assert!(sqlx::query_scalar::<_, bool>(
            "SELECT is_site_default FROM tts_presets WHERE id=?"
        )
        .bind(first["id"].as_str().unwrap())
        .fetch_one(&a.f.pool)
        .await
        .unwrap());
        sqlx::query(&format!("UPDATE {table} SET {key}=1 WHERE {condition}=?"))
            .bind(&p)
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(read().await.1["effective_preset_id"], first["id"]);
    }
    let victim = preset(&a, &p, "等待确认", 1.1).await;
    let id = victim["id"].as_str().unwrap();
    let second_book = new_book(&a, "替换引用集合").await;
    assign(&a, &a.b, id).await;
    let path = format!("/admin/tts/presets/{id}");
    let etag = tag(&victim);
    assert_eq!(
        a.f.call("DELETE", &path, &a.c, &a.t, Some(&etag), Value::Null)
            .await
            .1,
        json!({"deleted":false,"affected_books":1})
    );
    sqlx::query("DELETE FROM book_tts_defaults WHERE book_id=?")
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assign(&a, &second_book, id).await;
    assert_eq!(
        a.f.call(
            "DELETE",
            &format!("{path}?confirm=true&affected_books=1"),
            &a.c,
            &a.t,
            Some(&etag),
            Value::Null
        )
        .await
        .1,
        json!({"deleted":true,"affected_books":1})
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM book_tts_defaults WHERE book_id IN (?,?)"
        )
        .bind(&a.b)
        .bind(&second_book)
        .fetch_one(&a.f.pool)
        .await
        .unwrap(),
        0
    );
    let zero = preset(&a, &p, "降为零引用", 1.0).await;
    let id = zero["id"].as_str().unwrap();
    assign(&a, &a.b, id).await;
    let path = format!("/admin/tts/presets/{id}");
    let etag = tag(&zero);
    assert_eq!(
        a.f.call("DELETE", &path, &a.c, &a.t, Some(&etag), Value::Null)
            .await
            .1["affected_books"],
        1
    );
    sqlx::query("DELETE FROM book_tts_defaults WHERE book_id=?")
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.f.call(
            "DELETE",
            &format!("{path}?confirm=true&affected_books=1"),
            &a.c,
            &a.t,
            Some(&etag),
            Value::Null
        )
        .await
        .1,
        json!({"deleted":false,"affected_books":0})
    );
    assert_eq!(
        a.f.call(
            "DELETE",
            &format!("{path}?confirm=true&affected_books=0"),
            &a.c,
            &a.t,
            Some(&etag),
            Value::Null
        )
        .await
        .1,
        json!({"deleted":true,"affected_books":0})
    );
    let b = preset(&a, &p, "并发默认乙", 1.0).await;
    let c = preset(&a, &p, "并发默认丙", 1.1).await;
    let pb = format!(
        "/admin/tts/presets/{}/site-default",
        b["id"].as_str().unwrap()
    );
    let pc = format!(
        "/admin/tts/presets/{}/site-default",
        c["id"].as_str().unwrap()
    );
    let eb = tag(&b);
    let ec = tag(&c);
    let (rb, rc) = tokio::join!(
        a.f.call("PUT", &pb, &a.c, &a.t, Some(&eb), Value::Null),
        a.f.call("PUT", &pc, &a.c, &a.t, Some(&ec), Value::Null)
    );
    assert_eq!(rb.0, StatusCode::OK);
    assert_eq!(rc.0, StatusCode::OK);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_presets WHERE is_site_default=1")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn preset_admission_rejects_both_expanded_paths_and_preserves_legacy_storage() {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    sqlx::query("UPDATE tts_models SET enabled=0,default_options_json='{\"speed\":1.4}'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let before: Vec<(String, i64, Option<String>, String)> = sqlx::query_as(
        "SELECT id,enabled,default_voice_key,default_options_json FROM tts_models ORDER BY id",
    )
    .fetch_all(&a.f.pool)
    .await
    .unwrap();
    let first = preset(&a, &p, "新设置慢读", 0.85).await;
    let id = first["id"].as_str().unwrap();
    for flag in [0, 1] {
        sqlx::query("UPDATE tts_models SET enabled=?")
            .bind(flag)
            .execute(&a.f.pool)
            .await
            .unwrap();
        for (method, path, input) in [
            (
                "POST",
                format!("/sections/{}/generate", a.s),
                json!({"model_id":a.m,"voice_key":"fake-low","options":{}}),
            ),
            (
                "POST",
                format!("/books/{}/generate-batch/preview", a.b),
                json!({"scope":{"kind":"book"},"skip_existing":true,"model_id":a.m,"voice_key":"fake-low","options":{}}),
            ),
            (
                "POST",
                format!("/books/{}/generate-batch", a.b),
                json!({"scope":{"kind":"book"},"skip_existing":true,"model_id":a.m,"voice_key":"fake-low","options":{}}),
            ),
            (
                "PUT",
                format!("/books/{}/tts-defaults", a.b),
                json!({"model_id":a.m,"voice_key":"fake-low","options":{}}),
            ),
        ] {
            let (status, body) = call(
                &a.f,
                &a.c,
                &a.t,
                method,
                &path,
                Some("expanded-rejected"),
                input,
            )
            .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        }
        for path in [
            "/tts/models".to_owned(),
            "/tts/generation-models".to_owned(),
            format!("/tts/models/{}/voices", a.m),
        ] {
            assert_eq!(
                a.call("GET", &path, Value::Null).await.0,
                StatusCode::NOT_FOUND
            );
        }
    }
    sqlx::query("UPDATE tts_models SET enabled=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (status, clip) = a.call("POST", "/tts/demos", json!({"preset_id":id})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mut worker = crate::tts::worker::Worker::new(a.f.pool.clone(), a.f.files.clone());
    worker.fake_enabled = true;
    let job = worker.claim().await.unwrap().unwrap();
    worker.execute(&job).await.unwrap();
    let ready = a
        .call(
            "GET",
            &format!("/tts/demos/{}", clip["id"].as_str().unwrap()),
            Value::Null,
        )
        .await
        .1;
    assert_eq!(ready["status"], "ready");
    assert_eq!(ready["options"]["speed"], 0.85);
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ready["file_url"].as_str().unwrap())
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .is_empty());
    let (status, job) = call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("/sections/{}/generate", a.s),
        Some("preset-admission"),
        json!({"preset_id":id}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let claimed = worker.claim().await.unwrap().unwrap();
    worker.execute(&claimed).await.unwrap();
    assert_eq!(a.list().await["items"][0]["options"]["speed"], 0.85);
    assign(&a, &a.b, id).await;
    let disabled =
        a.f.call(
            "PATCH",
            &format!("/admin/tts/presets/{id}"),
            &a.c,
            &a.t,
            Some(&tag(&first)),
            json!({"enabled":false}),
        )
        .await;
    assert_eq!(disabled.0, StatusCode::OK);
    assert_eq!(
        a.call("GET", "/tts/presets", Value::Null).await.1["items"],
        json!([])
    );
    let defaults = a
        .call("GET", &format!("/books/{}/tts-defaults", a.b), Value::Null)
        .await
        .1;
    assert_eq!(defaults["preset_id"], id);
    assert!(defaults["effective_preset_id"].is_null());
    assert!(defaults["preset"].is_null());
    let after: Vec<(String, i64, Option<String>, String)> = sqlx::query_as(
        "SELECT id,enabled,default_voice_key,default_options_json FROM tts_models ORDER BY id",
    )
    .fetch_all(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(before, after);
}
#[tokio::test]
async fn private_book_defaults_do_not_leak_through_admin_catalog_actions_names_or_order() {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,role,password_hash,must_change_password,created_at_ms,updated_at_ms) SELECT 'private-owner','private-owner','private-owner','另一位读者','user',password_hash,0,1,1 FROM users WHERE id=?").bind(&a.u).execute(&a.f.pool).await.unwrap();
    let (session, cookie) = a.f.login("private-owner", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let (s, book, _) =
        a.f.call(
            "POST",
            "/books",
            &cookie,
            csrf,
            None,
            json!({"title":"不应公开的书名"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let book = book["id"].as_str().unwrap();
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,migration_book_id,created_at_ms,updated_at_ms) VALUES('private-fallback',?,'fake-fast','fake-low','{\"speed\":0.75}','不应公开的书名 默认',0,?,1,1)").bind(&p).bind(book).execute(&a.f.pool).await.unwrap();
    sqlx::query("INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,'private-fallback',?,'fake-low','{\"speed\":0.75}',1)").bind(book).bind(&a.m).execute(&a.f.pool).await.unwrap();
    let (s, owned, _) =
        a.f.call(
            "GET",
            &format!("/books/{book}/tts-defaults"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(owned["preset"]["name"], "不应公开的书名 默认");
    assert_eq!(owned["effective_preset_id"], "private-fallback");
    assert_eq!(
        a.call("GET", &format!("/books/{book}/tts-defaults"), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let groups = a
        .call(
            "GET",
            &format!("/admin/tts/providers/{p}/presets"),
            Value::Null,
        )
        .await
        .1
        .to_string();
    assert!(!groups.contains("private-fallback") && !groups.contains("不应公开"));
    assert_eq!(
        a.call("GET", "/tts/presets/private-fallback/demo", Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        a.call(
            "POST",
            "/tts/demos",
            json!({"preset_id":"private-fallback"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    for (method, path, body) in [
        (
            "PATCH",
            "/admin/tts/presets/private-fallback",
            json!({"name":"探测"}),
        ),
        (
            "POST",
            "/admin/tts/presets/private-fallback/duplicate",
            Value::Null,
        ),
        (
            "PUT",
            "/admin/tts/presets/private-fallback/site-default",
            Value::Null,
        ),
        ("DELETE", "/admin/tts/presets/private-fallback", Value::Null),
    ] {
        assert_eq!(
            a.f.call(method, path, &a.c, &a.t, Some("\"1\""), body)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    sqlx::query("UPDATE tts_presets SET sort_order=9000 WHERE id='private-fallback'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let public = preset(&a, &p, "不应公开的书名 默认", 0.85).await;
    assert_eq!(public["name"], owned["preset"]["name"]);
    assert_ne!(public["id"], "private-fallback");
    assert_eq!(public["sort_order"], 1);
    let (s, _, _) =
        a.f.call(
            "POST",
            &format!(
                "/admin/tts/presets/{}/duplicate",
                public["id"].as_str().unwrap()
            ),
            &a.c,
            &a.t,
            Some(&tag(&public)),
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let visible = a.call("GET", "/tts/presets", Value::Null).await.1;
    assert_eq!(visible["items"].as_array().unwrap().len(), 1);
    assert_eq!(visible["items"][0]["id"], public["id"]);
    let rows = a
        .call(
            "GET",
            &format!("/admin/tts/providers/{p}/presets"),
            Value::Null,
        )
        .await
        .1;
    let all: Vec<_> = rows["items"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["presets"].as_array().unwrap())
        .collect();
    let ids: Vec<_> = all.iter().map(|p| p["id"].clone()).collect();
    let versions: serde_json::Map<String, Value> = all
        .iter()
        .map(|p| (p["id"].as_str().unwrap().to_owned(), p["version"].clone()))
        .collect();
    assert_eq!(
        a.call(
            "PUT",
            "/admin/tts/presets/order",
            json!({"provider_id":p,"preset_ids":ids,"versions":versions})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (s, owned, _) =
        a.f.call(
            "GET",
            &format!("/books/{book}/tts-defaults"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(owned["preset"]["name"], "不应公开的书名 默认");
}

#[tokio::test]
async fn export_contract_fixtures_source_delete_confirms_changed_zero_impact_scopes_legacy_and_private_defaults_and_repairs_site(
) {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    let first = preset(&a, &p, "待删除来源默认", 0.85).await;
    let other = extra_source(&a, "保留来源").await;
    let other = other["id"].as_str().unwrap();
    let next = preset(&a, other, "保留全站预设", 1.2).await;
    let private = new_book(&a, "私有默认").await;
    let legacy = new_book(&a, "过渡默认").await;
    let untouched = new_book(&a, "无关默认").await;
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,migration_book_id,created_at_ms,updated_at_ms) VALUES('source-private',?,'fake-fast','fake-low','{\"speed\":0.75}','私有默认 默认',0,?,1,1)").bind(&p).bind(&private).execute(&a.f.pool).await.unwrap();
    sqlx::query("INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,'source-private',?,'fake-low','{\"speed\":0.75}',1)").bind(&private).bind(&a.m).execute(&a.f.pool).await.unwrap();
    assign(&a, &a.b, first["id"].as_str().unwrap()).await;
    sqlx::query("INSERT INTO book_tts_defaults(book_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,?,'fake-low','{ \"speed\": 1.1 }',777)").bind(&legacy).bind(&a.m).execute(&a.f.pool).await.unwrap();
    let other_model: String = sqlx::query_scalar(
        "SELECT id FROM tts_models WHERE provider_id=? AND model_key='fake-fast'",
    )
    .bind(other)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO book_tts_defaults(book_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,?,'fake-low','{ \"speed\": 1.4 }',999)").bind(&untouched).bind(&other_model).execute(&a.f.pool).await.unwrap();
    let original:(Option<String>,Option<String>,String,i64)=sqlx::query_as("SELECT preset_id,model_id,options_json,updated_at_ms FROM book_tts_defaults WHERE book_id=?").bind(&untouched).fetch_one(&a.f.pool).await.unwrap();
    let provider = a
        .call("GET", &format!("/admin/tts/providers/{p}"), Value::Null)
        .await
        .1;
    let etag = tag(&provider);
    let path = format!("/admin/tts/providers/{p}");
    let (s, impact, _) =
        a.f.call("DELETE", &path, &a.c, &a.t, Some(&etag), Value::Null)
            .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(impact, json!({"deleted":false,"affected_books":3}));
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let root = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(root.join("preset-repair-wire.json"),json!([
            {"path":"/admin/tts/providers/{id}","method":"delete","status":200,"request":null,"response":impact},
            {"path":"/admin/tts/providers/{id}","method":"delete","status":204,"request":null,"response":null}
        ]).to_string()).unwrap();
    }
    sqlx::query("DELETE FROM book_tts_defaults WHERE book_id IN (?,?,?)")
        .bind(&a.b)
        .bind(&private)
        .bind(&legacy)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (s, zero, _) =
        a.f.call(
            "DELETE",
            &format!("{path}?confirm=true&affected_books=3"),
            &a.c,
            &a.t,
            Some(&etag),
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(zero, json!({"deleted":false,"affected_books":0}));
    // Restore all three kinds of references before the next, count-matching confirmation.
    assign(&a, &a.b, first["id"].as_str().unwrap()).await;
    sqlx::query("INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,'source-private',?,'fake-low','{}',1)").bind(&private).bind(&a.m).execute(&a.f.pool).await.unwrap();
    sqlx::query("INSERT INTO book_tts_defaults(book_id,model_id,voice_key,options_json,updated_at_ms) VALUES(?,?,'fake-low','{}',1)").bind(&legacy).bind(&a.m).execute(&a.f.pool).await.unwrap();
    assert_eq!(
        a.f.call(
            "DELETE",
            &format!("{path}?confirm=true&affected_books=3"),
            &a.c,
            &a.t,
            Some(&etag),
            Value::Null
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    for book in [&a.b, &private, &legacy] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM book_tts_defaults WHERE book_id=?")
                .bind(book)
                .fetch_one(&a.f.pool)
                .await
                .unwrap(),
            0
        );
        let fallback = a
            .call("GET", &format!("/books/{book}/tts-defaults"), Value::Null)
            .await
            .1;
        assert!(fallback["preset_id"].is_null());
        assert_eq!(fallback["effective_preset_id"], next["id"]);
    }
    let after:(Option<String>,Option<String>,String,i64)=sqlx::query_as("SELECT preset_id,model_id,options_json,updated_at_ms FROM book_tts_defaults WHERE book_id=?").bind(&untouched).fetch_one(&a.f.pool).await.unwrap();
    assert_eq!(original, after);
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT is_site_default FROM tts_presets WHERE id=?")
            .bind(next["id"].as_str().unwrap())
            .fetch_one(&a.f.pool)
            .await
            .unwrap()
    );
    let zero_source = extra_source(&a, "零引用来源").await;
    assert_eq!(
        a.f.call(
            "DELETE",
            &format!(
                "/admin/tts/providers/{}",
                zero_source["id"].as_str().unwrap()
            ),
            &a.c,
            &a.t,
            Some(&tag(&zero_source)),
            Value::Null
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn omnivoice_preset_api_validates_previews_and_clears_on_switch() {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    sqlx::query(
        "UPDATE tts_providers SET kind='voicestudio',base_url='http://127.0.0.1:1' WHERE id=?",
    )
    .bind(&p)
    .execute(&a.f.pool)
    .await
    .unwrap();
    for model in ["omnivoice", "omnivoice-subprocess"] {
        let defaults = if model == "omnivoice" {
            json!({"seed":5})
        } else {
            json!({})
        };
        sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,default_options_json,created_at_ms,updated_at_ms) SELECT ?,provider_id,?,?,capabilities_json,option_schema_json,?,1,1 FROM tts_models WHERE id=?")
        .bind(model).bind(model).bind(model).bind(defaults.to_string()).bind(&a.m).execute(&a.f.pool).await.unwrap();
    }
    let mut input = json!({"provider_id":p,"model_key":"omnivoice","voice_key":"fake-low","options":{},"name":"Omni"});
    for opts in [
        json!({"seed":null}),
        json!({"seed":"0"}),
        json!({"num_step":129}),
        json!({"private-marker":"private-value"}),
    ] {
        input["options"] = opts;
        for path in ["/admin/tts/presets", "/admin/tts/presets/preview"] {
            let (status, error) = a.call("POST", path, input.clone()).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(!error.to_string().contains("private-"));
        }
    }
    input["options"] = json!({"seed":0,"num_step":32});
    let (status, mut preset) = a.call("POST", "/admin/tts/presets", input).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(preset["options"]["seed"], 0);
    assert_eq!(preset["options"]["num_step"], 32);
    let path = format!("/admin/tts/presets/{}", preset["id"].as_str().unwrap());
    let explicit = preset["options"].clone();
    let sidecar = json!({"speed":1.0,"language":"zh","instructions":""});
    let omitted = json!({"speed":1.0,"language":"zh"});
    for (patch, expected) in [
        (json!({"note":"updated"}), Some(&explicit)),
        (json!({"options":{}}), Some(&omitted)),
        (json!({"options":explicit}), Some(&explicit)),
        (
            json!({"model_key":"omnivoice-subprocess","options":{"seed":0}}),
            None,
        ),
        (json!({"model_key":"omnivoice-subprocess"}), Some(&sidecar)),
        (
            json!({"model_key":"omnivoice","options":{}}),
            Some(&omitted),
        ),
    ] {
        let (s, v, _) =
            a.f.call("PATCH", &path, &a.c, &a.t, Some(&tag(&preset)), patch)
                .await;
        if let Some(options) = expected {
            assert_eq!(s, StatusCode::OK);
            assert_eq!(&v["options"], options);
            preset = v;
        } else {
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        }
    }
}

#[tokio::test]
async fn studio_policy_is_shared_by_model_defaults_presets_and_preview() {
    let a = AudioFixture::new().await;
    let p = source(&a).await;
    sqlx::query(
        "UPDATE tts_providers SET kind='voicestudio',base_url='http://127.0.0.1:1' WHERE id=?",
    )
    .bind(&p)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let old = json!({"speed":1.25,"instructions":"previous","language":"en"});
    for (model, bad) in [
        ("omnivoice", json!({"instructions":"style"})),
        ("cosyvoice", json!({"seed":1})),
        ("qwen3-tts", json!({"speed":1.25})),
        ("moss-tts-nano", json!({"speed":1})),
        ("voxcpm2", json!({"num_step":16})),
        ("indextts2", json!({"language":"ko"})),
        ("omnivoice-subprocess", json!({"seed":1})),
        ("kittentts", json!({"language":"zh"})),
        ("mlx-audio", json!({"seed":1})),
        ("future-engine", json!({"seed":1})),
    ] {
        sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,default_options_json,created_at_ms,updated_at_ms) SELECT ?,provider_id,?,?,capabilities_json,option_schema_json,?,1,1 FROM tts_models WHERE id=?")
 .bind(model).bind(model).bind(model).bind(old.to_string()).bind(&a.m).execute(&a.f.pool).await.unwrap();
        let path = format!("/admin/tts/models/{model}");
        assert_eq!(
            a.call("PATCH", &path, json!({"default_options":bad}))
                .await
                .0,
            422
        );
        let (s, view) = a
            .call("PATCH", &path, json!({"display_name":"synthetic"}))
            .await;
        assert_eq!(s, 200);
        assert_eq!(view["default_options"], old);
        assert_eq!(view["studio_policy"]["upstream_confirmed"], false);
        if matches!(model, "kittentts" | "mlx-audio" | "future-engine") {
            assert_eq!(
                a.call("PATCH", &path, json!({"clone_enabled":true}))
                    .await
                    .0,
                422
            );
        }
        for endpoint in ["/admin/tts/presets", "/admin/tts/presets/preview"] {
            let mut body = json!({"provider_id":p,"model_key":model,"voice_key":"fake-low","options":bad,"name":model});
            assert_eq!(a.call("POST", endpoint, body.clone()).await.0, 422);
            if model == "kittentts" {
                body["options"] = json!({"language":"en"});
                assert_eq!(a.call("POST", endpoint, body).await.0, 422);
            }
        }
    }
    let (s,v)=a.call("POST","/admin/tts/presets",json!({"provider_id":p,"model_key":"omnivoice","voice_key":"fake-low","options":{"seed":0},"name":"switch"})).await;
    assert_eq!(s, 201);
    let path = format!("/admin/tts/presets/{}", v["id"].as_str().unwrap());
    let (s, v, _) =
        a.f.call(
            "PATCH",
            &path,
            &a.c,
            &a.t,
            Some(&tag(&v)),
            json!({"model_key":"moss-tts-nano"}),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["options"], json!({"language":"en"}));
    assert_eq!(v["studio_policy"]["language"], "metadata");
    sqlx::query("UPDATE tts_presets SET options_json=? WHERE model_key='moss-tts-nano'")
        .bind(old.to_string())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (s, v, _) =
        a.f.call(
            "PATCH",
            &path,
            &a.c,
            &a.t,
            Some(&tag(&v)),
            json!({"note":"preserve"}),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["options"], old);
    assert_eq!(v["available"], false);
    let (s, v, _) =
        a.f.call(
            "PATCH",
            &path,
            &a.c,
            &a.t,
            Some(&tag(&v)),
            json!({"options":{"language":"zh"}}),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["available"], true);
}
