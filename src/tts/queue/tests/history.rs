use super::fixes::Http;
use super::*;

#[tokio::test]
async fn supported_rendition_delete_invalidates_history_without_changing_job() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("真实合成后删除音频").await;
    f.run(&id).await;
    let (_, before) = h
        .call("GET", "/jobs/history?status=completed", None, Value::Null)
        .await;
    let row = &before["items"][0];
    assert_eq!(row["id"], id);
    let rendition = row["result_rendition_id"].as_str().unwrap();
    let (_, filters) = h.call("GET", "/jobs/filters", None, Value::Null).await;
    let (status, result) = h
        .call("DELETE", &format!("/audio/{rendition}"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{result}");
    let (_, after) = h
        .call("GET", "/jobs/history?status=completed", None, Value::Null)
        .await;
    assert_ne!(before["history_version"], after["history_version"]);
    assert_eq!(after["items"][0]["id"], id);
    assert!(after["items"][0]["result_rendition_id"].is_null());
    assert!(after["items"][0]["duration_ms"].is_null());
    let (_, new_filters) = h.call("GET", "/jobs/filters", None, Value::Null).await;
    assert_eq!(new_filters["history_version"], after["history_version"]);
    assert_eq!(new_filters["counts"], filters["counts"]);
}

#[tokio::test]
async fn history_owner_cursor_ties_filters_current_navigation_and_retention() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let now = crate::auth::now_ms();
    let mut ids = Vec::new();
    for _ in 0..23 {
        let id = f.add("分页合成").await;
        sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=?,preset_name='历史预设' WHERE id=?").bind(now-1000).bind(&id).execute(&f.w.pool).await.unwrap();
        ids.push(id);
    }
    ids.sort_by(|a, b| b.cmp(a));
    let (status, first) = h
        .call(
            "GET",
            "/jobs/history?status=completed&limit=20",
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["items"].as_array().unwrap().len(), 20);
    assert_eq!(first["items"][0]["id"], ids[0]);
    let cursor: Value = serde_json::from_str(first["next_cursor"].as_str().unwrap()).unwrap();
    assert_eq!(cursor["id"], ids[19]);
    // URL encoding provided by url::Url, as in the browser API client.
    let mut url =
        reqwest::Url::parse("http://test/jobs/history?status=completed&limit=20").unwrap();
    url.query_pairs_mut()
        .append_pair("cursor", first["next_cursor"].as_str().unwrap());
    let endpoint = format!("{}?{}", url.path(), url.query().unwrap());
    let (status, next) = h.call("GET", &endpoint, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{next}");
    assert_eq!(next["items"].as_array().unwrap().len(), 3);
    assert!(next["next_cursor"].is_null());
    let combined: Vec<_> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(next["items"].as_array().unwrap())
        .map(|j| j["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(combined, ids);
    let wrong = endpoint.replace("status=completed", "status=failed");
    assert_eq!(
        h.call("GET", &wrong, None, Value::Null).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (status, none) = h
        .call(
            "GET",
            "/jobs/history?status=completed&book_id=another-owner",
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(none["items"], json!([]));
    let other = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) SELECT ?,'other','other','其他用户',password_hash,'user',1,1 FROM users WHERE id=?").bind(&other).bind(&f.user).execute(&f.w.pool).await.unwrap();
    sqlx::query("UPDATE tts_jobs SET owner_id=? WHERE id=?")
        .bind(&other)
        .bind(&ids[0])
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (_, owned) = h
        .call(
            "GET",
            "/jobs/history?status=completed&limit=100",
            None,
            Value::Null,
        )
        .await;
    assert_eq!(owned["items"].as_array().unwrap().len(), 22);
    assert!(owned["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|j| j["id"] != ids[0]));
    let (_, counts) = h.call("GET", "/jobs/filters", None, Value::Null).await;
    assert_eq!(counts["counts"]["completed"], 22);
    let mut foreign_cursor: Value =
        serde_json::from_str(first["next_cursor"].as_str().unwrap()).unwrap();
    foreign_cursor["owner"] = json!(other);
    let mut foreign_url = reqwest::Url::parse("http://test/jobs/history?status=completed").unwrap();
    foreign_url
        .query_pairs_mut()
        .append_pair("cursor", &foreign_cursor.to_string());
    assert_eq!(
        h.call(
            "GET",
            &format!("{}?{}", foreign_url.path(), foreign_url.query().unwrap()),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    sqlx::query("UPDATE tts_jobs SET owner_id=? WHERE id=?")
        .bind(&f.user)
        .bind(&ids[0])
        .execute(&f.w.pool)
        .await
        .unwrap();
    let young = f.add("二十九天").await;
    let old = f.add("三十一天").await;
    let new_book = uuid::Uuid::new_v4().to_string();
    let new_chapter = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,?,'新书',1,1)",
    )
    .bind(&new_book)
    .bind(&f.user)
    .execute(&f.w.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,'新章',4,1,1)").bind(&new_chapter).bind(&new_book).execute(&f.w.pool).await.unwrap();
    let section: String = sqlx::query_scalar("SELECT section_id FROM tts_jobs WHERE id=?")
        .bind(&ids[0])
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE sections SET chapter_id=?,position=7 WHERE id=?")
        .bind(&new_chapter)
        .bind(section)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (_, job) = h
        .call("GET", &format!("/jobs/{}", ids[0]), None, Value::Null)
        .await;
    assert_eq!(job["book_id"], new_book);
    assert_eq!(job["chapter_id"], new_chapter);
    assert_eq!(job["section_position"], 7);
    assert_eq!(job["chapter_position"], 4);
    assert_eq!(job["preset_name"], "历史预设");
    for (id, days) in [(&young, 29), (&old, 31)] {
        sqlx::query("UPDATE tts_jobs SET status='failed',finished_at_ms=? WHERE id=?")
            .bind(now - days * 86_400_000)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    let (_, failed) = h
        .call("GET", "/jobs/history?status=failed", None, Value::Null)
        .await;
    assert_eq!(failed["items"].as_array().unwrap().len(), 1);
    assert_eq!(failed["items"][0]["id"], young);
    f.w.cleanup().await.unwrap();
    let remaining: Vec<String> = sqlx::query_scalar("SELECT id FROM tts_jobs WHERE id IN (?,?)")
        .bind(&young)
        .bind(&old)
        .fetch_all(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(remaining, vec![young]);
}

#[test]
fn unfiltered_terminal_batches_and_filtered_cross_chapter_batches_remain_atomic() {
    use super::super::history::{filter_queue, Scope};
    let view = json!({"active":[{"id":"a","book_id":"b","chapter_id":"c1","batch_id":"batch"},{"id":"b","book_id":"b","chapter_id":"c2","batch_id":"batch"},{"id":"single","book_id":"b","chapter_id":"c2","batch_id":null}],"recent":[{"id":"done"}],"batches":[{"id":"batch","total":2},{"id":"terminal","active_count":0}],"batch_history":[]});
    let mut unfiltered = view.clone();
    filter_queue(&mut unfiltered, &Scope::default());
    assert_eq!(unfiltered, view);
    let mut scoped = view.clone();
    filter_queue(
        &mut scoped,
        &Scope {
            book_id: Some("b".into()),
            chapter_id: Some("c1".into()),
        },
    );
    assert_eq!(scoped["active"].as_array().unwrap().len(), 2);
    assert_eq!(scoped["batches"], json!([{"id":"batch","total":2}]));
    assert_eq!(scoped["recent"], view["recent"]);
}

#[tokio::test]
async fn queue_query_rejections_use_the_declared_problem_envelope() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    for endpoint in [
        "/jobs/history",
        "/jobs/history?status=completed&limit=invalid",
        "/jobs/filters?unexpected=true",
        "/queue?unexpected=true",
    ] {
        let (status, body) = h.call("GET", endpoint, None, Value::Null).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{endpoint}: {body}");
        assert_eq!(body["error"]["code"], "INVALID_QUERY");
        assert!(body["error"]["message"].is_string());
    }
}

#[tokio::test]
async fn authentication_precedes_malformed_and_semantic_queue_queries() {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    let f = Fixture::new().await;
    let auth = crate::auth::AuthState::new(f.w.pool.clone(), "https://localhost").unwrap();
    let app = crate::http::router_with(crate::auth::routes(auth.clone()).merge(routes(
        LibraryState {
            auth,
            files: f.w.files.clone(),
        },
    )));
    for endpoint in [
        "/jobs/history",
        "/jobs/history?status=wrong",
        "/jobs/filters?unexpected=1",
        "/queue?unexpected=1",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1{endpoint}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{endpoint}");
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(body["error"]["code"], "UNAUTHORIZED");
    }
    let mut h = Http::new(&f).await;
    sqlx::query("UPDATE users SET must_change_password=1 WHERE id=?")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    for endpoint in [
        "/jobs/history",
        "/jobs/history?status=wrong",
        "/jobs/filters?unexpected=1",
        "/queue?unexpected=1",
    ] {
        let (status, body) = h.call("GET", endpoint, None, Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{endpoint}: {body}");
        assert_eq!(body["error"]["code"], "PASSWORD_CHANGE_REQUIRED");
    }
}

#[tokio::test]
async fn units_http_order_fences_same_membership_lost_updates() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let a = f.add("甲").await;
    let b = f.add("乙").await;
    let c = f.add("丙").await;
    let (_, initial) = h.call("GET", "/queue", None, Value::Null).await;
    let version = initial["order_version"].clone();
    let (status, accepted) = h
        .call(
            "PUT",
            "/queue/order",
            None,
            json!({"scope":"units","expected_order":version,"job_ids":[b,a,c]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let (status, stale) = h
        .call(
            "PUT",
            "/queue/order",
            None,
            json!({"scope":"units","expected_order":version,"job_ids":[c,a,b]}),
        )
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{stale}");
    assert_eq!(stale["error"]["code"], "VERSION_MISMATCH");
    let (_, current) = h.call("GET", "/queue", None, Value::Null).await;
    assert_eq!(current["order_version"], accepted["order_version"]);
    assert_eq!(current["active"], accepted["active"]);
}

#[tokio::test]
async fn retention_preserves_active_and_recently_settled_batches_but_not_demo_jobs() {
    let f = Fixture::new().await;
    let now = crate::auth::now_ms();
    let old_active = f.add("活动批次旧成员").await;
    let live = f.add("活动成员").await;
    let old_settled = f.add("结束批次旧成员").await;
    let recent = f.add("二十九天结束成员").await;
    let demo = f.add("独立试听").await;
    let book: String = sqlx::query_scalar("SELECT book_id FROM chapters WHERE id=?")
        .bind(&f.chapter)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    for batch in ["active-retention", "settled-retention"] {
        sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES(?,?,?,'保留验证',1)").bind(batch).bind(&f.user).bind(&book).execute(&f.w.pool).await.unwrap();
    }
    for (batch, ids) in [
        ("active-retention", vec![&old_active, &live]),
        ("settled-retention", vec![&old_settled, &recent]),
    ] {
        for (i, id) in ids.iter().enumerate() {
            sqlx::query("UPDATE tts_jobs SET batch_id=?,batch_ordinal=? WHERE id=?")
                .bind(batch)
                .bind(i as i64)
                .bind(id)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
    }
    for (id, days) in [(&old_active, 31), (&old_settled, 31), (&recent, 29)] {
        sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=? WHERE id=?")
            .bind(now - days * 86_400_000)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE tts_jobs SET kind='demo',book_id=NULL,section_id=NULL,section_revision_id=NULL,status='completed',finished_at_ms=? WHERE id=?").bind(now-8*86_400_000).bind(&demo).execute(&f.w.pool).await.unwrap();
    f.w.cleanup().await.unwrap();
    for id in [&old_active, &live, &old_settled, &recent] {
        assert!(
            sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM tts_jobs WHERE id=?)")
                .bind(id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap()
        );
    }
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM tts_jobs WHERE id=?)")
            .bind(&demo)
            .fetch_one(&f.w.pool)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=? WHERE id IN (?,?)")
        .bind(now - 31 * 86_400_000)
        .bind(&live)
        .bind(&recent)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.cleanup().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM tts_batches WHERE id IN ('active-retention','settled-retention')"
        )
        .fetch_one(&f.w.pool)
        .await
        .unwrap(),
        0
    );
}

#[tokio::test]
async fn history_pages_share_cutoff_scope_and_directory_version() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let old = f.add("过期行").await;
    let fresh = f.add("当前行").await;
    let now = crate::auth::now_ms();
    for (id, days) in [(&old, 31), (&fresh, 2)] {
        sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=? WHERE id=?")
            .bind(now - days * 86_400_000)
            .bind(id)
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    let (_, before) = h.call("GET", "/jobs/filters", None, Value::Null).await;
    let endpoint = "/jobs/history?status=completed&limit=100".to_owned();
    let (status, rows) = h.call("GET", &endpoint, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    assert_eq!(rows["items"].as_array().unwrap().len(), 1);
    assert_eq!(rows["items"][0]["id"], fresh);
    sqlx::query("UPDATE sections SET title='已改名的节' WHERE id=(SELECT section_id FROM tts_jobs WHERE id=?)").bind(&fresh).execute(&f.w.pool).await.unwrap();
    let (_, after) = h.call("GET", "/jobs/filters", None, Value::Null).await;
    assert_ne!(before["history_version"], after["history_version"]);
    let (_, updated) = h.call("GET", &endpoint, None, Value::Null).await;
    assert_eq!(updated["items"][0]["section_title"], "已改名的节");
    let (status, missing) = h
        .call(
            "PUT",
            "/queue/order",
            None,
            json!({"scope":"units","job_ids":[]}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{missing}");
}

#[tokio::test]
async fn populated_0013_upgrade_preserves_jobs_and_invalidates_metadata_on_move_retry_and_trash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic-0013.sqlite");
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
                .filter(|m| m.version <= 13)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prefix.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms) VALUES('u','synthetic','synthetic','合成账号','unused','admin',1,1)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('b','u','合成升级书',1,1)").execute(&pool).await.unwrap();
    for (id, pos) in [("a", 0), ("z", 1)] {
        sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,'b',?,?,1,1)").bind(id).bind(id).bind(pos).execute(&pool).await.unwrap();
    }
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES('s','a',0,'合成节','r',1,1)").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES('r','s',1,'合成内容',4,?,'paste','u',1)").bind("0".repeat(64)).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('p','fake','合成来源','internal:',1,100,60,1,1)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,preset_name,finished_at_ms,created_at_ms,updated_at_ms) VALUES('j','u','section','b','s','r','p','fake-fast','fake-low','{}','failed',0,'历史预设',1000,1,1000)").execute(&pool).await.unwrap();
    let before: Vec<(String, String, String, String, i64)> =
        sqlx::query_as("SELECT id,status,preset_name,options_json,finished_at_ms FROM tts_jobs")
            .fetch_all(&pool)
            .await
            .unwrap();
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    let after: Vec<(String, String, String, String, i64)> =
        sqlx::query_as("SELECT id,status,preset_name,options_json,finished_at_ms FROM tts_jobs")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(after, before);
    let version = || {
        sqlx::query_scalar::<_, i64>(
            "SELECT version FROM queue_history_versions WHERE owner_id='u'",
        )
    };
    assert_eq!(version().fetch_one(&pool).await.unwrap(), 0);
    sqlx::query("UPDATE sections SET chapter_id='z' WHERE id='s'")
        .execute(&pool)
        .await
        .unwrap();
    let moved = version().fetch_one(&pool).await.unwrap();
    assert!(moved > 0);
    sqlx::query("UPDATE tts_jobs SET status='queued',finished_at_ms=NULL WHERE id='j'")
        .execute(&pool)
        .await
        .unwrap();
    let retried = version().fetch_one(&pool).await.unwrap();
    assert!(retried > moved);
    sqlx::query("UPDATE tts_jobs SET status='running',chunks_done=1 WHERE id='j'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(version().fetch_one(&pool).await.unwrap(), retried);
    sqlx::query("UPDATE tts_jobs SET status='completed',finished_at_ms=2000 WHERE id='j'")
        .execute(&pool)
        .await
        .unwrap();
    let completed = version().fetch_one(&pool).await.unwrap();
    assert!(completed > retried);
    sqlx::query("UPDATE books SET trashed_at_ms=3000 WHERE id='b'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(version().fetch_one(&pool).await.unwrap() > completed);
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await
        .unwrap()
        .is_empty());
}
