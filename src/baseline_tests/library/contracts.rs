use super::*;

#[tokio::test]
async fn export_contract_fixtures_library() {
    let (l, b, s) = populated().await;
    l.ok(
        "GET",
        &format!("/books/{}/resume", sid(&b)),
        None,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "GET",
        "/me/resume",
        None,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "PUT",
        &format!("/books/{}/reading-progress", sid(&b)),
        None,
        json!({"section_id":sid(&s),"revision_id":revision(&s),"char_offset":1,"client_ts_ms":1}),
        StatusCode::OK,
    )
    .await;
    let resume = l
        .ok("GET", "/me/resume", None, Value::Null, StatusCode::OK)
        .await;
    assert_eq!(
        l.ok(
            "GET",
            &format!("/books/{}/resume", sid(&b)),
            None,
            Value::Null,
            StatusCode::OK
        )
        .await,
        resume
    );
    l.get_section(sid(&s)).await;
    let book = sid(&b).to_owned();
    let chap = sid(chapter(&b, 0)).to_owned();
    let sec = sid(&s).to_owned();
    for path in [
        "/books?limit=abc".into(),
        "/trash/books?limit=abc".into(),
        format!("/sections/{sec}/revisions?limit=abc"),
        format!("/sections/{sec}/text?unknown=1"),
        format!("/books/{book}/cover?v=abc"),
    ] {
        let (status, error, _) = l.request("GET", &path, None, Value::Null).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["error"]["code"], "INVALID_QUERY");
    }
    for content_type in [
        "multipart/form-data",
        "multipart/form-data; boundary=synthetic",
    ] {
        let (status, error, _) = l
            .malformed_upload(&format!("/books/{book}/cover"), content_type, version(&b))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["error"]["code"], "INVALID_MULTIPART");
    }
    for (method, path, body) in [
        ("DELETE", format!("/sections/{sec}"), Value::Null),
        (
            "POST",
            format!("/sections/{sec}/move"),
            json!({"target_chapter_id":chap,"target_chapter_version":2}),
        ),
    ] {
        for (query, status) in [
            ("".into(), StatusCode::PRECONDITION_REQUIRED),
            (
                "?expected_chapter_id=invalid".into(),
                StatusCode::BAD_REQUEST,
            ),
            (
                format!("?expected_chapter_id={}", uuid::Uuid::new_v4()),
                StatusCode::PRECONDITION_FAILED,
            ),
        ] {
            assert_eq!(
                l.request(method, &format!("{path}{query}"), Some(2), body.clone())
                    .await
                    .0,
                status
            );
        }
    }
    let mut dto = json!({"BookDetail":b,"ChapterDetail":chapter(&b,0),"SectionSummary":chapter(&b,0)["sections"][0],"SectionDetail":s,"CurrentRevision":s["current_revision"]});
    let second = l.section(chapter(&b, 0), "第二节", "第二稿").await;
    dto["SectionNeighbor"] = second["prev"].clone();
    let p = l
        .ok("GET", "/books", None, Value::Null, StatusCode::OK)
        .await;
    dto["Resume"] = resume;
    dto["BookList"] = p.clone();
    dto["BookSummary"] = p["items"][0].clone();
    let text = l
        .ok(
            "GET",
            &format!("/sections/{sec}/text"),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    dto["SectionText"] = text;
    let updated = l
        .ok(
            "POST",
            &format!("/sections/{sec}/revisions"),
            None,
            json!({"base_revision_id":revision(&s),"text":"新稿"}),
            StatusCode::CREATED,
        )
        .await;
    let (status, conflict, _) = l
        .request(
            "POST",
            &format!("/sections/{sec}/revisions"),
            None,
            json!({"base_revision_id":revision(&s),"text":"冲突"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    dto["RevisionConflict"] = conflict;
    l.ok(
        "POST",
        &format!("/sections/{sec}/revisions/{}/restore", revision(&s)),
        None,
        json!({"base_revision_id":revision(&updated)}),
        StatusCode::CREATED,
    )
    .await;
    let list = l
        .ok(
            "GET",
            &format!("/sections/{sec}/revisions"),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    dto["RevisionList"] = list.clone();
    dto["RevisionSummary"] = list["items"][0].clone();
    l.ok(
        "PATCH",
        &format!("/sections/{sec}"),
        Some(3),
        json!({"title":"改节名"}),
        StatusCode::OK,
    )
    .await;
    l.ok(
        "PATCH",
        &format!("/chapters/{chap}"),
        Some(3),
        json!({"title":"改章名"}),
        StatusCode::OK,
    )
    .await;
    l.ok(
        "PUT",
        &format!("/chapters/{chap}/section-order"),
        Some(4),
        json!({"section_ids":[sid(&second),sec]}),
        StatusCode::OK,
    )
    .await;
    let b = l.get_book(&book).await;
    let b = l.chapter(&b, "目标").await;
    let target = sid(chapter(&b, 1));
    let b = l
        .ok(
            "POST",
            &format!("/sections/{sec}/move?expected_chapter_id={chap}"),
            Some(5),
            json!({"target_chapter_id":target,"target_chapter_version":1}),
            StatusCode::OK,
        )
        .await;
    let b = l
        .ok(
            "PUT",
            &format!("/books/{book}/chapter-order"),
            Some(version(&b)),
            json!({"chapter_ids":[sid(chapter(&b,1)),sid(chapter(&b,0))]}),
            StatusCode::OK,
        )
        .await;
    for (etag, status) in [
        (None, StatusCode::PRECONDITION_REQUIRED),
        (Some(99), StatusCode::PRECONDITION_FAILED),
    ] {
        assert_eq!(
            l.request(
                "PATCH",
                &format!("/books/{book}"),
                etag,
                json!({"title":"改"})
            )
            .await
            .0,
            status
        );
    }
    let b = l
        .ok(
            "PATCH",
            &format!("/books/{book}"),
            Some(version(&b)),
            json!({"title":"改书名"}),
            StatusCode::OK,
        )
        .await;
    let (status, b, _) = l.upload(&book, version(&b), &png()).await;
    assert_eq!(status, StatusCode::OK);
    l.ok(
        "GET",
        b["cover_url"]
            .as_str()
            .unwrap()
            .strip_prefix("/api/v1")
            .unwrap(),
        None,
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let b = l
        .ok(
            "DELETE",
            &format!("/books/{book}/cover"),
            Some(version(&b)),
            Value::Null,
            StatusCode::OK,
        )
        .await;
    let (status, b, _) = l.upload(&book, version(&b), &png()).await;
    assert_eq!(status, StatusCode::OK);
    let retained_url = b["cover_url"]
        .as_str()
        .unwrap()
        .strip_prefix("/api/v1")
        .unwrap();
    l.ok(
        "DELETE",
        &format!(
            "/sections/{sec}?expected_chapter_id={}",
            sid(chapter(&b, 0))
        ),
        Some(2),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "DELETE",
        &format!("/chapters/{chap}"),
        Some(version(&b)),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "DELETE",
        &format!("/books/{book}"),
        Some(version(&b) + 1),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let trash = l
        .ok("GET", "/trash/books", None, Value::Null, StatusCode::OK)
        .await;
    dto["TrashBookList"] = trash.clone();
    dto["TrashBook"] = trash["items"][0].clone();
    let v = version(&trash["items"][0]);
    l.ok("GET", retained_url, None, Value::Null, StatusCode::OK)
        .await;
    l.ok(
        "POST",
        &format!("/trash/books/{book}/restore"),
        Some(v),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok("GET", retained_url, None, Value::Null, StatusCode::OK)
        .await;
    l.ok(
        "DELETE",
        &format!("/books/{book}"),
        Some(v + 1),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "DELETE",
        &format!("/trash/books/{book}"),
        Some(v + 2),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "DELETE",
        "/trash/books",
        None,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let extra = super::followup::destination_precedence_scenario().await;
        l.records.lock().unwrap().extend(extra);
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(
            parent.join("library-dto.json"),
            serde_json::to_vec_pretty(&dto).unwrap(),
        )
        .unwrap();
        std::fs::write(
            parent.join("library-wire.json"),
            serde_json::to_vec_pretty(&*l.records.lock().unwrap()).unwrap(),
        )
        .unwrap();
    }
}
