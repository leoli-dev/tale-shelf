use super::*;
use axum::http::HeaderMap;
use sqlx::Row;
use std::sync::Mutex;
struct Library {
    f: Fixture,
    cookie: String,
    csrf: String,
    records: Mutex<Vec<Value>>,
}
impl Library {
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
    async fn request(
        &self,
        method: &str,
        path: &str,
        etag: Option<i64>,
        body: Value,
    ) -> (StatusCode, Value, HeaderMap) {
        self.as_user(method, path, etag, body, &self.cookie, &self.csrf, None)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn as_user(
        &self,
        method: &str,
        path: &str,
        etag: Option<i64>,
        body: Value,
        cookie: &str,
        csrf: &str,
        multipart: Option<Vec<u8>>,
    ) -> (StatusCode, Value, HeaderMap) {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", cookie)
            .header("x-csrf-token", csrf);
        if let Some(v) = etag {
            req = req.header("if-match", format!("\"{v}\""));
        }
        let is_multipart = multipart.is_some();
        let bytes = if let Some(bytes) = multipart {
            req = req.header("content-type", "multipart/form-data; boundary=synthetic");
            bytes
        } else {
            req = req.header("content-type", "application/json");
            body.to_string().into_bytes()
        };
        let r = self
            .f
            .app
            .clone()
            .oneshot(req.body(Body::from(bytes)).unwrap())
            .await
            .unwrap();
        self.record_response(method, path, etag, body, is_multipart, r)
            .await
    }
    async fn malformed_upload(
        &self,
        path: &str,
        content_type: &str,
        version: i64,
    ) -> (StatusCode, Value, HeaderMap) {
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header("if-match", format!("\"{version}\""))
            .header("content-type", content_type)
            .body(Body::from("invalid multipart data"))
            .unwrap();
        let response = self.f.app.clone().oneshot(request).await.unwrap();
        self.record_response("PUT", path, Some(version), Value::Null, true, response)
            .await
    }
    async fn record_response(
        &self,
        method: &str,
        path: &str,
        etag: Option<i64>,
        body: Value,
        is_multipart: bool,
        r: axum::response::Response,
    ) -> (StatusCode, Value, HeaderMap) {
        let status = r.status();
        let headers = r.headers().clone();
        let bytes = to_bytes(r.into_body(), 16 * 1024 * 1024).await.unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else if headers
            .get("content-type")
            .is_some_and(|h| h == "image/webp")
        {
            json!({"binary_length":bytes.len()})
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        let segments: Vec<_> = path.split('?').next().unwrap().split('/').collect();
        let contract_path = segments
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if uuid::Uuid::parse_str(s).is_ok() {
                    match segments[i - 1] {
                        "books" if segments.len() > i + 1 => "{book_id}",
                        "chapters" if segments.len() > i + 1 => "{chapter_id}",
                        "revisions" => "{revision_id}",
                        _ => "{id}",
                    }
                } else {
                    s
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        // Cover and trash paths always name the target book `id`.
        let contract_path = if path.contains("/cover") || path.starts_with("/trash/") {
            contract_path.replace("{book_id}", "{id}")
        } else {
            contract_path
        };
        let query: serde_json::Map<String, Value> = path
            .split_once('?')
            .map(|(_, q)| {
                q.split('&')
                    .filter_map(|pair| pair.split_once('=').map(|(k, v)| (k.to_owned(), json!(v))))
                    .collect()
            })
            .unwrap_or_default();
        self.records.lock().unwrap().push(json!({"path":contract_path,"method":method.to_lowercase(),"status":status.as_u16(),"request":{"body":body,"query":query,"if_match":etag.map(|v|format!("\"{v}\"")),"multipart":is_multipart},"response":{"headers":{"ETag":headers.get("etag").map(|v|v.to_str().unwrap()),"Cache-Control":headers.get("cache-control").map(|v|v.to_str().unwrap()),"content-type":headers.get("content-type").map(|v|v.to_str().unwrap())},"body":value}}));
        (status, value, headers)
    }
    async fn ok(
        &self,
        method: &str,
        path: &str,
        version: Option<i64>,
        body: Value,
        status: StatusCode,
    ) -> Value {
        let (s, b, h) = self.request(method, path, version, body).await;
        assert_eq!(s, status, "{method} {path}: {b}");
        if status == StatusCode::NO_CONTENT {
            assert_eq!(b, Value::Null);
        }
        if let Some(v) = version {
            if status.is_success() && !path.starts_with("/trash/books/")
                || path.ends_with("/restore")
            {
                assert_eq!(h["etag"], format!("\"{}\"", v + 1));
            }
        }
        b
    }
    async fn book(&self, name: &str) -> Value {
        self.ok(
            "POST",
            "/books",
            None,
            json!({"title":name,"author":"作者"}),
            StatusCode::CREATED,
        )
        .await
    }
    async fn chapter(&self, b: &Value, name: &str) -> Value {
        self.ok(
            "POST",
            &format!("/books/{}/chapters", sid(b)),
            Some(version(b)),
            json!({"title":name}),
            StatusCode::CREATED,
        )
        .await
    }
    async fn section(&self, chapter: &Value, name: &str, text: &str) -> Value {
        self.ok(
            "POST",
            &format!("/chapters/{}/sections", sid(chapter)),
            Some(version(chapter)),
            json!({"title":name,"text":text}),
            StatusCode::CREATED,
        )
        .await
    }
    async fn get_book(&self, id: &str) -> Value {
        self.ok(
            "GET",
            &format!("/books/{id}"),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await
    }
    async fn get_section(&self, id: &str) -> Value {
        self.ok(
            "GET",
            &format!("/sections/{id}"),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await
    }
    async fn upload(&self, id: &str, version: i64, data: &[u8]) -> (StatusCode, Value, HeaderMap) {
        let mut bytes=b"--synthetic\r\nContent-Disposition: form-data; name=\"image\"; filename=\"synthetic.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
        bytes.extend(data);
        bytes.extend(b"\r\n--synthetic--\r\n");
        self.as_user(
            "PUT",
            &format!("/books/{id}/cover"),
            Some(version),
            Value::Null,
            &self.cookie,
            &self.csrf,
            Some(bytes),
        )
        .await
    }
}
fn sid(v: &Value) -> &str {
    v["id"].as_str().unwrap()
}
fn version(v: &Value) -> i64 {
    v["version"].as_i64().unwrap()
}
fn revision(v: &Value) -> &str {
    v["current_revision"]["id"].as_str().unwrap()
}
fn chapter(b: &Value, index: usize) -> &Value {
    &b["chapters"][index]
}
fn png() -> Vec<u8> {
    use image::ImageEncoder;
    let mut data = Vec::new();
    image::codecs::png::PngEncoder::new(&mut data)
        .write_image(
            &[40, 70, 90].repeat(1300 * 2),
            1300,
            2,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    data
}
async fn populated() -> (Library, Value, Value) {
    let l = Library::new().await;
    let b = l.book("书").await;
    let b = l.chapter(&b, "章").await;
    let s = l.section(chapter(&b, 0), "节", "初稿😀\r\n第二行").await;
    let b = l.get_book(s["book_id"].as_str().unwrap()).await;
    (l, b, s)
}
mod boundaries;
mod contracts;
mod followup;
mod isolation;
mod operations;
mod reading;
mod reading_ai;
mod resume;
