use super::*;
use axum::body::{Bytes, HttpBody};
use http_body::Frame;
use std::{
    convert::Infallible,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

type Part = (Bytes, oneshot::Sender<()>);
struct ControlledUpload {
    parts: mpsc::Receiver<Part>,
    delivered: Arc<AtomicUsize>,
}
impl HttpBody for ControlledUpload {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let this = self.get_mut();
        match this.parts.poll_recv(cx) {
            Poll::Ready(Some((bytes, consumed))) => {
                this.delivered.fetch_add(1, Ordering::SeqCst);
                let _ = consumed.send(());
                Poll::Ready(Some(Ok(Frame::data(bytes))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}
async fn deliver(sender: &mpsc::Sender<Part>, bytes: Vec<u8>) {
    let (consumed, observed) = oneshot::channel();
    sender.send((Bytes::from(bytes), consumed)).await.unwrap();
    observed.await.unwrap();
}

// No sleep or transfer-rate assumption: each fragment is acknowledged when the
// application polls it, and the final body fragment/EOF are withheld explicitly.
#[tokio::test]
async fn multipart_txt_releases_database_while_receiving_and_rechecks_before_insert() {
    for change in ["none", "chapter", "session"] {
        let l = Imports::new().await;
        let book = l
            .json(
                "POST",
                "/books",
                json!({"title":"合成上传书"}),
                None,
                StatusCode::CREATED,
            )
            .await;
        let (status, context, _) = l
            .call(
                "POST",
                &format!("/books/{}/chapters", id(&book)),
                json!({"title":"合成章"}),
                None,
                Some(1),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let chapter = context["chapters"][0]["id"].as_str().unwrap();
        let text = "synthetic upload text";
        let bytes = multipart(text.as_bytes(), "utf-8");
        let start = bytes.windows(4).rposition(|w| w == b"\r\n\r\n").unwrap() + 4;
        let (prefix, rest) = bytes.split_at(start + 5);
        let (middle, tail) = rest.split_at(7);
        let (sender, parts) = mpsc::channel(1);
        let delivered = Arc::new(AtomicUsize::new(0));
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/chapters/{chapter}/sections"))
            .header("origin", "https://localhost")
            .header("cookie", &l.cookie)
            .header("x-csrf-token", &l.csrf)
            .header("if-match", "\"1\"")
            .header("content-type", "multipart/form-data; boundary=synthetic")
            .body(Body::new(ControlledUpload {
                parts,
                delivered: delivered.clone(),
            }))
            .unwrap();
        let upload = tokio::spawn(l.f.app.clone().oneshot(request));
        // The first valid multipart/text fragment has reached the body reader.
        tokio::time::timeout(Duration::from_secs(10), deliver(&sender, prefix.to_vec()))
            .await
            .unwrap();
        let (ordinary, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(
                l.json(
                    "POST",
                    "/books",
                    json!({"title":"普通并发书"}),
                    None,
                    StatusCode::CREATED
                ),
                deliver(&sender, middle.to_vec())
            )
        })
        .await
        .expect("ordinary write must complete before the upload body finishes");
        assert_eq!(ordinary["title"], "普通并发书");
        assert_eq!(delivered.load(Ordering::SeqCst), 2);
        assert!(!upload.is_finished());
        assert!(!sender.is_closed());
        let expected = match change {
            "chapter" => {
                let (status, _, headers) = l
                    .call(
                        "PATCH",
                        &format!("/chapters/{chapter}"),
                        json!({"title":"上传中改名"}),
                        None,
                        Some(1),
                        None,
                    )
                    .await;
                assert_eq!(status, StatusCode::OK);
                assert_eq!(headers["etag"], "\"2\"");
                StatusCode::PRECONDITION_FAILED
            }
            "session" => {
                l.json(
                    "POST",
                    "/auth/logout",
                    Value::Null,
                    None,
                    StatusCode::NO_CONTENT,
                )
                .await;
                StatusCode::UNAUTHORIZED
            }
            _ => StatusCode::CREATED,
        };
        tokio::time::timeout(Duration::from_secs(10), deliver(&sender, tail.to_vec()))
            .await
            .unwrap();
        drop(sender);
        let response = tokio::time::timeout(Duration::from_secs(10), upload)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), expected);
        let headers = response.headers().clone();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sections WHERE chapter_id=?")
            .bind(chapter)
            .fetch_one(&l.f.pool)
            .await
            .unwrap();
        let revisions: i64 = sqlx::query_scalar("SELECT count(*) FROM section_revisions")
            .fetch_one(&l.f.pool)
            .await
            .unwrap();
        if change == "none" {
            assert_eq!(count, 1);
            assert_eq!(revisions, 1);
            assert_eq!(headers["etag"], "\"2\"");
            assert_eq!(body["chapter_id"], chapter);
            assert_eq!(body["title"], "合成");
            assert_eq!(body["current_revision"]["origin"], "import_txt");
            let saved: String =
                sqlx::query_scalar("SELECT text FROM section_revisions WHERE section_id=?")
                    .bind(id(&body))
                    .fetch_one(&l.f.pool)
                    .await
                    .unwrap();
            assert_eq!(saved, text);
        } else {
            assert_eq!(count, 0);
            assert_eq!(revisions, 0);
            assert_eq!(
                body["error"]["code"],
                if change == "chapter" {
                    "VERSION_MISMATCH"
                } else {
                    "UNAUTHORIZED"
                }
            );
        }
        println!(
            "TXT_STREAM_CONCURRENCY {}",
            json!({"change":change,"frames_before_finish":delivered.load(Ordering::SeqCst)-1,"ordinary_write_status":201,"upload_pending_after_write":true,"upload_status":expected.as_u16(),"sections":count,"revisions":revisions})
        );
    }
}
