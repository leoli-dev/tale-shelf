//! 只监听回环地址。由测试逐次放行响应，让另一写入方能在指定 HTTP 请求边界执行取消、撤权、
//! 恢复或租约接管。
use super::*;
use axum::{
    extract::{FromRequest, Multipart, Request},
    response::{IntoResponse, Response},
    Router,
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

pub(super) struct Mock {
    pub url: String,
    requests: mpsc::UnboundedReceiver<Call>,
    handle: tokio::task::JoinHandle<()>,
}

pub(super) struct Call {
    pub id: String,
    pub upload: Option<Value>,
    pub auth_digest: [u8; 32],
    pub part: Option<String>,
    method: String,
    respond: oneshot::Sender<Response>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl Mock {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self::serve(listener)
    }

    // Reserve the frozen origin without a listener so the next TCP
    // connection is refused, then resume on the very same socket.
    pub async fn offline(&mut self) -> tokio::net::TcpSocket {
        self.handle.abort();
        let _ = (&mut self.handle).await;
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_reuseaddr(true).unwrap();
        socket
            .bind(self.url.strip_prefix("http://").unwrap().parse().unwrap())
            .unwrap();
        socket
    }

    pub fn serve(listener: tokio::net::TcpListener) -> Self {
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, requests) = mpsc::unbounded_channel();
        let app = Router::new().fallback(move |request: Request| {
            let sender = sender.clone();
            async move {
                let method = request.method().to_string();
                let headers = request.headers();
                let auth_digest = sha2::Sha256::digest(headers["authorization"].as_bytes()).into();
                assert!(headers["authorization"]
                    .to_str()
                    .unwrap()
                    .starts_with("Bearer "));
                let uri = request.uri().clone();
                let path = uri.path().to_string();
                let (id, upload, part) = if method == "POST" {
                    assert_eq!(request.uri().path(), "/v1/tasks");
                    assert!(
                        headers.contains_key("content-length")
                            && !headers.contains_key("transfer-encoding")
                    );
                    let key = headers["idempotency-key"].to_str().unwrap().to_string();
                    let mut body = Multipart::from_request(request, &()).await.unwrap();
                    let mut fields = std::collections::BTreeMap::new();
                    while let Some(field) = body.next_field().await.unwrap() {
                        assert!(field.file_name().is_some());
                        let name = field.name().unwrap().to_string();
                        assert!(fields.insert(name, field.bytes().await.unwrap()).is_none());
                    }
                    assert_eq!(fields.len(), 3);
                    let mut spec: Value = serde_json::from_slice(&fields["config"]).unwrap();
                    let text = std::str::from_utf8(&fields["text"]).unwrap();
                    spec["text"] = json!(text.strip_prefix('\u{feff}').unwrap_or(text));
                    let wav = format!("{:x}", sha2::Sha256::digest(&fields["reference"]));
                    (
                        key,
                        Some(json!({"spec":spec,"reference_file_sha256":wav})),
                        None,
                    )
                } else if let Some(rest) = path.strip_prefix("/v1/tasks/") {
                    (rest.to_string(), None, None)
                } else if let Some(rest) = path.strip_prefix("/v1/resources/") {
                    let query = uri.query().unwrap_or("");
                    let part = query
                        .split('&')
                        .find_map(|pair| pair.strip_prefix("part="))
                        .unwrap_or("audio")
                        .to_string();
                    (rest.to_string(), None, Some(part))
                } else {
                    panic!("unexpected mock path {path}")
                };
                assert_eq!(Uuid::parse_str(&id).unwrap().get_version_num(), 4);
                let (respond, reply) = oneshot::channel();
                let _ = sender.send(Call {
                    id,
                    auth_digest,
                    method,
                    upload,
                    part,
                    respond,
                });
                reply
                    .await
                    .unwrap_or_else(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())
            }
        });
        let handle = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            url,
            requests,
            handle,
        }
    }

    pub async fn next(&mut self, method: &str) -> Call {
        let request = tokio::time::timeout(std::time::Duration::from_secs(8), self.requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(request.method, method);
        request
    }

    pub fn empty(&mut self) {
        assert!(self.requests.try_recv().is_err());
    }
}

impl Call {
    pub fn disconnect(self) {
        let partial = tokio_util::io::ReaderStream::new(&b"{"[..]);
        let _ = self.respond.send(
            Response::builder()
                .status(202)
                .header("content-type", "application/json")
                .header("content-length", "100")
                .body(axum::body::Body::from_stream(partial))
                .unwrap(),
        );
    }

    pub fn queued(&self) -> Value {
        let mut wire = self.upload.clone().unwrap();
        let spec = &mut wire["spec"];
        if spec.get("retry_of").is_none() {
            spec["retry_of"] = Value::Null;
        }
        for r in spec["readings"].as_array_mut().unwrap() {
            if r.get("phonetic").is_none() {
                r["phonetic"] = Value::Null;
            }
        }
        let hash = format!("{:x}", sha2::Sha256::digest(wire.to_string()));
        json!({"task_id":self.id,"request_sha256":hash,"status":"queued","phase":"queued","error":null,"resource_id":null,"result":null,
            "progress":{"percent":0,"approved":0,"total":2,"attempts":0}})
    }

    pub fn reply(self, status: u16, value: Value) {
        let _ = self.respond.send(
            (
                StatusCode::from_u16(status).unwrap(),
                [("retry-after", "17"), ("x-taleshelf-speech-factory", "0.6")],
                Json(value),
            )
                .into_response(),
        );
    }
    pub fn reply_bytes(self, content_type: &str, bytes: Vec<u8>) {
        let length = bytes.len();
        let mut response = Response::new(axum::body::Body::from(bytes));
        *response.status_mut() = StatusCode::OK;
        let headers = response.headers_mut();
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_str(content_type).unwrap(),
        );
        headers.insert(
            axum::http::header::CONTENT_LENGTH,
            length.to_string().parse().unwrap(),
        );
        headers.insert(
            axum::http::HeaderName::from_static("x-taleshelf-speech-factory"),
            axum::http::HeaderValue::from_static("0.6"),
        );
        let _ = self.respond.send(response);
    }
}

pub(super) fn ready(mut task: Value) -> Value {
    let part = json!({"bytes":90,"sha256":"a".repeat(64)});
    task["status"] = json!("succeeded");
    task["phase"] = json!("ready");
    task["progress"] = json!({"percent":100,"approved":1,"total":2,"attempts":5});
    task["resource_id"] = json!(Uuid::new_v4().to_string());
    task["result"] = json!({"duration_ms":1200,"quality":{"total_chars":4,"failed_chars":1,"failed_segments":1,"failed_char_percent":25.0,"max_failed_char_percent":25.0},
        "parts":{"audio":part,"timeline":part,"quality":part}});
    task
}

pub(super) fn blocked(mut task: Value) -> Value {
    task["status"] = json!("failed");
    task["phase"] = json!("failed");
    task["progress"] = json!({"percent":70,"approved":1,"total":2,"attempts":5});
    task["error"] = json!({"code":"quality_blocked","issues":[{"start_char":3,"end_char":4,"reasons":["signal"]}],
        "reuse_until_ms":crate::auth::now_ms()+3600000,
        "quality":{"total_chars":4,"failed_chars":1,"failed_segments":1,"failed_char_percent":25.0,"max_failed_char_percent":10.0}});
    task
}
