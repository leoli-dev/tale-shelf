use super::*;
use crate::baseline_tests::queue_contracts::call;
const BASE: &str = "/admin/alignment/failures";
const INBOX: &str = "/me/notifications";

async fn failed(a: &AudioFixture) -> String {
    let id = a.audio(&a.r, 99).await;
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='raw-secret' WHERE rendition_id=?").bind(&id).execute(&a.f.pool).await.unwrap();
    sqlx::query("UPDATE audio_renditions SET reference_voice_name='private-secret',voice_display_name='private-secret' WHERE id=?").bind(&id).execute(&a.f.pool).await.unwrap();
    id
}
async fn get(a: &AudioFixture, id: &str) -> Value {
    let (status, v) = a
        .call("GET", &format!("{BASE}/{id}/remove-preview"), Value::Null)
        .await;
    assert_eq!(status, 200, "{v}");
    for secret in ["secret", "合成正文", ".mp3"] {
        assert!(!v.to_string().contains(secret));
    }
    v
}
fn request(id: &str, v: &Value) -> Value {
    json!({"preview_token":v["preview_token"],"reason":"audio_incomplete","confirm_id":&id[..8]})
}
async fn send(a: &AudioFixture, id: &str, body: &Value, key: &str) -> (StatusCode, Value) {
    call(
        &a.f,
        &a.c,
        &a.t,
        "POST",
        &format!("{BASE}/{id}/remove"),
        Some(key),
        body.clone(),
    )
    .await
}
pub(super) async fn contract(
    a: &AudioFixture,
    fixtures: &mut serde_json::Map<String, Value>,
    wires: &mut Vec<Value>,
) {
    let id = failed(a).await;
    let v = get(a, &id).await;
    let body = request(&id, &v);
    fixtures.insert("RemovalPreview".into(), v.clone());
    fixtures.insert("RemovalRequest".into(), body.clone());
    wires.push(json!({"path":"/admin/alignment/failures/{id}/remove-preview","method":"get","status":200,"response":v}));
    let (s, r) = send(a, &id, &body, "contract").await;
    assert_eq!(s, 200, "{r}");
    fixtures.insert("RemovalResult".into(), r.clone());
    wires.push(json!({"path":"/admin/alignment/failures/{id}/remove","method":"post","status":200,"key":"contract","request":body,"response":r}));
    let (s, list) = a.call("GET", INBOX, Value::Null).await;
    assert_eq!(s, 200);
    let item = &list["items"][0];
    fixtures.insert("Notifications".into(), list.clone());
    fixtures.insert("RemovalNotification".into(), item.clone());
    wires.push(json!({"path":INBOX,"method":"get","status":200,"response":list}));
    let (s, r) = a
        .call(
            "POST",
            &format!("{INBOX}/{}/read", item["id"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(s, 204);
    wires.push(
        json!({"path":"/me/notifications/{id}/read","method":"post","status":204,"response":r}),
    );
}

async fn counts(a: &AudioFixture) -> (i64, i64, i64, i64, i64) {
    sqlx::query_as("SELECT (SELECT count(*) FROM audio_renditions),(SELECT count(*) FROM alignment_removals),(SELECT count(*) FROM notifications),(SELECT count(*) FROM removal_receipts),(SELECT count(*) FROM file_deletions)").fetch_one(&a.f.pool).await.unwrap()
}

#[tokio::test]
async fn removal_legacy_voice_privacy_without_media() {
    let a = AudioFixture::new().await;
    let hidden = "参考声音";
    for (index, (provider, key, name, expected)) in [
        ("voicestudio", "profile-77", " \tTs_ReF_secret1 ", hidden),
        (
            "minimax",
            "\u{3000}TS_REF_secret2\n",
            "alias-secret",
            hidden,
        ),
        ("minimax", "ts_ref_secret3", "ts_ref_secret3", hidden),
        (
            "voicestudio",
            "tsXref_public",
            " ts_refXpublic ",
            " ts_refXpublic ",
        ),
        ("minimax", "public", "普通声音", "普通声音"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = failed(&a).await;
        sqlx::query(
            "UPDATE audio_renditions SET provider_kind=?,voice_key=?,voice_display_name=?,
            reference_voice_id=NULL,reference_voice_name=NULL WHERE id=?",
        )
        .bind(provider)
        .bind(key)
        .bind(name)
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
        std::fs::remove_file(a.f.files.resolve(&format!("audio/{id}.mp3")).unwrap()).unwrap();
        let (status, details) = a.call("GET", BASE, Value::Null).await;
        assert_eq!(status, 200);
        assert_eq!(details["items"][0]["rendition_id"], id);
        assert_eq!(details["items"][0]["voice_display_name"], expected);
        let preview = get(&a, &id).await;
        assert_eq!(preview["target"]["voice_display_name"], expected);
        let mut body = request(&id, &preview);
        body["reason"] = json!("audio_missing");
        let result = send(&a, &id, &body, &id).await;
        assert_eq!(result.0, 200);
        assert_eq!(result, send(&a, &id, &body, &id).await);
        let n = index as i64 + 1;
        assert_eq!(counts(&a).await, (0, n, n, n, 4 * n));
        let (event, stored): (String, String) = sqlx::query_as(
            "SELECT n.id,n.voice_display_name FROM notifications n JOIN alignment_removals r
             ON r.id=n.id WHERE r.rendition_id=? AND n.owner_id=?",
        )
        .bind(&id)
        .bind(&a.u)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
        assert_eq!(stored, expected);
        let (status, inbox) = a.call("GET", INBOX, Value::Null).await;
        assert_eq!(status, 200);
        assert_eq!(inbox["unread_count"], n);
        let item = inbox["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == event)
            .unwrap();
        assert_eq!(item["voice_display_name"], expected);
        for response in [details, preview, result.1, inbox] {
            assert!(!response.to_string().contains("secret"));
        }
    }
}

#[tokio::test]
async fn removal_voice_mapping_and_reference_still_hide_ordinary_aliases() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    assert_eq!(
        get(&a, &id).await["target"]["voice_display_name"],
        "参考声音"
    );
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,file_path,byte_size,file_sha256,duration_ms,created_at_ms,updated_at_ms)
        VALUES('ref',?,'synthetic','synthetic.wav',1,hex(zeroblob(32)),3000,1,1)")
        .bind(&a.u).execute(&a.f.pool).await.unwrap();
    sqlx::query("UPDATE audio_renditions SET reference_voice_name=NULL,reference_voice_id='ref'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        get(&a, &id).await["target"]["voice_display_name"],
        "参考声音"
    );
    sqlx::raw_sql("UPDATE audio_renditions SET reference_voice_id=NULL,provider_id=(SELECT id FROM tts_providers LIMIT 1),voice_key='profile-77';
        INSERT INTO tts_private_voice_ids SELECT provider_id,voice_key FROM audio_renditions")
        .execute(&a.f.pool).await.unwrap();
    assert_eq!(
        get(&a, &id).await["target"]["voice_display_name"],
        "参考声音"
    );
}

#[tokio::test]
async fn removal_atomic_faults_concurrent_replay_and_cleanup() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    let path = format!("audio/{id}.mp3");
    let files = &a.f.files;
    for suffix in [
        ".timings.json",
        ".srt",
        ".vtt",
        ".alignment-txn/journal.json",
    ] {
        files
            .write_atomic(&format!("{path}{suffix}"), b"broken")
            .unwrap();
    }
    let v = get(&a, &id).await;
    assert!(v["fallback_id"].is_null());
    let req = request(&id, &v);
    assert_eq!(counts(&a).await, (1, 0, 0, 0, 0));
    for (index, op) in [
        "INSERT ON notifications",
        "INSERT ON alignment_removals",
        "DELETE ON audio_renditions",
        "INSERT ON removal_receipts",
    ]
    .iter()
    .enumerate()
    {
        sqlx::query(&format!(
            "CREATE TRIGGER fault_{index} BEFORE {op} BEGIN SELECT raise(ABORT,'fault'); END"
        ))
        .execute(&a.f.pool)
        .await
        .unwrap();
        assert_eq!(send(&a, &id, &req, "one").await.0, 500);
        assert_eq!(counts(&a).await, (1, 0, 0, 0, 0));
        sqlx::query(&format!("DROP TRIGGER fault_{index}"))
            .execute(&a.f.pool)
            .await
            .unwrap();
    }
    let (x, y) = tokio::join!(send(&a, &id, &req, "one"), send(&a, &id, &req, "one"));
    assert_eq!(x.0, 200, "{x:?}");
    assert_eq!(x, y);
    assert_eq!(counts(&a).await, (0, 1, 1, 1, 4));
    let mut changed = req.clone();
    changed["reason"] = json!("audio_missing");
    assert_eq!(send(&a, &id, &changed, "one").await.0, 409);
    assert_eq!(send(&a, "another-id", &req, "one").await.0, 409);
    let report = files
        .drain_with_sync(&a.f.pool, |_| Err(std::io::Error::other("synthetic")))
        .await
        .unwrap();
    assert_eq!(report.failed, 4);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM file_deletions WHERE removal_id IS NOT NULL AND attempts=1 AND retry_at_ms>queued_at_ms").fetch_one(&a.f.pool).await.unwrap(),4);
    let restarted = Files::open(&a.f._dir.path().join("media")).unwrap();
    restarted.drain_deletions(&a.f.pool).await.unwrap();
    assert_eq!(counts(&a).await.4, 4);
    sqlx::query("UPDATE file_deletions SET retry_at_ms=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    restarted.drain_deletions(&a.f.pool).await.unwrap();
    assert_eq!(counts(&a).await, (0, 1, 1, 1, 0));
    for suffix in ["", ".timings.json", ".srt", ".vtt", ".alignment-txn"] {
        assert!(!files.resolve(&format!("{path}{suffix}")).unwrap().exists());
    }
}

#[tokio::test]
async fn removal_twelve_selected_history_and_words() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    let w = worker(&a);
    let mut ready = Vec::new();
    for _ in 0..11 {
        ready.push(a.audio(&a.r, 2).await);
        w.execute(&w.claim().await.unwrap().unwrap(), &engine())
            .await
            .unwrap();
    }
    ready.sort();
    a.selected(json!(id)).await;
    let v = get(&a, &id).await;
    assert_eq!(v["fallback_id"], ready[10]);
    let req = request(&id, &v);
    a.selected(json!(ready[0])).await;
    assert_eq!(send(&a, &id, &req, "twelve").await.0, 409);
    a.selected(json!(id)).await;
    sqlx::query("INSERT INTO playback_progress(user_id,rendition_id,position_ms,duration_ms,client_ts_ms,updated_at_ms)VALUES(?,?,1,1000,1,1)").bind(&a.u).bind(&id).execute(&a.f.pool).await.unwrap();
    assert_eq!(send(&a, &id, &req, "twelve").await.0, 200);
    let list = a.list().await;
    assert_eq!(list["effective_rendition_id"], ready[10]);
    assert!(list["selected_rendition_id"].is_null());
    let stats = a
        .call("GET", "/admin/alignment/backfill", Value::Null)
        .await
        .1;
    assert_eq!(stats["total"], 11);
    assert_eq!(stats["word_complete"], 11);
    let state:(i64,i64,String)=sqlx::query_as("SELECT (SELECT count(*) FROM playback_progress),(SELECT count(*) FROM rendition_alignments WHERE generation=1),text FROM section_revisions").fetch_one(&a.f.pool).await.unwrap();
    assert_eq!(state, (0, 11, "合成正文".into()));
    sqlx::query("UPDATE rendition_alignments SET status='failed'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call(
            "GET",
            &format!("{BASE}/{}/remove-preview", ready[0]),
            Value::Null
        )
        .await
        .0,
        409
    );
    a.edit().await;
    let historic = failed(&a).await;
    a.selected(json!(ready[0])).await;
    let v = get(&a, &historic).await;
    assert_eq!(v["fallback_id"], ready[0]);
    assert_eq!(
        send(&a, &historic, &request(&historic, &v), "history")
            .await
            .0,
        200
    );
    assert_eq!(a.list().await["effective_rendition_id"], ready[0]);
}

#[tokio::test]
async fn removal_fences_repairs_jobs_publication_and_queue() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    let req = request(&id, &get(&a, &id).await);
    let copy = a.audio(&a.r, 125).await;
    sqlx::query("UPDATE audio_renditions SET repair_of=?,repair_root=? WHERE id=?")
        .bind(&id)
        .bind(&id)
        .bind(&copy)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(send(&a, &id, &req, "copy").await.0, 409);
    let v = get(&a, &id).await;
    assert_eq!(v["repair_count"], 1);
    assert!(v["fallback_id"].is_null());
    let req = request(&id, &v);
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,check_source)
 SELECT 'check',created_by,'section',book_id,section_id,section_revision_id,model_key,voice_key,'{}','queued',1,1,1,id FROM audio_renditions WHERE id=?").bind(&copy).execute(&a.f.pool).await.unwrap();
    for state in ["queued", "running", "paused", "retry_wait"] {
        sqlx::query("UPDATE tts_jobs SET status=?")
            .bind(state)
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(send(&a, &id, &req, "copy").await.0, 409);
    }
    sqlx::query("UPDATE tts_jobs SET status='completed',result_rendition_id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    for edit in [
        "UPDATE books SET trashed_at_ms=1",
        "UPDATE rendition_alignments SET generation=generation+1",
        "UPDATE rendition_alignments SET last_error='stt offline'",
        "UPDATE rendition_alignments SET status='done'",
    ] {
        let req = request(&id, &get(&a, &id).await);
        sqlx::query(edit).execute(&a.f.pool).await.unwrap();
        assert_eq!(send(&a, &id, &req, "copy").await.0, 409);
    }
    sqlx::raw_sql(
        "UPDATE books SET trashed_at_ms=NULL; UPDATE rendition_alignments SET status='failed'",
    )
    .execute(&a.f.pool)
    .await
    .unwrap();
    let req = request(&id, &get(&a, &id).await);
    a.f.files
        .write_atomic(&format!("audio/{id}.mp3"), &[1; 250])
        .unwrap();
    assert_eq!(send(&a, &id, &req, "copy").await.0, 409);
    let version = || {
        sqlx::query_scalar::<_, i64>("SELECT version FROM queue_history_versions")
            .fetch_one(&a.f.pool)
    };
    let before = version().await.unwrap();
    let req = request(&id, &get(&a, &id).await);
    assert_eq!(send(&a, &id, &req, "copy").await.0, 200);
    assert!(version().await.unwrap() > before);
    let list = a.list().await;
    assert!(list["effective_rendition_id"].is_null());
    assert_eq!(list["items"][0]["id"], copy);
}

