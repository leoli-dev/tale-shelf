use super::*;
const GET: &str = "/site/appearance";
const PUT: &str = "/admin/settings/appearance";
const PREFS: &str = "/me/preferences";
const ONE: &str = "\"1\"";
fn orbit() -> Value {
    json!({"style":"orbit-glass"})
}
async fn settings(f: &Fixture) -> Vec<(String, String)> {
    sqlx::query_as("SELECT key,value_json FROM system_settings ORDER BY key")
        .fetch_all(&f.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn export_contract_fixtures() {
    let f = Fixture::new().await;
    let (s, c) = f.login("admin", PASSWORD).await;
    let before = settings(&f).await;
    let mut records = vec![];
    for (path, tag, expected) in [
        (GET, None, 200),
        (PREFS, None, 428),
        (PREFS, Some(ONE), 200),
        (PREFS, Some(ONE), 412),
        (GET, None, 200),
    ] {
        let mut req = Request::builder().uri(format!("/api/v1{path}"));
        let mut body = Value::Null;
        if path == PREFS {
            req = req
                .method("PATCH")
                .header("cookie", &c)
                .header("x-csrf-token", s["csrf_token"].as_str().unwrap())
                .header("origin", "https://localhost")
                .header("content-type", "application/json");
            body = json!({"style":"orbit-glass","reader_background":"green","reader_text":"slate"});
            if let Some(t) = tag {
                req = req.header("if-match", t);
            }
        }
        let resp = f
            .app
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), expected);
        let etag = resp
            .headers()
            .get("etag")
            .map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(resp.headers()["cache-control"], "private, no-store");
        let value: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 65536).await.unwrap()).unwrap();
        if records.is_empty() {
            assert_eq!(value, json!({"style":"reading-room","version":0}));
            assert_eq!(before, settings(&f).await);
        }
        records.push(json!({"method":if path==PREFS{"patch"}else{"get"},"path":path,"status":expected,"request":body,"ifMatch":tag,"response":value,"etag":etag}));
    }
    assert_eq!(
        records[4]["response"],
        json!({"style":"reading-room","version":0})
    );
    if let Ok(file) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let path = std::path::Path::new(&file).parent().unwrap();
        let dto = json!({"SiteAppearance":records[4]["response"]});
        std::fs::write(path.join("appearance-dto.json"), dto.to_string()).unwrap();
        std::fs::write(
            path.join("appearance-wire.json"),
            serde_json::to_vec(&records).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn strict_and_authorized() {
    let f = Fixture::new().await;
    let (s, c) = f.login("admin", PASSWORD).await;
    let token = s["csrf_token"].as_str().unwrap();
    let before = settings(&f).await;
    assert_eq!(f.call("PATCH", PREFS, "", "", None, orbit()).await.0, 401);
    for csrf in ["", "invalid"] {
        assert_eq!(f.call("PATCH", PREFS, &c, csrf, None, orbit()).await.0, 403);
    }
    for tag in ["1", "*", "W/\"1\"", "\"1\",\"1\"", "\"0\""] {
        assert_eq!(
            f.call("PATCH", PREFS, &c, token, Some(tag), orbit())
                .await
                .0,
            412
        );
    }
    for (raw, status) in [
        ("{", 400),
        ("null", 422),
        (r##"{"reader_background":"#fff"}"##, 422),
        (r#"{"reader_text":"var(--ink)"}"#, 422),
        (r#"{"reader_text":null}"#, 422),
        (r#"{"user_id":"other"}"#, 422),
        ("[\"orbit-glass\"]", 422),
        (r#"{"style":"orbit-glass","style":"orbit-glass"}"#, 422),
        (r#"{"style":{"orbit-glass":null}}"#, 422),
        (r#"{"style":"orbit-glass","css":"x"}"#, 422),
        (r#"{"style":"Orbit-Glass"}"#, 422),
        (&" ".repeat(66000), 413),
        ("repeat", 412),
        ("origin", 403),
        ("mime", 415),
    ] {
        let mut req = Request::builder()
            .method("PATCH")
            .uri(format!("/api/v1{PREFS}"))
            .header("cookie", &c)
            .header("x-csrf-token", token)
            .header("if-match", ONE)
            .header(
                "origin",
                if raw == "origin" {
                    "https://other.invalid"
                } else {
                    "https://localhost"
                },
            )
            .header(
                "content-type",
                if raw == "mime" {
                    "text/plain"
                } else {
                    "application/json"
                },
            );
        if raw == "repeat" {
            req = req.header("if-match", ONE);
        }
        let payload = if matches!(raw, "repeat" | "origin" | "mime") {
            orbit().to_string()
        } else {
            raw.to_string()
        };
        assert_eq!(
            f.app
                .clone()
                .oneshot(req.body(Body::from(payload)).unwrap())
                .await
                .unwrap()
                .status(),
            status,
            "{raw}"
        );
    }
    assert_eq!(
        f.call("PUT", PUT, &c, token, Some("\"0\""), orbit())
            .await
            .0,
        404
    );
    assert_eq!(settings(&f).await, before);
    for raw in [
        "null",
        r#"["orbit-glass",1]"#,
        r#"{"style":"orbit-glass","version":1,"version":1}"#,
        r#"{"style":"x","version":1}"#,
        r#"{"style":"reading-room","version":0}"#,
        r#"{"style":"reading-room","version":1.5}"#,
        r#"{"style":"reading-room","version":9007199254740992}"#,
    ] {
        sqlx::query("INSERT OR REPLACE INTO system_settings VALUES('site_appearance',?)")
            .bind(raw)
            .execute(&f.pool)
            .await
            .unwrap();
        let damaged = settings(&f).await;
        assert_eq!(
            f.call("GET", GET, "", "", None, Value::Null).await.1,
            json!({"style":"reading-room","version":0})
        );
        assert_eq!(
            f.call("GET", PREFS, &c, token, None, Value::Null).await.1["style"],
            "reading-room"
        );
        assert_eq!(settings(&f).await, damaged);
    }
}

#[tokio::test]
async fn serialized_writes_and_revocation() {
    let f = Fixture::new().await;
    let (s, c) = f.login("admin", PASSWORD).await;
    let token = s["csrf_token"].as_str().unwrap();
    let create =
        json!({"username":"second","display_name":"Second","role":"user","password":PASSWORD});
    assert_eq!(
        f.call("POST", "/admin/users", &c, token, None, create)
            .await
            .0,
        201
    );
    sqlx::query("UPDATE users SET must_change_password=0")
        .execute(&f.pool)
        .await
        .unwrap();
    let (n, d) = f.login("second", PASSWORD).await;
    let other = n["csrf_token"].as_str().unwrap();
    let legacy = json!({"style":"orbit-glass","version":9007199254740991_i64});
    sqlx::query("INSERT INTO system_settings VALUES ('site_appearance',?)")
        .bind(legacy.to_string())
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO user_preferences(user_id,prefs_json,version,updated_at_ms) SELECT id,?,1,1 FROM users WHERE username='second'").bind(json!({"font_size":25,"theme":"dark","line_height":2.1,"playback_rate":1.5,"reader_width":"wide","font_family":"sans"}).to_string()).execute(&f.pool).await.unwrap();
    let old = f.call("GET", PREFS, &d, other, None, Value::Null).await.1;
    assert_eq!(old["style"], "orbit-glass");
    let (a, b) = tokio::join!(
        f.call(
            "PATCH",
            PREFS,
            &d,
            other,
            Some(ONE),
            json!({"reader_text":"brown"})
        ),
        f.call(
            "PATCH",
            PREFS,
            &d,
            other,
            Some(ONE),
            json!({"reader_text":"ink"})
        )
    );
    let mut statuses = [a.0.as_u16(), b.0.as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 412]);
    let back = json!({"style":"reading-room"});
    let updated = f
        .call("PATCH", PREFS, &d, other, Some("\"2\""), back.clone())
        .await
        .1;
    assert_eq!(updated["style"], "reading-room");
    assert_eq!(updated["font_size"], 25);
    assert_eq!(updated["theme"], "dark");
    assert_eq!(updated["playback_rate"], 1.5);
    assert_ne!(updated["reader_text"], "theme");
    assert_eq!(
        f.call("GET", PREFS, &d, other, None, Value::Null).await.1,
        updated
    );
    assert_eq!(
        f.call("GET", GET, "", "", None, Value::Null).await.1,
        legacy
    );
    let admin = f.call("GET", PREFS, &c, token, None, Value::Null).await.1;
    assert_eq!(admin["style"], "orbit-glass");
    assert_eq!(admin["reader_text"], "theme");
    let mut tx = f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("UPDATE users SET active=0 WHERE username='second'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let write = f.call("PATCH", PREFS, &d, other, Some("\"3\""), back.clone());
    tokio::pin!(write);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut write)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assert_eq!(write.await.0, 401);
    assert_eq!(
        f.call("PATCH", PREFS, &d, other, None, back.clone())
            .await
            .0,
        401
    );
    assert_eq!(
        f.call("PATCH", PREFS, &c, token, Some(ONE), back).await.1["style"],
        "reading-room"
    );
}

#[tokio::test]
async fn failed_commit_preserves_preferences() {
    let f = Fixture::new().await;
    let (s, c) = f.login("admin", PASSWORD).await;
    let token = s["csrf_token"].as_str().unwrap();
    let before = settings(&f).await;
    // A deferred foreign key fails on COMMIT, after the upsert succeeds.
    sqlx::raw_sql("CREATE TABLE commit_probe(key TEXT REFERENCES system_settings(key) DEFERRABLE INITIALLY DEFERRED);
 CREATE TRIGGER reject_appearance AFTER INSERT ON user_preferences BEGIN INSERT INTO commit_probe VALUES ('absent'); END;").execute(&f.pool).await.unwrap();
    assert_eq!(
        f.call("PATCH", PREFS, &c, token, Some(ONE), orbit())
            .await
            .0,
        500
    );
    assert_eq!(settings(&f).await, before);
    assert_eq!(
        f.call("GET", PREFS, &c, token, None, Value::Null).await.1["style"],
        "reading-room"
    );
}

#[tokio::test]
async fn password_gate_and_expired_or_revoked_sessions_cannot_write() {
    let f = Fixture::new().await;
    let before = settings(&f).await;
    for (sql, status) in [
        ("UPDATE users SET must_change_password=1", 403),
        ("UPDATE auth_sessions SET revoked_at_ms=created_at_ms", 401),
        (
            "UPDATE auth_sessions SET created_at_ms=1,expires_at_ms=2",
            401,
        ),
        ("UPDATE users SET active=0", 401),
    ] {
        let (s, c) = f.login("admin", PASSWORD).await;
        let token = s["csrf_token"].as_str().unwrap();
        sqlx::query(sql).execute(&f.pool).await.unwrap();
        assert_eq!(
            f.call("PATCH", PREFS, &c, token, Some(ONE), orbit())
                .await
                .0,
            status,
            "{sql}"
        );
        assert_eq!(settings(&f).await, before);
        assert_eq!(f.call("GET", GET, "", "", None, Value::Null).await.0, 200);
        sqlx::query("UPDATE users SET must_change_password=0")
            .execute(&f.pool)
            .await
            .unwrap();
    }
}
