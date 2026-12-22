use super::tts::{admin, fixture};
use super::*;
#[tokio::test]
async fn minimax_catalog_warning_defaults_and_language_order_wire() {
    use crate::tts::{ProviderCtx, TtsAdapter};
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (pid, _) = provider(&f, &c, &t).await;
    sqlx::query("UPDATE tts_providers SET kind='minimax' WHERE id=?")
        .bind(&pid)
        .execute(&f.pool)
        .await
        .unwrap();
    let url = reqwest::Url::parse("http://unused.invalid").unwrap();
    let http = crate::tts::registry::http_client(1).unwrap();
    let settings = json!({});
    let catalog = crate::tts::adapters::minimax::MinimaxAdapter
        .discover(&ProviderCtx {
            base_url: &url,
            http: &http,
            secret: None,
            settings: &settings,
        })
        .await
        .unwrap_or_else(|_| panic!());
    let mut tx = f.pool.begin().await.unwrap();
    crate::tts::catalog::upsert(&mut tx, &pid, catalog)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, p, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{pid}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p["kind_display_name"], "MiniMax");
    assert_eq!(p["catalog_error"], "声音列表读取失败，已使用内置声音");
    let (_, models, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{pid}/models"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    let minimax = models["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["present"] == true)
        .collect::<Vec<_>>();
    assert_eq!(minimax.len(), 6);
    assert!(minimax
        .iter()
        .all(|m| m["default_voice_key"] == "Calm_Woman"));
    // Both an assigned voice and an explicit NULL survive discovery, together
    // with the other administrator-owned fields. Newly inserted models seed.
    let mut saved = Vec::new();
    for (i, voice) in [Value::Null, json!("Wise_Woman")].into_iter().enumerate() {
        let id = minimax[i]["id"].as_str().unwrap().to_owned();
        let (status, edited, _) = f.call("PATCH", &format!("/admin/tts/models/{id}"), &c, &t, None,
            json!({"default_voice_key":voice,"display_name":format!("自定 {i}"),"sort_order":40+i,"enabled":true,"default_options":{"speed":1.25}})).await;
        assert_eq!(status, StatusCode::OK, "{edited}");
        saved.push(edited);
    }
    let reinsert = minimax[2]["id"].as_str().unwrap();
    sqlx::query("DELETE FROM tts_models WHERE id=?")
        .bind(reinsert)
        .execute(&f.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        let mut refreshed = crate::tts::adapters::minimax::MinimaxAdapter
            .discover(&ProviderCtx {
                base_url: &url,
                http: &http,
                secret: None,
                settings: &settings,
            })
            .await
            .unwrap_or_else(|_| panic!("synthetic fallback discovery failed"));
        refreshed.voices.push(crate::tts::VoiceSpec {
            model_key: String::new(),
            voice_key: "synthetic-narrator".into(),
            display_name: "Synthetic Narrator".into(),
            language: None,
            gender: None,
            description: None,
            kind: crate::tts::VoiceKind::Builtin,
        });
        let mut tx = f.pool.begin().await.unwrap();
        crate::tts::catalog::upsert(&mut tx, &pid, refreshed)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (_, models, _) = f
            .call(
                "GET",
                &format!("/admin/tts/providers/{pid}/models"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        for edited in &saved {
            let actual = models["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == edited["id"])
                .unwrap();
            for field in [
                "default_voice_key",
                "display_name",
                "sort_order",
                "enabled",
                "default_options",
            ] {
                assert_eq!(actual[field], edited[field], "{field}");
            }
        }
        let inserted = models["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["model_key"] == minimax[2]["model_key"])
            .unwrap();
        assert_ne!(inserted["id"], reinsert);
        assert_eq!(inserted["default_voice_key"], "synthetic-narrator");
    }
    sqlx::query("UPDATE tts_voices SET language=CASE WHEN voice_key='Calm_Woman' THEN 'zh' ELSE 'en' END WHERE provider_id=?").bind(&pid).execute(&f.pool).await.unwrap();
    let endpoint = format!("/admin/tts/providers/{pid}/voices");
    let (status, page, _) = f
        .call(
            "GET",
            &format!("{endpoint}?language=zh"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["voice_key"], "Calm_Woman");
    // Deliberately invert random IDs against labels and add equal display names.
    for (i, name) in ["Zulu", "Alpha", "Alpha"].into_iter().enumerate() {
        let key = format!("ordered-{i}");
        add(&f, &c, &t, &pid, &key, None, name).await;
    }
    let (_, page, _) = f
        .call(
            "GET",
            &format!("{endpoint}?q=ordered"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items[0]["display_name"], "Alpha");
    assert_eq!(items[1]["display_name"], "Alpha");
    assert!(items[0]["id"].as_str() < items[1]["id"].as_str());
    assert_eq!(items[2]["display_name"], "Zulu");
    let cursor = items[0]["id"].as_str().unwrap();
    let (_, page, _) = f
        .call(
            "GET",
            &format!("{endpoint}?q=ordered&cursor={cursor}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
}
async fn provider(f: &Fixture, c: &str, t: &str) -> (String, String) {
    let (s, p, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            c,
            t,
            None,
            json!({"kind":"fake","label":"修订合成来源"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let pid = p["id"].as_str().unwrap().to_owned();
    let mid: String = sqlx::query_scalar(
        "SELECT id FROM tts_models WHERE provider_id=? AND model_key='fake-fast'",
    )
    .bind(&pid)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    (pid, mid)
}
async fn add(
    f: &Fixture,
    c: &str,
    t: &str,
    pid: &str,
    key: &str,
    scope: Option<&str>,
    label: &str,
) -> String {
    let mut body = json!({"voice_key":key,"display_name":label});
    if let Some(scope) = scope {
        body["model_key"] = json!(scope);
    }
    let (s, v, _) = f
        .call(
            "POST",
            &format!("/admin/tts/providers/{pid}/voices"),
            c,
            t,
            None,
            body,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v["id"].as_str().unwrap().into()
}
#[tokio::test]
async fn voice_pages_keep_deleted_anchor_boundary_and_reject_stale_legacy_cursors() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (pid, mid) = provider(&f, &c, &t).await;
    sqlx::query("UPDATE tts_models SET enabled=1 WHERE id=?")
        .bind(&mid)
        .execute(&f.pool)
        .await
        .unwrap();
    // Same label exercises the unique ID tie-breaker; out-of-model rows and
    // filters must not consume the 50 effective positions.
    for i in 0..56 {
        add(
            &f,
            &c,
            &t,
            &pid,
            &format!("paged-{i:02}"),
            None,
            "Synthetic voice",
        )
        .await;
    }
    add(
        &f,
        &c,
        &t,
        &pid,
        "paged-other-model",
        Some("fake-slow"),
        "Synthetic voice",
    )
    .await;
    sqlx::query(
        "UPDATE tts_voices SET language='en' WHERE provider_id=? AND voice_key LIKE 'paged-%'",
    )
    .bind(&pid)
    .execute(&f.pool)
    .await
    .unwrap();
    let admin =
        format!("/admin/tts/providers/{pid}/voices?model_key=fake-fast&q=paged&language=en");
    let generation = format!("/admin/tts/models/{mid}/voices?q=paged&language=en");
    let mut pages = Vec::new();
    for endpoint in [&admin, &generation] {
        let (s, first, _) = f.call("GET", endpoint, &c, &t, None, Value::Null).await;
        assert_eq!(s, StatusCode::OK, "{first}");
        assert_eq!(first["items"].as_array().unwrap().len(), 50);
        let cursor = first["next_cursor"].as_str().unwrap();
        assert!(uuid::Uuid::parse_str(cursor).is_err());
        let (s, next, _) = f
            .call(
                "GET",
                &format!("{endpoint}&cursor={cursor}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(next["items"].as_array().unwrap().len(), 6);
        assert!(next["next_cursor"].is_null());
        pages.push((first, next));
    }
    let anchor = pages[0].0["items"][49]["id"].as_str().unwrap();
    // Generation does not expose row IDs, but has exactly the same boundary.
    assert_eq!(
        pages[0].0["items"][49]["voice_key"],
        pages[1].0["items"][49]["voice_key"]
    );
    for (i, endpoint) in [&admin, &generation].into_iter().enumerate() {
        let (s, next, _) = f
            .call(
                "GET",
                &format!("{endpoint}&cursor={anchor}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(next, pages[i].1);
        // Tokens are scoped to endpoint and filters; callers restart a changed search.
        for cursor in [pages[1 - i].0["next_cursor"].as_str().unwrap(), "malformed"] {
            let (s, _, _) = f
                .call(
                    "GET",
                    &format!("{endpoint}&cursor={cursor}"),
                    &c,
                    &t,
                    None,
                    Value::Null,
                )
                .await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        }
        let cursor = pages[i].0["next_cursor"].as_str().unwrap();
        let changed = endpoint.replace("language=en", "language=zh");
        let (s, _, _) = f
            .call(
                "GET",
                &format!("{changed}&cursor={cursor}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (s, _, _) = f
        .call(
            "DELETE",
            &format!("/admin/tts/voices/{anchor}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    for (i, endpoint) in [&admin, &generation].into_iter().enumerate() {
        let cursor = pages[i].0["next_cursor"].as_str().unwrap();
        let (s, next, _) = f
            .call(
                "GET",
                &format!("{endpoint}&cursor={cursor}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(next["items"], pages[i].1["items"]);
        assert_eq!(next["next_cursor"], pages[i].1["next_cursor"]);
        // Facets describe the current scope rather than the cursor's old
        // snapshot: deleting its anchor reduces the matching language count.
        assert_eq!(
            next["facets"]["languages"][0]["count"].as_u64().unwrap() + 1,
            pages[i].1["facets"]["languages"][0]["count"]
                .as_u64()
                .unwrap()
        );
        let (s, stale, _) = f
            .call(
                "GET",
                &format!("{endpoint}&cursor={anchor}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(stale["error"]["code"], "VALIDATION_FAILED");
        assert!(stale["error"]["message"]
            .as_str()
            .unwrap()
            .contains("不带游标"));
        let (s, restarted, _) = f.call("GET", endpoint, &c, &t, None, Value::Null).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(restarted["items"].as_array().unwrap().len(), 50);
        assert!(restarted["next_cursor"].is_string());
    }
}
#[tokio::test]
async fn effective_voice_precedence_filters_boundary_fallback_and_delete() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (pid, mid) = provider(&f, &c, &t).await;
    let endpoint = format!("/admin/tts/models/{mid}/voices");
    let generic = add(&f, &c, &t, &pid, "shared", None, "仅通用搜索词").await;
    let specific = add(&f, &c, &t, &pid, "shared", Some("fake-fast"), "模型赢家").await;
    sqlx::query("UPDATE tts_models SET enabled=1,default_voice_key='shared' WHERE id=?")
        .bind(&mid)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_voices SET language=CASE WHEN model_key='' THEN 'en' ELSE 'zh' END WHERE voice_key='shared'").execute(&f.pool).await.unwrap();
    let (_, v, _) = f
        .call(
            "GET",
            &format!("{endpoint}?q=shared"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["display_name"], "模型赢家");
    for query in [
        "q=%E4%BB%85%E9%80%9A%E7%94%A8%E6%90%9C%E7%B4%A2%E8%AF%8D",
        "language=en",
    ] {
        let (_, v, _) = f
            .call(
                "GET",
                &format!("{endpoint}?{query}"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(v["items"], json!([]));
    }
    // Physical rows straddle deterministic cursor positions; loser must disappear before LIMIT.
    sqlx::query("UPDATE tts_voices SET id='00000000-0000-4000-8000-000000000001' WHERE id=?")
        .bind(&generic)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_voices SET id='ffffffff-ffff-4fff-8fff-ffffffffffff' WHERE id=?")
        .bind(&specific)
        .execute(&f.pool)
        .await
        .unwrap();
    for i in 0..52 {
        add(
            &f,
            &c,
            &t,
            &pid,
            &format!("boundary-{i}"),
            None,
            "合成边界声音",
        )
        .await;
    }
    let (_, first, _) = f.call("GET", &endpoint, &c, &t, None, Value::Null).await;
    assert_eq!(first["items"].as_array().unwrap().len(), 50);
    let cursor = first["next_cursor"].as_str().unwrap();
    let (_, last, _) = f
        .call(
            "GET",
            &format!("{endpoint}?cursor={cursor}"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(last["items"].as_array().unwrap().len(), 5);
    assert!(last["next_cursor"].is_null());
    let shared = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(last["items"].as_array().unwrap())
        .filter(|v| v["voice_key"] == "shared")
        .collect::<Vec<_>>();
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0]["display_name"], "模型赢家");
    let (_, inventory, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{pid}/voices?q=shared"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(inventory["items"].as_array().unwrap().len(), 2);
    sqlx::query("UPDATE tts_voices SET present=0 WHERE model_key='fake-fast'")
        .execute(&f.pool)
        .await
        .unwrap();
    let (_, v, _) = f
        .call(
            "GET",
            &format!("{endpoint}?q=shared&language=en"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(v["items"][0]["display_name"], "仅通用搜索词");
    sqlx::query("UPDATE tts_voices SET present=1 WHERE model_key='fake-fast'")
        .execute(&f.pool)
        .await
        .unwrap();
    let (s, _, _) = f
        .call(
            "DELETE",
            "/admin/tts/voices/00000000-0000-4000-8000-000000000001",
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT default_voice_key FROM tts_models WHERE id=?")
            .bind(&mid)
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        "shared"
    );
    add(&f, &c, &t, &pid, "shared", None, "恢复通用").await;
    let (s, _, _) = f
        .call(
            "DELETE",
            "/admin/tts/voices/ffffffff-ffff-4fff-8fff-ffffffffffff",
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT default_voice_key FROM tts_models WHERE id=?")
            .bind(&mid)
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        "shared"
    );
    let id: String = sqlx::query_scalar("SELECT id FROM tts_voices WHERE voice_key='shared'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    f.call(
        "DELETE",
        &format!("/admin/tts/voices/{id}"),
        &c,
        &t,
        None,
        Value::Null,
    )
    .await;
    assert!(sqlx::query_scalar::<_, Option<String>>(
        "SELECT default_voice_key FROM tts_models WHERE id=?"
    )
    .bind(&mid)
    .fetch_one(&f.pool)
    .await
    .unwrap()
    .is_none());
}
#[tokio::test]
async fn omitted_model_defaults_survive_and_assigned_fields_report_errors() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (_, mid) = provider(&f, &c, &t).await;
    let path = format!("/admin/tts/models/{mid}");
    sqlx::query("UPDATE tts_models SET default_voice_key='retired-key',default_options_json='{\"legacy\":7,\"speed\":99}' WHERE id=?").bind(&mid).execute(&f.pool).await.unwrap();
    for body in [
        json!({"enabled":false}),
        json!({"display_name":"重命名"}),
        json!({"sort_order":4}),
    ] {
        let (s, b, _) = f.call("PATCH", &path, &c, &t, None, body).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert_eq!(b["default_voice_key"], "retired-key");
        assert_eq!(b["default_options"], json!({"legacy":7,"speed":99}));
    }
    for (body, key) in [
        (json!({"display_name":""}), "display_name"),
        (json!({"default_options":{"speed":1.03}}), "speed"),
    ] {
        let (s, b, _) = f.call("PATCH", &path, &c, &t, None, body).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(b["error"]["field_errors"][0]["key"], key);
        assert!(b["error"]["field_errors"][0]["message"].as_str().is_some());
    }
    let (s, _, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            None,
            json!({"default_voice_key":"retired-key"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, b, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            None,
            json!({"default_options":{"speed":1.25},"default_voice_key":null}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["default_options"], json!({"speed":1.25}));
    assert!(b["default_voice_key"].is_null());
}
#[tokio::test]
async fn manual_voice_model_key_omission_and_null_contract() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (pid, _) = provider(&f, &c, &t).await;
    let path = format!("/admin/tts/providers/{pid}/voices");
    let (s, _, _) = f
        .call(
            "POST",
            &path,
            &c,
            &t,
            None,
            json!({"voice_key":"invalid-null","display_name":"测试","model_key":null}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, b, _) = f
        .call(
            "POST",
            &path,
            &c,
            &t,
            None,
            json!({"voice_key":"omitted","display_name":"测试"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(b["model_key"], "");
}
