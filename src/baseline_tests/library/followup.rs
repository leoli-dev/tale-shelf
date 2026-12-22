use super::*;

#[tokio::test]
async fn move_destination_scope_precedes_stale_source_conditions() {
    destination_precedence_scenario().await;
}

pub(super) async fn destination_precedence_scenario() -> Vec<Value> {
    let (l, b, s) = populated().await;
    let source = sid(chapter(&b, 0));
    let section = sid(&s);
    let(_,partner,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&partner))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("partner", "synthetic-user-password").await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let (status, foreign, _) = l
        .as_user(
            "POST",
            "/books",
            None,
            json!({"title":"家人的书"}),
            &cookie,
            csrf,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, foreign, _) = l
        .as_user(
            "POST",
            &format!("/books/{}/chapters", sid(&foreign)),
            Some(1),
            json!({"title":"家人的章"}),
            &cookie,
            csrf,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let other = l.book("其他书").await;
    let other = l.chapter(&other, "其他书章").await;
    let trash = l.book("回收站书").await;
    let trash = l.chapter(&trash, "回收站章").await;
    l.ok(
        "DELETE",
        &format!("/books/{}", sid(&trash)),
        Some(version(&trash)),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let missing = uuid::Uuid::new_v4().to_string();
    let stale_parent = uuid::Uuid::new_v4().to_string();
    let before_history = l
        .ok(
            "GET",
            &format!("/sections/{section}/revisions"),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    for target in [
        sid(chapter(&foreign, 0)),
        sid(chapter(&other, 0)),
        sid(chapter(&trash, 0)),
        &missing,
    ] {
        for (expected, v) in [(source, Some(1)), (stale_parent.as_str(), Some(2))] {
            let (status, error, _) = l
                .request(
                    "POST",
                    &format!("/sections/{section}/move?expected_chapter_id={expected}"),
                    v,
                    json!({"target_chapter_id":target,"target_chapter_version":1}),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(
                error,
                json!({"error":{"code":"NOT_FOUND","message":"资源不存在"}})
            );
        }
    }
    for (expected, v, target_v, status) in [
        (Some(source), Some(1), 2, StatusCode::PRECONDITION_FAILED),
        (
            Some(stale_parent.as_str()),
            Some(2),
            2,
            StatusCode::PRECONDITION_FAILED,
        ),
        (Some(source), Some(2), 1, StatusCode::PRECONDITION_FAILED),
        (None, Some(2), 2, StatusCode::PRECONDITION_REQUIRED),
        (Some(source), None, 2, StatusCode::PRECONDITION_REQUIRED),
    ] {
        let query = expected
            .map(|id| format!("?expected_chapter_id={id}"))
            .unwrap_or_default();
        assert_eq!(
            l.request(
                "POST",
                &format!("/sections/{section}/move{query}"),
                v,
                json!({"target_chapter_id":source,"target_chapter_version":target_v})
            )
            .await
            .0,
            status
        );
    }
    assert_eq!(l.get_book(sid(&b)).await, b);
    assert_eq!(l.get_section(section).await, s);
    assert_eq!(
        l.ok(
            "GET",
            &format!("/sections/{section}/revisions"),
            None,
            Value::Null,
            StatusCode::OK
        )
        .await,
        before_history
    );
    let moved = l
        .ok(
            "POST",
            &format!("/sections/{section}/move?expected_chapter_id={source}"),
            Some(2),
            json!({"target_chapter_id":source,"target_chapter_version":2}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(chapter(&moved, 0)["version"], 3);
    let records = l.records.lock().unwrap().clone();
    records
}

// Two ordinary clients retain chapter A/version 4 while another moves the
// section to B, whose new version is also 4. The numeric tag alone is ambiguous.
async fn moved_section() -> (Library, Value, Value, String, String, String) {
    let (l, b, s) = populated().await;
    let source = sid(chapter(&b, 0)).to_owned();
    l.ok(
        "PATCH",
        &format!("/chapters/{source}"),
        Some(2),
        json!({"title":"源章一"}),
        StatusCode::OK,
    )
    .await;
    let b = l
        .ok(
            "PATCH",
            &format!("/chapters/{source}"),
            Some(3),
            json!({"title":"源章二"}),
            StatusCode::OK,
        )
        .await;
    let b = l.chapter(&b, "目标章").await;
    let target = sid(chapter(&b, 1)).to_owned();
    l.ok(
        "PATCH",
        &format!("/chapters/{target}"),
        Some(1),
        json!({"title":"目标章一"}),
        StatusCode::OK,
    )
    .await;
    let b = l
        .ok(
            "PATCH",
            &format!("/chapters/{target}"),
            Some(2),
            json!({"title":"目标章二"}),
            StatusCode::OK,
        )
        .await;
    let b = l.chapter(&b, "第三章").await;
    let third = sid(chapter(&b, 2)).to_owned();
    let s = l
        .ok(
            "POST",
            &format!("/sections/{}/revisions", sid(&s)),
            None,
            json!({"base_revision_id":revision(&s),"text":"第二版正文"}),
            StatusCode::CREATED,
        )
        .await;
    let b = l
        .ok(
            "POST",
            &format!("/sections/{}/move?expected_chapter_id={source}", sid(&s)),
            Some(4),
            json!({"target_chapter_id":target,"target_chapter_version":3}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(chapter(&b, 1)["version"], 4);
    (l, b, s, source, target, third)
}
#[tokio::test]
async fn stale_parent_delete_and_move_preserve_section_history() {
    let (l, b, s, source, target, third) = moved_section().await;
    let delete_path = format!("/sections/{}?expected_chapter_id={source}", sid(&s));
    let move_path = format!("/sections/{}/move?expected_chapter_id={source}", sid(&s));
    let (stale_delete, stale_move) = tokio::join!(
        l.request("DELETE", &delete_path, Some(4), Value::Null),
        l.request(
            "POST",
            &move_path,
            Some(4),
            json!({"target_chapter_id":third,"target_chapter_version":1})
        )
    );
    for (status, error, _) in [stale_delete, stale_move] {
        assert_eq!(status, StatusCode::PRECONDITION_FAILED);
        assert_eq!(error["error"]["code"], "VERSION_MISMATCH");
    }
    let current = l.get_section(sid(&s)).await;
    assert_eq!(current["chapter_id"], target);
    assert_eq!(current["current_revision"], s["current_revision"]);
    assert_eq!(l.get_book(sid(&b)).await, b);
    let list = l
        .ok(
            "GET",
            &format!("/sections/{}/revisions", sid(&s)),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    l.ok(
        "POST",
        &format!("/sections/{}/move?expected_chapter_id={target}", sid(&s)),
        Some(4),
        json!({"target_chapter_id":third,"target_chapter_version":1}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        l.get_section(sid(&s)).await["current_revision"],
        s["current_revision"]
    );
    l.ok(
        "DELETE",
        &format!("/sections/{}?expected_chapter_id={third}", sid(&s)),
        Some(2),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    super::operations::assert_gone(&l, &s).await;
}
#[tokio::test]
async fn expected_parent_precondition_shapes_and_visibility() {
    let (l, b, s) = populated().await;
    let sec = sid(&s);
    let chap = sid(chapter(&b, 0));
    for (method, path, body) in [
        ("DELETE", format!("/sections/{sec}"), Value::Null),
        (
            "POST",
            format!("/sections/{sec}/move"),
            json!({"target_chapter_id":chap,"target_chapter_version":2}),
        ),
    ] {
        for (query, etag, status, code) in [
            (
                "".into(),
                Some(2),
                StatusCode::PRECONDITION_REQUIRED,
                "PRECONDITION_REQUIRED",
            ),
            (
                format!("?expected_chapter_id={chap}"),
                None,
                StatusCode::PRECONDITION_REQUIRED,
                "PRECONDITION_REQUIRED",
            ),
            (
                "?expected_chapter_id=invalid".into(),
                Some(2),
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY",
            ),
            (
                format!("?expected_chapter_id={chap}"),
                Some(1),
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
            ),
            (
                format!("?expected_chapter_id={}", uuid::Uuid::new_v4()),
                Some(2),
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
            ),
        ] {
            let (status_actual, error, _) = l
                .request(method, &format!("{path}{query}"), etag, body.clone())
                .await;
            assert_eq!(status_actual, status);
            assert_eq!(error["error"]["code"], code);
        }
        let missing = path.replace(sec, &uuid::Uuid::new_v4().to_string());
        let (_, missing_error, _) = l
            .request(
                method,
                &format!("{missing}?expected_chapter_id={chap}"),
                Some(2),
                body.clone(),
            )
            .await;
        assert_eq!(
            missing_error,
            json!({"error":{"code":"NOT_FOUND","message":"资源不存在"}})
        );
    }
}
#[tokio::test]
async fn retained_cover_owner_read_trash_restore_purge() {
    let (l, b, s) = populated().await;
    let (status, b, _) = l.upload(sid(&b), version(&b), &png()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        l.upload(&uuid::Uuid::new_v4().to_string(), 1, &png())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let id = sid(&b);
    let url = b["cover_url"]
        .as_str()
        .unwrap()
        .strip_prefix("/api/v1")
        .unwrap();
    let(_,partner,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&partner))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("partner", "synthetic-user-password").await;
    let csrf = session["csrf_token"].as_str().unwrap();
    for stage in 0..3 {
        let (status, _, h) = l.request("GET", url, None, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h["cache-control"], "private, max-age=31536000, immutable");
        let (status, foreign, _) = l
            .as_user("GET", url, None, Value::Null, &cookie, csrf, None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let missing_url = format!("/books/{}/cover", uuid::Uuid::new_v4());
        let (status, missing, _) = l.request("GET", &missing_url, None, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(foreign, missing);
        if stage == 0 {
            l.ok(
                "DELETE",
                &format!("/books/{id}"),
                Some(version(&b)),
                Value::Null,
                StatusCode::NO_CONTENT,
            )
            .await;
            let trash = l
                .ok("GET", "/trash/books", None, Value::Null, StatusCode::OK)
                .await;
            assert_eq!(trash["items"][0]["cover_url"], b["cover_url"]);
            for (method, path, body) in [
                ("DELETE", format!("/books/{id}/cover"), Value::Null),
                ("GET", format!("/sections/{}", sid(&s)), Value::Null),
                (
                    "GET",
                    format!("/sections/{}/revisions", sid(&s)),
                    Value::Null,
                ),
            ] {
                assert_eq!(
                    l.request(method, &path, Some(version(&b) + 1), body)
                        .await
                        .0,
                    StatusCode::NOT_FOUND
                );
            }
            assert_eq!(
                l.upload(id, version(&b) + 1, &png()).await.0,
                StatusCode::NOT_FOUND
            );
        } else if stage == 1 {
            l.ok(
                "POST",
                &format!("/trash/books/{id}/restore"),
                Some(version(&b) + 1),
                Value::Null,
                StatusCode::NO_CONTENT,
            )
            .await;
        }
    }
    l.ok(
        "DELETE",
        &format!("/books/{id}"),
        Some(version(&b) + 2),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "DELETE",
        &format!("/trash/books/{id}"),
        Some(version(&b) + 3),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_eq!(
        l.request("GET", url, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        l.f.files.drain_deletions(&l.f.pool).await.unwrap().removed,
        1
    );
}
#[tokio::test]
async fn query_multipart_errors_and_disappearing_cover() {
    let (l, b, s) = populated().await;
    for path in [
        "/books?limit=abc".into(),
        "/trash/books?limit=abc".into(),
        format!("/sections/{}/revisions?limit=abc", sid(&s)),
        format!("/sections/{}/text?unexpected=1", sid(&s)),
        format!("/books/{}/cover?v=abc", sid(&b)),
        "/trash/books?q=ignored".into(),
        format!("/sections/{}/revisions?q=ignored", sid(&s)),
    ] {
        let (status, error, _) = l.request("GET", &path, None, Value::Null).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(error["error"]["code"], "INVALID_QUERY");
    }
    for content_type in [
        "multipart/form-data",
        "multipart/form-data; boundary=synthetic",
        "application/json",
    ] {
        let (status, error, _) = l
            .malformed_upload(
                &format!("/books/{}/cover", sid(&b)),
                content_type,
                version(&b),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["error"]["code"], "INVALID_MULTIPART");
    }
    let (status, b, _) = l.upload(sid(&b), version(&b), &png()).await;
    assert_eq!(status, StatusCode::OK);
    let path: String = sqlx::query_scalar("SELECT cover_path FROM books WHERE id=?")
        .bind(sid(&b))
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    let physical = l.f.files.resolve(&path).unwrap();
    std::fs::remove_file(&physical).unwrap();
    let url = b["cover_url"]
        .as_str()
        .unwrap()
        .strip_prefix("/api/v1")
        .unwrap();
    assert_eq!(
        l.request("GET", url, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    std::fs::create_dir(&physical).unwrap();
    assert_eq!(
        l.request("GET", url, None, Value::Null).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
}
