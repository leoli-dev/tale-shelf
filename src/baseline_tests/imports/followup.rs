use super::*;
#[tokio::test]
async fn max_file_commit_and_competing_write() {
    let l = Imports::new().await;
    let bytes = b"a";
    let long = vec!["d".repeat(230); 10].join("/");
    let files:Vec<_>=(0..3000).map(|i|json!({"rel_path":format!("{long}/{i}.txt"),"title":format!("节{i}"),"byte_size":1,"sha256":hash(bytes)})).collect();
    let manifest = json!({"book_title":"最大文件合成书","chapters":[{"title":"章","files":files}]});
    assert!(manifest.to_string().len() > 6 * 1024 * 1024);
    let i = l
        .json(
            "POST",
            "/imports",
            manifest,
            Some("max-file-create-key"),
            StatusCode::CREATED,
        )
        .await;
    for idx in 0..3000 {
        let (s, _, _) = l
            .call(
                "PUT",
                &format!("/imports/{}/files/{idx}", id(&i)),
                Value::Null,
                None,
                None,
                Some(("application/octet-stream", bytes.to_vec())),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
    }
    let start = std::time::Instant::now();
    let competing = async {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let t = std::time::Instant::now();
        let book = l
            .json(
                "POST",
                "/books",
                json!({"title":"并发普通写入"}),
                None,
                StatusCode::CREATED,
            )
            .await;
        (book, t.elapsed().as_millis())
    };
    let (book, (_, write_ms)) =
        tokio::join!(l.commit(id(&i), false, "max-file-commit-key"), competing);
    let elapsed = start.elapsed().as_millis();
    assert_eq!(
        book["chapters"][0]["sections"].as_array().unwrap().len(),
        3000
    );
    assert_eq!(book["chapters"][0]["version"], 3001);
    let stats=sqlx::query("SELECT count(*) AS n,min(position) AS lo,max(position) AS hi,sum(position) AS total FROM sections").fetch_one(&l.f.pool).await.unwrap();
    assert_eq!(stats.get::<i64, _>("n"), 3000);
    assert_eq!(stats.get::<i64, _>("lo"), 0);
    assert_eq!(stats.get::<i64, _>("hi"), 2999);
    assert_eq!(stats.get::<i64, _>("total"), 4_498_500);
    let revisions: i64 = sqlx::query_scalar("SELECT count(*) FROM section_revisions")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(revisions, 3000);
    println!(
        "MAX_IMPORT {}",
        json!({"files":3000,"sections":3000,"revisions":revisions,"commit_and_write_ms":elapsed,"competing_write_ms":write_ms,"competing_write_status":201})
    );
    l.json(
        "DELETE",
        &format!("/imports/{}", id(&i)),
        Value::Null,
        None,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.f.files.drain_deletions(&l.f.pool).await.unwrap();
    assert!(!l
        .f
        .files
        .resolve(&format!("tmp/imports/{}", id(&i)))
        .unwrap()
        .exists());
}
#[tokio::test]
async fn staged_metadata_lists_paginate_without_returning_bodies() {
    let l = Imports::new().await;
    let raw = "正文".repeat(200000);
    let i = l.create(raw.as_bytes()).await;
    l.upload(id(&i), raw.as_bytes()).await;
    l.json(
        "POST",
        "/imports",
        manifest(b"abc"),
        Some("page-second-import"),
        StatusCode::CREATED,
    )
    .await;
    let first = l
        .json("GET", "/imports?limit=1", Value::Null, None, StatusCode::OK)
        .await;
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert!(first.to_string().len() < 2000);
    assert!(first["items"][0].get("files").is_none());
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = l
        .json(
            "GET",
            &format!("/imports?limit=1&cursor={cursor}"),
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    assert!(second["next_cursor"].is_null());
    let detail = l
        .json(
            "GET",
            &format!("/imports/{}", id(&i)),
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    assert!(detail["files"][0].get("text").is_none());
    assert_eq!(detail["files"][0]["char_count"], 400000);
    assert!(detail.to_string().len() < 3000);
}
#[tokio::test]
async fn import_request_envelopes_and_retained_decode_reasons() {
    let l = Imports::new().await;
    let i = l.create(b"abc").await;
    for size in [5 * 1024 * 1024, 5 * 1024 * 1024 + 1, 6 * 1024 * 1024 + 1] {
        let (s, b, _) = l
            .call(
                "PUT",
                &format!("/imports/{}/files/0", id(&i)),
                Value::Null,
                None,
                None,
                Some(("application/octet-stream", vec![b'a'; size])),
            )
            .await;
        assert_eq!(
            s,
            if size == 5 * 1024 * 1024 {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::PAYLOAD_TOO_LARGE
            }
        );
        assert_eq!(
            b["error"]["code"],
            if size == 5 * 1024 * 1024 {
                "CONTENT_MISMATCH"
            } else {
                "FILE_TOO_LARGE"
            }
        );
    }
    let mut body = multipart(b"abc", "auto");
    let end = body.len() - b"--synthetic--\r\n".len();
    body.splice(
        end..end,
        b"--synthetic\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nextra\r\n"
            .iter()
            .copied(),
    );
    assert_eq!(
        l.call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some(("multipart/form-data; boundary=synthetic", body))
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for size in [
        5 * 1024 * 1024,
        5 * 1024 * 1024 + 1,
        5 * 1024 * 1024 + 64 * 1024 + 1,
    ] {
        let (s, b, _) = l
            .call(
                "POST",
                "/imports/decode-preview",
                Value::Null,
                None,
                None,
                Some((
                    "multipart/form-data; boundary=synthetic",
                    multipart(&vec![b'a'; size], "utf-8"),
                )),
            )
            .await;
        assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(b["error"]["code"].is_string());
    }
    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/imports")
        .header("content-type", "application/json")
        .header("origin", "https://localhost")
        .header("cookie", &l.cookie)
        .header("x-csrf-token", &l.csrf)
        .body(Body::from(vec![b' '; 32 * 1024 * 1024 + 1]))
        .unwrap();
    let response = l.f.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let b: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(b["error"]["code"], "PAYLOAD_TOO_LARGE");
    let bad = l
        .json(
            "POST",
            "/imports",
            manifest(&[0xff]),
            Some("decode-reason-create"),
            StatusCode::CREATED,
        )
        .await;
    let (s, f, _) = l
        .call(
            "PUT",
            &format!("/imports/{}/files/0?encoding=utf-8", id(&bad)),
            Value::Null,
            None,
            None,
            Some(("application/octet-stream", vec![0xff])),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(f["error_code"], "INVALID_ENCODING");
    l.json(
        "PATCH",
        &format!("/imports/{}/files/0", id(&bad)),
        json!({"encoding":"utf-16le"}),
        None,
        StatusCode::OK,
    )
    .await;
    let large = "a".repeat(500002);
    let big = l
        .json(
            "POST",
            "/imports",
            manifest(large.as_bytes()),
            Some("size-reason-create"),
            StatusCode::CREATED,
        )
        .await;
    let (_, f, _) = l.upload(id(&big), large.as_bytes()).await;
    assert_eq!(f["error_code"], "SECTION_TOO_LARGE");
    let e = l
        .json(
            "PATCH",
            &format!("/imports/{}/files/0", id(&big)),
            json!({"encoding":"big5"}),
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(e["status"], "failed");
    assert_eq!(e["error_code"], "SECTION_TOO_LARGE");
    assert_eq!(
        std::fs::read(
            l.f.files
                .resolve(&format!("tmp/imports/{}/0", id(&big)))
                .unwrap()
        )
        .unwrap(),
        large.as_bytes()
    );
    let recovered = l
        .json(
            "PATCH",
            &format!("/imports/{}/files/0", id(&big)),
            json!({"encoding":"utf-16le"}),
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(recovered["status"], "ready");
    assert_eq!(recovered["char_count"], 250001);
    assert_eq!(
        std::fs::read(
            l.f.files
                .resolve(&format!("tmp/imports/{}/0", id(&big)))
                .unwrap()
        )
        .unwrap(),
        large.as_bytes()
    );
}

#[tokio::test]
async fn retained_ready_recoding_preserves_raw_and_checks_commit_readiness() {
    let l = Imports::new().await;
    let bytes = b"\xc1\x63\xc5\xe9";
    let i = l.create(bytes).await;
    let path = format!("/imports/{}/files/0", id(&i));
    let missing = l
        .json(
            "PATCH",
            &path,
            json!({"encoding":"big5"}),
            None,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert_eq!(missing["error"]["code"], "UPLOAD_REQUIRED");
    l.upload(id(&i), bytes).await;
    let ready = l
        .json(
            "PATCH",
            &path,
            json!({"encoding":"big5"}),
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(ready["status"], "ready");
    let rejected = l
        .json(
            "PATCH",
            &path,
            json!({"encoding":"utf-8"}),
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(rejected["status"], "failed");
    assert_eq!(rejected["error_code"], "INVALID_ENCODING");
    assert_eq!(
        std::fs::read(
            l.f.files
                .resolve(&format!("tmp/imports/{}/0", id(&i)))
                .unwrap()
        )
        .unwrap(),
        bytes
    );
    l.json(
        "POST",
        &format!("/imports/{}/commit", id(&i)),
        json!({"skip_failed":false}),
        Some("recode-unready-commit"),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    let corrected = l
        .json(
            "PATCH",
            &path,
            json!({"encoding":"utf-16be"}),
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(corrected["status"], "ready");
    assert_eq!(corrected["encoding"], "utf-16be");
    l.json(
        "PATCH",
        &format!("/imports/{}/files/100", id(&i)),
        json!({"encoding":"big5"}),
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
    l.commit(id(&i), false, "recode-ready-commit").await;
    l.json(
        "PATCH",
        &path,
        json!({"encoding":"big5"}),
        None,
        StatusCode::CONFLICT,
    )
    .await;
    l.json(
        "PATCH",
        &format!("/imports/{}/files/100", id(&i)),
        json!({"encoding":"big5"}),
        None,
        StatusCode::CONFLICT,
    )
    .await;
    l.json(
        "PATCH",
        "/imports/missing/files/0",
        json!({"encoding":"big5"}),
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
}
