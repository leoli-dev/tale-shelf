use super::*;
#[tokio::test]
async fn import_preview_and_saved_text_apply_bom_normalization_once() {
    let l = Imports::new().await;
    let bytes = "\u{feff}\u{feff}\u{feff}正文\r\n".as_bytes();
    let (_, preview, _) = l
        .call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(bytes, "utf-8"),
            )),
        )
        .await;
    assert_eq!(preview["text"], "\u{feff}正文\n");
    let i = l.create(bytes).await;
    l.upload(id(&i), bytes).await;
    let b = l.commit(id(&i), false, "bom-commit-key").await;
    let section = b["chapters"][0]["sections"][0]["id"].as_str().unwrap();
    let saved = l
        .json(
            "GET",
            &format!("/sections/{section}/text"),
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(saved["text"], preview["text"]);
}
#[tokio::test]
async fn import_validation_csrf_missing_files_and_delete_cleanup() {
    let l = Imports::new().await;
    let mut body = manifest(b"abc");
    body["chapters"][0]["files"][0]["rel_path"] = json!("../escape.txt");
    l.json(
        "POST",
        "/imports",
        body,
        Some("bad-path-key"),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    for (field, value) in [
        ("byte_size", json!(0)),
        ("byte_size", json!(5242881)),
        ("sha256", json!("ABC")),
        ("title", json!("")),
    ] {
        let mut body = manifest(b"abc");
        body["chapters"][0]["files"][0][field] = value;
        l.json(
            "POST",
            "/imports",
            body,
            Some("bad-manifest-key"),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let i = l.create(b"abc").await;
    let path = format!("/imports/{}/files/0", id(&i));
    l.json(
        "PATCH",
        &path,
        json!({"encoding":"latin1"}),
        None,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    l.json(
        "PATCH",
        &path,
        json!({"encoding":"utf-8"}),
        None,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(
        l.call(
            "PUT",
            &format!("/imports/{}/files/9", id(&i)),
            Value::Null,
            None,
            None,
            Some(("application/octet-stream", b"abc".to_vec()))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    l.upload(id(&i), b"abc").await;
    let raw = format!("tmp/imports/{}/0", id(&i));
    assert!(l.f.files.resolve(&raw).unwrap().exists());
    l.json(
        "DELETE",
        &format!("/imports/{}", id(&i)),
        Value::Null,
        None,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.f.files.drain_deletions(&l.f.pool).await.unwrap();
    assert!(!l.f.files.resolve(&raw).unwrap().exists());
    let i = l
        .json(
            "POST",
            "/imports",
            manifest(b"abc"),
            Some("csrf-manifest-key"),
            StatusCode::CREATED,
        )
        .await;
    for (method, path, body) in [
        ("POST", "/imports".into(), manifest(b"abc")),
        (
            "POST",
            format!("/imports/{}/commit", id(&i)),
            json!({"skip_failed":true}),
        ),
        (
            "PATCH",
            format!("/imports/{}/files/0", id(&i)),
            json!({"encoding":"utf-8"}),
        ),
        ("PUT", format!("/imports/{}/files/0", id(&i)), Value::Null),
        ("DELETE", format!("/imports/{}", id(&i)), Value::Null),
        ("POST", "/imports/decode-preview".into(), Value::Null),
    ] {
        let r = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &l.cookie)
            .header("content-type", "application/json")
            .header("idempotency-key", "csrf-absent-key")
            .body(Body::from(body.to_string()))
            .unwrap();
        assert_eq!(
            l.f.app.clone().oneshot(r).await.unwrap().status(),
            StatusCode::FORBIDDEN,
            "{method} {path}"
        );
    }
    let (s, error, _) = l
        .call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((
                "multipart/form-data; boundary=synthetic",
                b"invalid multipart".to_vec(),
            )),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"]["code"], "INVALID_MULTIPART");
}
#[tokio::test]
async fn import_failed_decode_manual_encoding_and_parent_cascade() {
    let l = Imports::new().await;
    let i = l.create(&[0xff]).await;
    let (s, f, _) = l
        .call(
            "PUT",
            &format!("/imports/{}/files/0?encoding=utf-8", id(&i)),
            Value::Null,
            None,
            None,
            Some(("application/octet-stream", vec![0xff])),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(f["status"], "failed");
    // A row deleted by a target-book cascade still queues its raw upload.
    let b = l
        .json(
            "POST",
            "/books",
            json!({"title":"目标"}),
            None,
            StatusCode::CREATED,
        )
        .await;
    let mut m = manifest(b"abc");
    m.as_object_mut().unwrap().remove("book_title");
    m["target_book_id"] = b["id"].clone();
    let i = l
        .json(
            "POST",
            "/imports",
            m,
            Some("cascade-create-key"),
            StatusCode::CREATED,
        )
        .await;
    l.upload(id(&i), b"abc").await;
    let (s, _, _) = l
        .call(
            "DELETE",
            &format!("/books/{}", id(&b)),
            Value::Null,
            None,
            Some(1),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = l
        .call(
            "DELETE",
            &format!("/trash/books/{}", id(&b)),
            Value::Null,
            None,
            Some(2),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    l.json(
        "GET",
        &format!("/imports/{}", id(&i)),
        Value::Null,
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
    l.f.files.drain_deletions(&l.f.pool).await.unwrap();
    assert!(!l
        .f
        .files
        .resolve(&format!("tmp/imports/{}/0", id(&i)))
        .unwrap()
        .exists());
}
