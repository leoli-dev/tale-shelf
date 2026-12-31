use crate::{auth, db, files::Files, http};
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tower::ServiceExt;
mod appearance;
mod backups;
mod demos;
mod factory;
mod queue_contracts;
mod reference_voices;
mod section_audio;
mod stt;
mod tts;
mod tts_contracts;
mod tts_revision;
mod voice_metadata;
mod voice_metadata_unknown;
const PASSWORD: &str = "synthetic-admin-password";
struct Fixture {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
    app: Router,
    files: std::sync::Arc<Files>,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        db::migrate(&path).await.unwrap();
        let pool = db::open_checked(&path).await.unwrap();
        auth::bootstrap_from_config(&pool, PASSWORD).await.unwrap();
        let state = auth::AuthState::new(pool.clone(), "https://localhost").unwrap();
        let files = std::sync::Arc::new(Files::open(&dir.path().join("media")).unwrap());
        Self {
            _dir: dir,
            pool,
            app: http::library_router(state, files.clone()),
            files,
        }
    }
    async fn call(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
        csrf: &str,
        etag: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value, String) {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("content-type", "application/json");
        if !cookie.is_empty() {
            request = request.header("cookie", cookie);
        }
        if !csrf.is_empty() {
            request = request.header("x-csrf-token", csrf);
        }
        if let Some(etag) = etag {
            request = request.header("if-match", etag);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let cookie = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap())
            .filter(|s| !s.ends_with('='))
            .collect::<Vec<_>>()
            .join("; ");
        let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, body, cookie)
    }
    async fn login(&self, username: &str, password: &str) -> (Value, String) {
        let (s, b, c) = self
            .call("GET", "/auth/session", "", "", None, Value::Null)
            .await;
        assert_eq!(s, StatusCode::OK);
        let (s, b, c) = self
            .call(
                "POST",
                "/auth/login",
                &c,
                b["csrf_token"].as_str().unwrap(),
                None,
                json!({"username":username,"password":password,"remember":false}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        (b, c)
    }
}
#[tokio::test]
async fn admin_users_crud() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let(s,_,_)=f.call("POST","/admin/users",&cookie,"",None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let(s,user,_)=f.call("POST","/admin/users",&cookie,csrf,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(user["must_change_password"], true);
    let uid = user["id"].as_str().unwrap();
    let path = format!("/admin/users/{uid}");
    let (s, list, _) = f
        .call("GET", "/admin/users", &cookie, csrf, None, Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    for (username, role) in [("third", "user"), ("fourth", "admin")] {
        let (s, created, _) = f.call("POST", "/admin/users", &cookie, csrf, None,
            json!({"username":username,"display_name":username,"role":role,"password":"synthetic-user-password"})).await;
        assert_eq!(s, StatusCode::CREATED);
        assert_eq!(created["role"], role);
    }
    let (s, list, _) = f
        .call("GET", "/admin/users", &cookie, csrf, None, Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 4);
    let (s, error, _) = f.call("POST", "/admin/users", &cookie, csrf, None,
        json!({"username":"third","display_name":"重复","role":"user","password":"synthetic-user-password"})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error["error"]["code"], "USERNAME_EXISTS");
    let (s, _, _) = f
        .call(
            "PATCH",
            &path,
            &cookie,
            csrf,
            Some("\"99\""),
            json!({"display_name":"更新"}),
        )
        .await;
    assert_eq!(s, StatusCode::PRECONDITION_FAILED);
    let (s, updated, _) = f
        .call(
            "PATCH",
            &path,
            &cookie,
            csrf,
            Some("\"1\""),
            json!({"display_name":"更新"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(updated["version"], 2);
    let (s, _, _) = f
        .call(
            "PATCH",
            "/admin/users/missing",
            &cookie,
            csrf,
            Some("\"1\""),
            json!({"active":false}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = f
        .call(
            "POST",
            "/admin/users/missing/reset-password",
            &cookie,
            csrf,
            None,
            json!({"password":"synthetic-reset-password"}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = f
        .call(
            "PATCH",
            &path,
            &cookie,
            csrf,
            Some("\"2\""),
            json!({"role":"invalid"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (partner, partner_cookie) = f.login("partner", "synthetic-user-password").await;
    let partner_csrf = partner["csrf_token"].as_str().unwrap();
    let (s, _, _) = f
        .call(
            "GET",
            "/me",
            &partner_cookie,
            partner_csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let(s,changed,partner_cookie)=f.call("POST","/auth/password",&partner_cookie,partner_csrf,None,json!({"current_password":"synthetic-user-password","new_password":"synthetic-new-password"})).await;
    assert_eq!(s, StatusCode::OK);
    let partner_csrf = changed["csrf_token"].as_str().unwrap();
    for (method, path, body) in [
        ("GET", "/admin/users", Value::Null),
        (
            "POST",
            "/admin/users",
            json!({"username":"x","display_name":"x","role":"user","password":"synthetic-password"}),
        ),
        ("PATCH", path.as_str(), json!({"active":false})),
        (
            "POST",
            &format!("{path}/reset-password"),
            json!({"password":"synthetic-password"}),
        ),
    ] {
        let (s, _, _) = f
            .call(
                method,
                path,
                &partner_cookie,
                partner_csrf,
                Some("\"2\""),
                body,
            )
            .await;
        assert_eq!(s, StatusCode::FORBIDDEN);
    }
    let (s, me, _) = f
        .call(
            "GET",
            "/me",
            &partner_cookie,
            partner_csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["must_change_password"], false);
    let (s, _, _) = f
        .call(
            "POST",
            &format!("{path}/reset-password"),
            &cookie,
            csrf,
            None,
            json!({"password":"synthetic-reset-password"}),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = f
        .call(
            "GET",
            "/me",
            &partner_cookie,
            partner_csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (reset, _) = f.login("partner", "synthetic-reset-password").await;
    assert_eq!(reset["user"]["must_change_password"], true);
}
#[tokio::test]
async fn last_admin_protected() {
    let f = Fixture::new().await;
    let (b, c) = f.login("admin", PASSWORD).await;
    let path = format!("/admin/users/{}", b["user"]["id"].as_str().unwrap());
    for edit in [json!({"role":"user"}), json!({"active":false})] {
        let (s, b, _) = f
            .call(
                "PATCH",
                &path,
                &c,
                b["csrf_token"].as_str().unwrap(),
                Some("\"1\""),
                edit,
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(b["error"]["code"], "LAST_ADMIN");
    }
}
#[tokio::test]
async fn files_write_atomic_and_drain() {
    let f = Fixture::new().await;
    let media = tempfile::tempdir().unwrap();
    let files = Files::open(media.path()).unwrap();
    for path in ["/etc/passwd", "../escape", "nested/../escape", "a\\b", ""] {
        assert!(files.resolve(path).is_err());
    }
    files.write_atomic("nested/test.txt", b"synthetic").unwrap();
    assert_eq!(
        std::fs::read(files.resolve("nested/test.txt").unwrap()).unwrap(),
        b"synthetic"
    );
    for path in ["nested/test.txt", "gone.txt"] {
        sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES(?,1)")
            .bind(path)
            .execute(&f.pool)
            .await
            .unwrap();
    }
    files.drain_deletions(&f.pool).await.unwrap();
    assert!(!files.resolve("nested/test.txt").unwrap().exists());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM file_deletions")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn independent_staging_openers_keep_live_stages_and_reclaim_abandoned() {
    let dir = tempfile::tempdir().unwrap();
    let a = Files::open(dir.path()).unwrap();
    let stage = std::fs::read_dir(dir.path().join("tmp"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(stage.join("in-progress"), b"synthetic").unwrap();
    let b = Files::open(dir.path()).unwrap();
    assert!(stage.join("in-progress").exists());
    a.write_atomic("a.txt", b"a").unwrap();
    b.write_atomic("b.txt", b"b").unwrap();
    drop(a);
    let c = Files::open(dir.path()).unwrap();
    assert!(!stage.exists());
    b.write_atomic("still-live.txt", b"live").unwrap();
    c.write_atomic("c.txt", b"c").unwrap();
}

#[tokio::test]
async fn deletion_drains_serialize_ack_and_retry_failed_items() {
    let f = Fixture::new().await;
    let dir = tempfile::tempdir().unwrap();
    let a = Files::open(dir.path()).unwrap();
    let b = Files::open(dir.path()).unwrap();
    std::fs::create_dir(dir.path().join("blocked")).unwrap();
    sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES('blocked',1)")
        .execute(&f.pool)
        .await
        .unwrap();
    for i in 0..25 {
        let path = format!("item-{i}");
        a.write_atomic(&path, b"synthetic").unwrap();
        sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES(?,1)")
            .bind(path)
            .execute(&f.pool)
            .await
            .unwrap();
    }
    let (one, two) = tokio::join!(a.drain_deletions(&f.pool), b.drain_deletions(&f.pool));
    let one = one.unwrap();
    let two = two.unwrap();
    assert_eq!(one.removed + two.removed, 25);
    assert_eq!(one.failed + two.failed, 2);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM file_deletions")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    // A later enqueue can reuse an acknowledged high ID; a finished drain must
    // never acknowledge that replacement, and the next drain must unlink it.
    a.write_atomic("later", b"later").unwrap();
    sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES('later',2)")
        .execute(&f.pool)
        .await
        .unwrap();
    let report = b.drain_deletions(&f.pool).await.unwrap();
    assert_eq!(report.removed, 1);
    assert_eq!(report.failed, 1);
    assert!(!dir.path().join("later").exists());
    std::fs::remove_dir(dir.path().join("blocked")).unwrap();
    assert_eq!(a.drain_deletions(&f.pool).await.unwrap().removed, 1);
    std::fs::create_dir(dir.path().join("blocked-many")).unwrap();
    for _ in 0..102 {
        sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES('blocked-many',3)")
            .execute(&f.pool)
            .await
            .unwrap();
    }
    a.write_atomic("after-failures", b"synthetic").unwrap();
    sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES('after-failures',3)")
        .execute(&f.pool)
        .await
        .unwrap();
    let report = a.drain_deletions(&f.pool).await.unwrap();
    assert_eq!(report.failed, 102);
    assert_eq!(report.removed, 1);
    assert!(!dir.path().join("after-failures").exists());
}

#[tokio::test]
async fn admin_rechecks_use_the_transaction_connection_and_nulls_are_rejected() {
    let mut f = Fixture::new().await;
    f.pool.close().await;
    f.pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(f._dir.path().join("test.sqlite"))
                .foreign_keys(true),
        )
        .await
        .unwrap();
    f.app = http::authenticated_router(
        auth::AuthState::new(f.pool.clone(), "https://localhost").unwrap(),
    );
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let result=tokio::time::timeout(std::time::Duration::from_secs(2),f.call("POST","/admin/users",&cookie,csrf,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"}))).await.unwrap();
    assert_eq!(result.0, StatusCode::CREATED);
    let path = format!("/admin/users/{}", result.1["id"].as_str().unwrap());
    for body in [
        json!({"display_name":null}),
        json!({"role":null}),
        json!({"active":null}),
    ] {
        assert_eq!(
            f.call("PATCH", &path, &cookie, csrf, Some("\"1\""), body)
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            f.call(
                "PATCH",
                &path,
                &cookie,
                csrf,
                Some("\"1\""),
                json!({"display_name":"更新"})
            )
        )
        .await
        .unwrap()
        .0,
        StatusCode::OK
    );
    assert_eq!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            f.call(
                "POST",
                &format!("{path}/reset-password"),
                &cookie,
                csrf,
                None,
                json!({"password":"synthetic-reset-password"})
            )
        )
        .await
        .unwrap()
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        f.call("GET", "/admin/users", &cookie, csrf, None, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
}
mod contracts;
mod imports;
mod library;

async fn replay_fixture(
    axum::extract::State(pool): axum::extract::State<SqlitePool>,
    axum::extract::Extension(id): axum::extract::Extension<http::RequestId>,
    body: String,
) -> Result<axum::response::Response, http::ApiError> {
    use axum::response::IntoResponse;
    use sha2::{Digest, Sha256};
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let user: String = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    if let Some((status, body)) =
        http::replay(&mut tx, &user, "test-key-123", body.as_bytes(), id).await?
    {
        return Ok((StatusCode::from_u16(status).unwrap(), body).into_response());
    }
    sqlx::query("INSERT INTO idempotency_keys(user_id,key,request_sha256,response_status,response_body,created_at_ms) VALUES(?,'test-key-123',?,201,?,?)").bind(user).bind(format!("{:x}",Sha256::digest(body.as_bytes()))).bind(&body).bind(auth::now_ms()).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    Ok((StatusCode::CREATED, body).into_response())
}
async fn replay_scenario(second: &str, expected: StatusCode) {
    let f = Fixture::new().await;
    let app = http::router_with(
        Router::new()
            .route("/api/test", axum::routing::post(replay_fixture))
            .with_state(f.pool.clone()),
    );
    for (body, status) in [("first", StatusCode::CREATED), (second, expected)] {
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/test")
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}
#[tokio::test]
async fn idempotency_same_key_same_body_replays() {
    replay_scenario("first", StatusCode::CREATED).await;
}
#[tokio::test]
async fn idempotency_same_key_different_body_422() {
    replay_scenario("different", StatusCode::UNPROCESSABLE_ENTITY).await;
}

#[tokio::test]
async fn baseline_schema_pragmas_and_legacy_refusal() {
    let f = Fixture::new().await;
    for _ in 0..4 {
        let mut connection = f.pool.acquire().await.unwrap();
        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&mut *connection)
            .await
            .unwrap();
        let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&mut *connection)
            .await
            .unwrap();
        let timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&mut *connection)
            .await
            .unwrap();
        assert_eq!(foreign_keys, 1);
        assert_eq!(journal, "wal");
        assert_eq!(timeout, 5000);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.sqlite");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::query("CREATE TABLE old_domain(id TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert!(db::migrate(&path).await.is_err());
}

#[tokio::test]
async fn auth_origin_session_rotation_and_local_reset() {
    let f = Fixture::new().await;
    let response = f
        .app
        .clone()
        .oneshot(
            Request::post("/api/v1/auth/login")
                .header("content-type", "application/json")
                .header("origin", "https://untrusted.invalid")
                .body(Body::from(
                    json!({"username":"admin","password":PASSWORD}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let (s, _, _) = f
        .call(
            "POST",
            "/auth/password",
            &cookie,
            csrf,
            None,
            json!({"current_password":PASSWORD,"new_password":"short"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, changed, new_cookie) = f
        .call(
            "POST",
            "/auth/password",
            &cookie,
            csrf,
            None,
            json!({"current_password":PASSWORD,"new_password":"synthetic-rotated-password"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_ne!(cookie, new_cookie);
    assert_ne!(session["csrf_token"], changed["csrf_token"]);
    assert_eq!(
        f.call("GET", "/me", &cookie, csrf, None, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    auth::reset_local_admin_password(&f.pool, "synthetic-local-reset-password")
        .await
        .unwrap();
    assert_eq!(
        f.call(
            "GET",
            "/me",
            &new_cookie,
            changed["csrf_token"].as_str().unwrap(),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (reset, _) = f.login("admin", "synthetic-local-reset-password").await;
    assert_eq!(reset["user"]["must_change_password"], false);
}

#[test]
fn staging_preserves_unowned_entries() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("tmp");
    std::fs::create_dir_all(tmp.join("unknown")).unwrap();
    std::fs::write(tmp.join("unknown/keep"), b"synthetic").unwrap();
    std::fs::write(tmp.join("unowned-file"), b"synthetic").unwrap();
    let old = tmp.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join(".owner"), b"").unwrap();
    let _files = Files::open(dir.path()).unwrap();
    assert!(tmp.join("unknown/keep").is_file());
    assert!(tmp.join("unowned-file").is_file());
    assert!(old.is_dir());
}

#[cfg(unix)]
#[test]
fn staging_rejects_existing_control_links_and_types_before_reclaim() {
    use std::os::unix::fs::symlink;
    for control in ["tmp", ".tmp-init.lock", "tmp/entry/.owner", "tmp/link"] {
        let dir = tempfile::tempdir().unwrap();
        // All targets and sentinels are synthetic and inside this temp tree.
        std::fs::create_dir_all(dir.path().join("tmp/entry")).unwrap();
        let abandoned = dir
            .path()
            .join("tmp")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&abandoned).unwrap();
        std::fs::write(abandoned.join(".owner"), b"taleshelf-stage-v1\n").unwrap();
        std::fs::write(dir.path().join("sentinel"), b"synthetic").unwrap();
        let target = if control == "tmp" {
            std::fs::remove_dir_all(dir.path().join("tmp")).unwrap();
            std::fs::create_dir(dir.path().join("synthetic-directory")).unwrap();
            std::fs::write(dir.path().join("synthetic-directory/keep"), b"synthetic").unwrap();
            dir.path().join("synthetic-directory")
        } else {
            dir.path().join("sentinel")
        };
        symlink(target, dir.path().join(control)).unwrap();
        assert!(Files::open(dir.path()).is_err(), "{control}");
        assert_eq!(
            std::fs::read(dir.path().join("sentinel")).unwrap(),
            b"synthetic"
        );
        if control != "tmp" {
            assert!(abandoned.exists());
        } else {
            assert!(dir.path().join("synthetic-directory/keep").is_file());
        }
    }
    for control in ["tmp", ".tmp-init.lock", "tmp/entry/.owner"] {
        let dir = tempfile::tempdir().unwrap();
        if control == "tmp" {
            std::fs::write(dir.path().join(control), b"synthetic").unwrap();
        } else {
            std::fs::create_dir_all(dir.path().join(control)).unwrap();
        }
        assert!(Files::open(dir.path()).is_err(), "{control}");
    }
}

#[tokio::test]
async fn directory_sync_failures_remain_per_item_and_retry_parent_removal() {
    let f = Fixture::new().await;
    let dir = tempfile::tempdir().unwrap();
    let files = Files::open(dir.path()).unwrap();
    let absent = format!("tmp/imports/{}/0", uuid::Uuid::new_v4());
    sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES(?,1)")
        .bind(absent)
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(files.drain_deletions(&f.pool).await.unwrap().removed, 1);
    for fail_imports_parent in [false, true] {
        let import = uuid::Uuid::new_v4();
        let path = format!("tmp/imports/{import}/0");
        files.write_atomic(&path, b"synthetic").unwrap();
        files.write_atomic("independent", b"synthetic").unwrap();
        for rel in [&path, "independent"] {
            sqlx::query("INSERT INTO file_deletions(rel_path,queued_at_ms)VALUES(?,1)")
                .bind(rel)
                .execute(&f.pool)
                .await
                .unwrap();
        }
        let parent = dir.path().join(if fail_imports_parent {
            "tmp/imports".into()
        } else {
            format!("tmp/imports/{import}")
        });
        let report = files
            .drain_with_sync(&f.pool, |path| {
                if path == parent {
                    return Err(std::io::Error::other("synthetic directory sync failure"));
                }
                std::fs::File::open(path)?.sync_all()
            })
            .await
            .unwrap();
        assert_eq!(report.failed, 1);
        assert_eq!(report.removed, 1);
        assert!(!dir.path().join("independent").exists());
        let retained: String = sqlx::query_scalar("SELECT rel_path FROM file_deletions")
            .fetch_one(&f.pool)
            .await
            .unwrap();
        assert_eq!(retained, path);
        assert_eq!(files.drain_deletions(&f.pool).await.unwrap().removed, 1);
        assert!(!dir.path().join(format!("tmp/imports/{import}")).exists());
    }
}

#[tokio::test]
async fn retired_routes_cannot_submit_work() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    for (method, path) in [
        ("GET", "/admin/colab"),
        ("PUT", "/admin/colab/connection"),
        ("POST", "/admin/colab/oauth-url"),
        ("POST", "/admin/colab/test"),
        ("PATCH", "/admin/colab/models/qwen3-tts"),
        ("GET", "/tts/colab-models"),
        ("GET", "/colab/queue"),
        ("POST", "/colab/staged/sections/id"),
        ("POST", "/colab/staged/books/id"),
        ("PUT", "/colab/staged/order"),
        ("DELETE", "/colab/staged/id"),
        ("DELETE", "/colab/staged"),
        ("POST", "/colab/batches/dispatch"),
        ("POST", "/colab/batches/id/poll"),
        ("POST", "/colab/batches/id/cancel"),
        ("POST", "/colab/batches/id/retry"),
    ] {
        let (status, _, _) = f
            .call(
                method,
                path,
                &cookie,
                session["csrf_token"].as_str().unwrap(),
                Some("\"1\""),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    for table in [
        "tts_jobs",
        "tts_batches",
        "idempotency_keys",
        "audio_renditions",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&f.pool)
                .await
                .unwrap(),
            0
        );
    }
}