#[tokio::test]
async fn removal_two_admins_permission_and_owner_inbox() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    let route = format!("{BASE}/{id}/remove");
    let req = request(&id, &get(&a, &id).await);
    let mut forged = req.clone();
    forged["recipient"] = json!("other");
    assert!(!send(&a, &id, &forged, "key").await.0.is_success());
    forged = req.clone();
    forged["preview_token"] = json!("1.forged");
    assert_eq!(send(&a, &id, &forged, "key").await.0, 409);
    assert_eq!(a.call("POST", &route, req.clone()).await.0, 422);
    for (token, origin, key) in [
        ("bad", "https://localhost", false),
        (&a.t, "https://invalid.example", false),
        (&a.t, "https://localhost", true),
    ] {
        let mut r = Request::post(format!("/api/v1{route}"))
            .header("origin", origin)
            .header("cookie", &a.c)
            .header("x-csrf-token", token)
            .header("content-type", "application/json")
            .header("idempotency-key", "key");
        if key {
            r = r.header("idempotency-key", "key");
        }
        let res =
            a.f.app
                .clone()
                .oneshot(r.body(Body::from(req.to_string())).unwrap())
                .await
                .unwrap();
        assert!(res.status().is_client_error());
        assert_eq!(res.headers()["cache-control"], "private, no-store");
    }
    a.call("POST","/admin/users",json!({"username":"partner","display_name":"第二管理员","role":"admin","password":"synthetic-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (login, c) = a.f.login("partner", "synthetic-password").await;
    let t = login["csrf_token"].as_str().unwrap();
    let second = |body| call(&a.f, &c, t, "POST", &route, Some("key"), body);
    assert_eq!(second(req.clone()).await.0, 409);
    let v =
        a.f.call("GET", &format!("{route}-preview"), &c, t, None, Value::Null)
            .await
            .1;
    let other = request(&id, &v);
    sqlx::query("UPDATE users SET role='user' WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(second(other.clone()).await.0, 403);
    assert_eq!(counts(&a).await, (1, 0, 0, 0, 0));
    sqlx::query("UPDATE users SET role='admin' WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (one, two) = tokio::join!(send(&a, &id, &req, "key"), second(other));
    assert!(matches!(
        (one.0.as_u16(), two.0.as_u16()),
        (200, 404) | (404, 200)
    ));
    assert_eq!(counts(&a).await, (0, 1, 1, 1, 4));
    let (session, owner) = a.f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let inbox = || a.f.call("GET", INBOX, &owner, csrf, None, Value::Null);
    let list = inbox().await.1;
    assert_eq!(list["unread_count"], 1);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["section_id"], a.s);
    assert!(!list.to_string().contains("secret"));
    // A pre-fix notification can survive deletion of the only voice metadata.
    sqlx::query("UPDATE notifications SET voice_display_name=?")
        .bind("\t Ts_ReF_legacy-secret\u{3000}")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(inbox().await.1, list);
    let read = format!("{INBOX}/{}/read", list["items"][0]["id"].as_str().unwrap());
    assert_eq!(
        a.f.call("GET", INBOX, &c, t, None, Value::Null).await.1["items"],
        json!([])
    );
    assert_eq!(
        a.f.call("POST", &read, &c, t, None, Value::Null).await.0,
        404
    );
    sqlx::query("UPDATE books SET owner_id=(SELECT id FROM users WHERE username='partner')")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert!(inbox().await.1["items"][0]["section_id"].is_null());
    sqlx::query("DELETE FROM books")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(inbox().await.1["unread_count"], 1);
    assert_eq!(
        a.f.call("POST", &read, &owner, csrf, None, Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(inbox().await.1["unread_count"], 0);
}

#[tokio::test]
async fn removal_restore_preserves_inbox_without_transient_cleanup() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    assert_eq!(
        send(&a, &id, &request(&id, &get(&a, &id).await), "restore")
            .await
            .0,
        200
    );
    let root = a.f._dir.path().join("backups");
    std::fs::create_dir(&root).unwrap();
    sqlx::query("INSERT INTO backups(id,status,created_at_ms) VALUES(?,'queued',1)")
        .bind(uuid::Uuid::new_v4().to_string())
        .execute(&a.f.pool)
        .await
        .unwrap();
    crate::backup::tick(&a.f.pool, &a.f.files, &root)
        .await
        .unwrap();
    let name: String = sqlx::query_scalar("SELECT file_name FROM backups WHERE status='ready'")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let state = a.f._dir.path().join("restored");
    let media = a.f._dir.path().join("restored-media");
    std::fs::create_dir(&state).unwrap();
    std::fs::create_dir(&media).unwrap();
    crate::backup::restore(&root.join(name), &state, &media)
        .await
        .unwrap();
    let pool = db::open_checked(&state.join("app.sqlite")).await.unwrap();
    let state:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM notifications),(SELECT count(*) FROM removal_receipts),(SELECT count(*) FROM file_deletions)").fetch_one(&pool).await.unwrap();
    assert_eq!(state, (1, 1, 0));
}

#[tokio::test]
async fn removal_waiting_for_publisher_rechecks_success_and_owner() {
    let a = AudioFixture::new().await;
    let id = failed(&a).await;
    let req = request(&id, &get(&a, &id).await);
    // Hold the worker's media lease across admission. A request waiting for it
    // must not reserve the SQLite writer needed by the completing worker.
    let lease = a.f.files.deletion_guard().unwrap().unwrap();
    let post = send(&a, &id, &req, "publisher");
    tokio::pin!(post);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(40), &mut post)
            .await
            .is_err()
    );
    sqlx::query("UPDATE rendition_alignments SET status='done'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    drop(lease);
    assert_eq!(post.await.0, 409);
    assert_eq!(counts(&a).await, (1, 0, 0, 0, 0));

    sqlx::query("UPDATE rendition_alignments SET status='failed'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    a.call("POST","/admin/users",json!({"username":"reader","display_name":"书主","role":"user","password":"synthetic-password"})).await;
    sqlx::raw_sql("UPDATE users SET must_change_password=0 WHERE username='reader'; UPDATE books SET owner_id=(SELECT id FROM users WHERE username='reader')").execute(&a.f.pool).await.unwrap();
    assert_eq!(send(&a, &id, &req, "transfer").await.0, 409);
    assert_eq!(
        a.call("DELETE", &format!("/audio/{id}"), Value::Null)
            .await
            .0,
        404
    );
    let (login, c) = a.f.login("reader", "synthetic-password").await;
    let t = login["csrf_token"].as_str().unwrap();
    for target in [id.clone(), failed(&a).await] {
        let fresh = request(&target, &get(&a, &target).await);
        assert_eq!(
            call(
                &a.f,
                &c,
                t,
                "POST",
                &format!("{BASE}/{target}/remove"),
                Some("reader"),
                fresh.clone()
            )
            .await
            .0,
            403
        );
        assert_eq!(send(&a, &target, &fresh, &target).await.0, 200);
    }
    assert_eq!(a.call("GET", INBOX, Value::Null).await.1["unread_count"], 0);
    let first =
        a.f.call("GET", "/me/notifications?limit=1", &c, t, None, Value::Null)
            .await
            .1;
    assert_eq!(first["unread_count"], 2);
    let next = format!(
        "{INBOX}?limit=1&cursor={}",
        first["next_cursor"].as_str().unwrap()
    );
    assert_eq!(a.call("GET", &next, Value::Null).await.0, 422);
    let second = a.f.call("GET", &next, &c, t, None, Value::Null).await.1;
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    assert!(second["next_cursor"].is_null());
}
