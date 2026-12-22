use super::*;
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::sync::Mutex;
struct Imports {
    f: Fixture,
    cookie: String,
    csrf: String,
    records: Mutex<Vec<Value>>,
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
impl Imports {
    async fn new() -> Self {
        let f = Fixture::new().await;
        let (session, cookie) = f.login("admin", PASSWORD).await;
        Self {
            f,
            cookie,
            csrf: session["csrf_token"].as_str().unwrap().into(),
            records: Mutex::new(Vec::new()),
        }
    }
    #[allow(clippy::too_many_arguments)]
    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Value,
        key: Option<&str>,
        version: Option<i64>,
        raw: Option<(&str, Vec<u8>)>,
    ) -> (StatusCode, Value, HeaderMap) {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf);
        if let Some(key) = key {
            req = req.header("idempotency-key", key);
        }
        if let Some(v) = version {
            req = req.header("if-match", format!("\"{v}\""));
        }
        let kind = raw
            .as_ref()
            .map(|v| v.0)
            .unwrap_or("application/json")
            .to_owned();
        let bytes = if let Some((kind, bytes)) = raw {
            req = req
                .header("content-type", kind)
                .header("x-content-sha256", hash(&bytes));
            bytes
        } else {
            req = req.header("content-type", "application/json");
            body.to_string().into_bytes()
        };
        let response = self
            .f
            .app
            .clone()
            .oneshot(req.body(Body::from(bytes)).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), 32 * 1024 * 1024)
            .await
            .unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        let segments: Vec<_> = path.split('?').next().unwrap().split('/').collect();
        let contract = segments
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                if uuid::Uuid::parse_str(s).is_ok()
                    || (idx == 2 && segments[1] == "imports" && *s != "decode-preview")
                {
                    if segments[idx - 1] == "chapters" {
                        "{chapter_id}"
                    } else {
                        "{id}"
                    }
                } else if idx > 0 && segments[idx - 1] == "files" {
                    "{idx}"
                } else {
                    s
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        self.records.lock().unwrap().push(json!({"method":method.to_lowercase(),"path":contract,"status":status.as_u16(),"request":{"body":body,"kind":kind,"key":key,"if_match":version.map(|v|format!("\"{v}\""))},"response":{"body":value,"etag":headers.get("etag").map(|h|h.to_str().unwrap())}}));
        (status, value, headers)
    }
    async fn json(
        &self,
        method: &str,
        path: &str,
        body: Value,
        key: Option<&str>,
        status: StatusCode,
    ) -> Value {
        let (s, v, _) = self.call(method, path, body, key, None, None).await;
        assert_eq!(s, status, "{method} {path}: {v}");
        v
    }
    async fn create(&self, bytes: &[u8]) -> Value {
        self.json(
            "POST",
            "/imports",
            manifest(bytes),
            Some("create-key-0001"),
            StatusCode::CREATED,
        )
        .await
    }
    async fn upload(&self, id: &str, bytes: &[u8]) -> (StatusCode, Value, HeaderMap) {
        self.call(
            "PUT",
            &format!("/imports/{id}/files/0"),
            Value::Null,
            None,
            None,
            Some(("application/octet-stream", bytes.to_vec())),
        )
        .await
    }
    async fn commit(&self, id: &str, skip: bool, key: &str) -> Value {
        self.json(
            "POST",
            &format!("/imports/{id}/commit"),
            json!({"skip_failed":skip}),
            Some(key),
            StatusCode::CREATED,
        )
        .await
    }
}
fn manifest(bytes: &[u8]) -> Value {
    json!({"book_title":"合成书","book_author":"作者","chapters":[{"title":"章一","files":[{"rel_path":"章一/节.txt","title":"节一","byte_size":bytes.len(),"sha256":hash(bytes)}]}]})
}
fn id(value: &Value) -> &str {
    value["id"].as_str().unwrap()
}
fn multipart(bytes: &[u8], encoding: &str) -> Vec<u8> {
    let mut result=format!("--synthetic\r\nContent-Disposition: form-data; name=\"encoding\"\r\n\r\n{encoding}\r\n--synthetic\r\nContent-Disposition: form-data; name=\"file\"; filename=\"合成.txt\"\r\nContent-Type: text/plain\r\n\r\n").into_bytes();
    result.extend_from_slice(bytes);
    result.extend_from_slice(b"\r\n--synthetic--\r\n");
    result
}
#[tokio::test]
async fn import_lifecycle_new_book() {
    let l = Imports::new().await;
    let bytes = "\u{feff}合成😀\r\n正文\r".as_bytes();
    let mut body = manifest(bytes);
    body["chapters"][0]["files"].as_array_mut().unwrap().push(json!({"rel_path":"章一/2.txt","title":"第二节","byte_size":bytes.len(),"sha256":hash(bytes)}));
    body["chapters"]
        .as_array_mut()
        .unwrap()
        .push(json!({"title":"空章","files":[]}));
    let import = l
        .json(
            "POST",
            "/imports",
            body,
            Some("lifecycle-create"),
            StatusCode::CREATED,
        )
        .await;
    for idx in [1, 0] {
        let (s, f, _) = l
            .call(
                "PUT",
                &format!("/imports/{}/files/{idx}", id(&import)),
                Value::Null,
                None,
                None,
                Some(("application/octet-stream", bytes.to_vec())),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(f["status"], "ready");
    }
    let book = l.commit(id(&import), false, "lifecycle-commit").await;
    assert_eq!(book["title"], "合成书");
    assert_eq!(book["chapters"].as_array().unwrap().len(), 2);
    assert_eq!(book["chapters"][0]["sections"][0]["title"], "节一");
    assert_eq!(book["chapters"][0]["sections"][1]["title"], "第二节");
    assert_eq!(book["chapters"][1]["sections"], json!([]));
    let rows=sqlx::query("SELECT text,origin,source_name,source_encoding FROM section_revisions ORDER BY source_name").fetch_all(&l.f.pool).await.unwrap();
    assert_eq!(rows.len(), 2);
    for r in rows {
        assert_eq!(r.get::<String, _>("text"), "合成😀\n正文\n");
        assert_eq!(r.get::<String, _>("origin"), "import_txt");
        assert_eq!(r.get::<String, _>("source_encoding"), "utf-8");
        assert!(r.get::<String, _>("source_name").ends_with(".txt"));
    }
    let retained: Option<String> = sqlx::query_scalar("SELECT text FROM import_files LIMIT 1")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert!(retained.is_none());
    let detail = l
        .json(
            "GET",
            &format!("/imports/{}", id(&import)),
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(detail["committed_book_id"], book["id"]);
    assert_eq!(
        l.f.files.drain_deletions(&l.f.pool).await.unwrap().removed,
        2
    );
}
#[tokio::test]
async fn import_upload_mismatch_and_idempotent_reupload() {
    let l = Imports::new().await;
    let import = l.create(b"abc").await;
    let iid = id(&import);
    assert_eq!(
        l.upload(iid, b"bad").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (s, first, _) = l.upload(iid, b"abc").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(first["status"], "ready");
    let before: i64 = sqlx::query_scalar("SELECT updated_at_ms FROM imports")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(l.upload(iid, b"abc").await.1, first);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT updated_at_ms FROM imports")
            .fetch_one(&l.f.pool)
            .await
            .unwrap(),
        before
    );
    assert_eq!(
        l.upload(iid, b"bad").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let detail = l
        .json(
            "GET",
            &format!("/imports/{iid}"),
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(detail["files"][0]["status"], "ready");
    // Correct bytes with a wrong advertised digest must also fail.
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/imports/{iid}/files/0"))
        .header("origin", "https://localhost")
        .header("cookie", &l.cookie)
        .header("x-csrf-token", &l.csrf)
        .header("x-content-sha256", "0".repeat(64))
        .body(Body::from("abc"))
        .unwrap();
    assert_eq!(
        l.f.app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
#[tokio::test]
async fn import_commit_incomplete_and_skip_failed() {
    let l = Imports::new().await;
    let mut body = manifest(b"abc");
    body["chapters"][0]["files"].as_array_mut().unwrap().push(
        json!({"rel_path":"章一/就绪.txt","title":"就绪","byte_size":3,"sha256":hash(b"abc")}),
    );
    body["chapters"].as_array_mut().unwrap().push(json!({
        "title":"章二",
        "files":[{"rel_path":"章二/未就绪.txt","title":"未就绪","byte_size":3,"sha256":hash(b"abc")}],
    }));
    let import = l
        .json(
            "POST",
            "/imports",
            body,
            Some("skip-failed-create"),
            StatusCode::CREATED,
        )
        .await;
    let (status, _, _) = l
        .call(
            "PUT",
            &format!("/imports/{}/files/1", id(&import)),
            Value::Null,
            None,
            None,
            Some(("application/octet-stream", b"abc".to_vec())),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let path = format!("/imports/{}/commit", id(&import));
    let error = l
        .json(
            "POST",
            &path,
            json!({"skip_failed":false}),
            Some("incomplete-key"),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert_eq!(error["error"]["code"], "IMPORT_INCOMPLETE");
    let b = l.commit(id(&import), true, "skip-failed-key").await;
    let sections = b["chapters"][0]["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0]["title"], "就绪");
    assert_eq!(sections[0]["position"], 0);
    assert_eq!(b["chapters"][1]["sections"], json!([]));
    assert_eq!(l.upload(id(&import), b"abc").await.0, StatusCode::CONFLICT);
}
#[tokio::test]
async fn import_commit_idempotency_replay() {
    let l = Imports::new().await;
    let i = l.create(b"abc").await;
    assert_eq!(l.create(b"abc").await, i);
    let mut other = manifest(b"abc");
    other["book_title"] = json!("不同书");
    l.json(
        "POST",
        "/imports",
        other,
        Some("create-key-0001"),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    l.upload(id(&i), b"abc").await;
    let b = l.commit(id(&i), false, "same-commit-key").await;
    assert_eq!(l.commit(id(&i), false, "same-commit-key").await, b);
    assert_eq!(
        l.json(
            "POST",
            &format!("/imports/{}/commit", id(&i)),
            json!({"skip_failed":true}),
            Some("same-commit-key"),
            StatusCode::UNPROCESSABLE_ENTITY
        )
        .await["error"]["code"],
        "IDEMPOTENCY_KEY_REUSED"
    );
    sqlx::query("DELETE FROM idempotency_keys")
        .execute(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(l.commit(id(&i), false, "same-commit-key").await, b);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM books")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    // Independent commits serialize on BEGIN IMMEDIATE.
    let (a, b) = tokio::join!(
        l.commit(id(&i), false, "concurrent-commit"),
        l.commit(id(&i), false, "concurrent-commit")
    );
    assert_eq!(a, b);
}
#[tokio::test]
async fn import_append_to_existing_book_version_check() {
    let l = Imports::new().await;
    let b = l
        .json(
            "POST",
            "/books",
            json!({"title":"已有书"}),
            None,
            StatusCode::CREATED,
        )
        .await;
    let (s, _, _) = l
        .call(
            "POST",
            &format!("/books/{}/chapters", id(&b)),
            json!({"title":"原章"}),
            None,
            Some(1),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let mut m = manifest(b"abc");
    m.as_object_mut().unwrap().remove("book_title");
    m["target_book_id"] = b["id"].clone();
    let i = l
        .json(
            "POST",
            "/imports",
            m,
            Some("append-create-key"),
            StatusCode::CREATED,
        )
        .await;
    l.upload(id(&i), b"abc").await;
    let path = format!("/imports/{}/commit", id(&i));
    for v in [None, Some(1), Some(99)] {
        l.json(
            "POST",
            &path,
            json!({"skip_failed":false,"target_book_version":v}),
            Some("append-commit-key"),
            StatusCode::PRECONDITION_FAILED,
        )
        .await;
    }
    let b = l
        .json(
            "POST",
            &path,
            json!({"skip_failed":false,"target_book_version":2}),
            Some("append-commit-key"),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(b["version"], 3);
    assert_eq!(b["chapters"][0]["title"], "原章");
    assert_eq!(b["chapters"][1]["title"], "章一");
}
#[tokio::test]
async fn import_owner_isolation() {
    let mut l = Imports::new().await;
    let i = l.create(b"abc").await;
    l.upload(id(&i), b"abc").await;
    let original_cookie = l.cookie.clone();
    let original_csrf = l.csrf.clone();
    let user=l.json("POST","/admin/users",json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"}),None,StatusCode::CREATED).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(id(&user))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (s, c) = l.f.login("partner", "synthetic-user-password").await;
    l.cookie = c;
    l.csrf = s["csrf_token"].as_str().unwrap().into();
    for iid in [id(&i).to_owned(), uuid::Uuid::new_v4().to_string()] {
        for (method, path, body) in [
            ("GET", format!("/imports/{iid}"), Value::Null),
            ("DELETE", format!("/imports/{iid}"), Value::Null),
            (
                "PATCH",
                format!("/imports/{iid}/files/0"),
                json!({"encoding":"big5"}),
            ),
            (
                "POST",
                format!("/imports/{iid}/commit"),
                json!({"skip_failed":true}),
            ),
        ] {
            let error = l
                .json(
                    method,
                    &path,
                    body,
                    Some("foreign-key-0001"),
                    StatusCode::NOT_FOUND,
                )
                .await;
            assert_eq!(
                error,
                json!({"error":{"code":"NOT_FOUND","message":"资源不存在"}})
            );
        }
        assert_eq!(l.upload(&iid, b"abc").await.0, StatusCode::NOT_FOUND);
    }
    assert_eq!(
        l.json("GET", "/imports", Value::Null, None, StatusCode::OK)
            .await["items"],
        json!([])
    );
    l.cookie = original_cookie;
    l.csrf = original_csrf;
    let b = l
        .json(
            "POST",
            "/books",
            json!({"title":"私有书"}),
            None,
            StatusCode::CREATED,
        )
        .await;
    let (s, with_chapter, _) = l
        .call(
            "POST",
            &format!("/books/{}/chapters", id(&b)),
            json!({"title":"私有章"}),
            None,
            Some(1),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let private_chapter = with_chapter["chapters"][0]["id"].as_str().unwrap();
    let (s, c) = l.f.login("partner", "synthetic-user-password").await;
    l.cookie = c;
    l.csrf = s["csrf_token"].as_str().unwrap().into();
    for chapter in [private_chapter, "missing"] {
        assert_eq!(
            l.call(
                "POST",
                &format!("/chapters/{chapter}/sections"),
                Value::Null,
                None,
                Some(99),
                Some((
                    "multipart/form-data; boundary=synthetic",
                    multipart(b"abc", "auto")
                ))
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    let mut body = manifest(b"abc");
    body.as_object_mut().unwrap().remove("book_title");
    body["target_book_id"] = b["id"].clone();
    l.json(
        "POST",
        "/imports",
        body,
        Some("foreign-target-key"),
        StatusCode::NOT_FOUND,
    )
    .await;
    // No CSRF is accepted on any import mutation or decode preview.
    l.csrf.clear();
    assert_eq!(
        l.call(
            "POST",
            "/imports",
            manifest(b"abc"),
            Some("csrf-test-key"),
            None,
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}
#[tokio::test]
async fn import_expiry_cleanup() {
    let l = Imports::new().await;
    let i = l.create(b"abc").await;
    l.upload(id(&i), b"abc").await;
    let raw = format!("tmp/imports/{}/0", id(&i));
    let reopened = Files::open(&l.f._dir.path().join("media")).unwrap();
    assert!(reopened.resolve(&raw).unwrap().exists());
    let created: i64 = sqlx::query_scalar("SELECT updated_at_ms FROM imports")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(
        crate::import::expire(&l.f.pool, created + 7 * 86_400_000)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        crate::import::expire(&l.f.pool, created + 7 * 86_400_000 + 1)
            .await
            .unwrap(),
        1
    );
    // Simulate restart before cleanup. The durable queue survives it.
    let report = reopened.drain_deletions(&l.f.pool).await.unwrap();
    assert_eq!(report.removed, 1);
    assert!(!reopened.resolve(&raw).unwrap().exists());
    let i = l.create(b"abc").await; // create key still replays the old ID: use a new key.
    let _ = i;
    let i = l
        .json(
            "POST",
            "/imports",
            manifest(b"abc"),
            Some("expiry-committed-create"),
            StatusCode::CREATED,
        )
        .await;
    l.upload(id(&i), b"abc").await;
    l.commit(id(&i), false, "expiry-commit-key").await;
    assert_eq!(
        crate::import::expire(&l.f.pool, auth::now_ms() + 8 * 86_400_000)
            .await
            .unwrap(),
        1
    );
    l.f.files.drain_deletions(&l.f.pool).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM books")
            .fetch_one(&l.f.pool)
            .await
            .unwrap(),
        1
    );
}
#[tokio::test]
async fn txt_section_upload_and_uncertain_encoding() {
    let l = Imports::new().await;
    let b = l
        .json(
            "POST",
            "/books",
            json!({"title":"书"}),
            None,
            StatusCode::CREATED,
        )
        .await;
    let (s, b, _) = l
        .call(
            "POST",
            &format!("/books/{}/chapters", id(&b)),
            json!({"title":"章"}),
            None,
            Some(1),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let cid = b["chapters"][0]["id"].as_str().unwrap();
    let path = format!("/chapters/{cid}/sections");
    let uncertain = b"\xc1\x63\xc5\xe9";
    let (s, v, _) = l
        .call(
            "POST",
            &path,
            Value::Null,
            None,
            Some(1),
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(uncertain, "auto"),
            )),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"]["code"], "ENCODING_UNCERTAIN");
    assert_eq!(v["error"]["candidates"].as_array().unwrap().len(), 2);
    let (s, v, h) = l
        .call(
            "POST",
            &path,
            Value::Null,
            None,
            Some(1),
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(uncertain, "big5"),
            )),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(h["etag"], "\"2\"");
    assert_eq!(v["version"], 1);
    assert_eq!(v["title"], "合成");
    assert_eq!(v["current_revision"]["origin"], "import_txt");
    assert_eq!(
        l.call(
            "POST",
            &path,
            Value::Null,
            None,
            Some(1),
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(b"abc", "auto")
            ))
        )
        .await
        .0,
        StatusCode::PRECONDITION_FAILED
    );
    let (s, p, _) = l
        .call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(uncertain, "auto"),
            )),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(p["text"].is_null());
    let (s, p, _) = l
        .call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(uncertain, "big5"),
            )),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(p["text"], "繁體");
    let long = "😀".repeat(500001);
    assert_eq!(
        l.call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(long.as_bytes(), "utf-8")
            ))
        )
        .await
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}
mod boundaries;
mod contracts;
mod followup;
mod replacements;

mod txt_concurrency;
