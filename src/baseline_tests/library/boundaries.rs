use super::*;

#[tokio::test]
async fn preconditions_and_validation_all_mutations() {
    let (l, b, s) = populated().await;
    let book = sid(&b);
    let chap = sid(chapter(&b, 0));
    let sec = sid(&s);
    let routes = vec![
        ("PATCH", format!("/books/{book}"), json!({"title":"新名"})),
        ("DELETE", format!("/books/{book}"), Value::Null),
        ("DELETE", format!("/books/{book}/cover"), Value::Null),
        (
            "POST",
            format!("/books/{book}/chapters"),
            json!({"title":"章"}),
        ),
        (
            "PUT",
            format!("/books/{book}/chapter-order"),
            json!({"chapter_ids":[chap]}),
        ),
        (
            "PATCH",
            format!("/chapters/{chap}"),
            json!({"title":"新章"}),
        ),
        ("DELETE", format!("/chapters/{chap}"), Value::Null),
        (
            "POST",
            format!("/chapters/{chap}/sections"),
            json!({"title":"节","text":"内容"}),
        ),
        (
            "PUT",
            format!("/chapters/{chap}/section-order"),
            json!({"section_ids":[sec]}),
        ),
        ("PATCH", format!("/sections/{sec}"), json!({"title":"新节"})),
        (
            "DELETE",
            format!("/sections/{sec}?expected_chapter_id={chap}"),
            Value::Null,
        ),
        (
            "POST",
            format!("/sections/{sec}/move?expected_chapter_id={chap}"),
            json!({"target_chapter_id":chap,"target_chapter_version":2}),
        ),
    ];
    for (method, path, body) in &routes {
        for (v, status, code) in [
            (
                None,
                StatusCode::PRECONDITION_REQUIRED,
                "PRECONDITION_REQUIRED",
            ),
            (
                Some(99),
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
            ),
        ] {
            let (actual, b, _) = l.request(method, path, v, body.clone()).await;
            assert_eq!(actual, status, "{method} {path}: {b}");
            assert_eq!(b["error"]["code"], code);
        }
        assert_eq!(
            l.as_user(method, path, Some(1), body.clone(), &l.cookie, "", None)
                .await
                .0,
            StatusCode::FORBIDDEN,
            "{method} {path}"
        );
    }
    for (method, path, v, body) in [
        ("PATCH", format!("/chapters/{chap}"), 2, json!({"title":""})),
        (
            "PATCH",
            format!("/sections/{sec}"),
            1,
            json!({"title":"字".repeat(201)}),
        ),
        (
            "POST",
            format!("/books/{book}/chapters"),
            2,
            json!({"title":"章","position":2}),
        ),
        (
            "POST",
            format!("/chapters/{chap}/sections"),
            2,
            json!({"title":"节","text":"内容","position":-1}),
        ),
    ] {
        assert_eq!(
            l.request(method, &path, Some(v), body).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    for ids in [
        json!([]),
        json!([sec, sec]),
        json!([uuid::Uuid::new_v4().to_string()]),
    ] {
        let (status, error, _) = l
            .request(
                "PUT",
                &format!("/chapters/{chap}/section-order"),
                Some(2),
                json!({"section_ids":ids}),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error["error"]["code"], "ORDER_MISMATCH");
    }
    let missing = uuid::Uuid::new_v4();
    assert_eq!(
        l.request(
            "GET",
            &format!("/sections/{sec}/text?revision_id={missing}"),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        l.request(
            "POST",
            &format!("/sections/{sec}/revisions/{missing}/restore"),
            None,
            json!({"base_revision_id":revision(&s)})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let other = l.section(chapter(&b, 0), "另一节", "别文").await;
    assert_eq!(
        l.request(
            "GET",
            &format!("/sections/{sec}/text?revision_id={}", revision(&other)),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        l.request(
            "POST",
            &format!("/sections/{sec}/revisions/{}/restore", revision(&other)),
            None,
            json!({"base_revision_id":revision(&s)})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn insertion_reorder_and_same_chapter_move_preserve_revisions() {
    let (l, b, s) = populated().await;
    let id = sid(&b);
    let chap = sid(chapter(&b, 0));
    let other = l
        .ok(
            "POST",
            &format!("/chapters/{chap}/sections"),
            Some(2),
            json!({"title":"前节","text":"前","position":0}),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(other["position"], 0);
    let b = l
        .ok(
            "PUT",
            &format!("/chapters/{chap}/section-order"),
            Some(3),
            json!({"section_ids":[sid(&s),sid(&other)]}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(chapter(&b, 0)["sections"][0]["id"], s["id"]);
    let b = l
        .ok(
            "POST",
            &format!("/sections/{}/move?expected_chapter_id={}", sid(&s), chap),
            Some(4),
            json!({"target_chapter_id":chap,"target_chapter_version":4,"position":1}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(chapter(&b, 0)["version"], 5);
    assert_eq!(chapter(&b, 0)["sections"][1]["id"], s["id"]);
    let section = l.get_section(sid(&s)).await;
    assert_eq!(section["current_revision"], s["current_revision"]);
    assert_eq!(section["version"], 1);
    let b = l
        .ok(
            "POST",
            &format!("/books/{id}/chapters"),
            Some(version(&b)),
            json!({"title":"前章","position":0}),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(chapter(&b, 1)["id"], chap);
    assert_eq!(chapter(&b, 1)["position"], 1);
}

#[tokio::test]
async fn trash_pagination_purge_preconditions_and_bulk_clear() {
    let l = Library::new().await;
    let a = l.book("一").await;
    let b = l.book("二").await;
    let active = l.book("活跃").await;
    for b in [&a, &b] {
        l.ok(
            "DELETE",
            &format!("/books/{}", sid(b)),
            Some(1),
            Value::Null,
            StatusCode::NO_CONTENT,
        )
        .await;
    }
    let p = l
        .ok(
            "GET",
            "/trash/books?limit=1",
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    let next = l
        .ok(
            "GET",
            &format!(
                "/trash/books?limit=1&cursor={}",
                p["next_cursor"].as_str().unwrap()
            ),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_ne!(p["items"][0]["id"], next["items"][0]["id"]);
    assert!(next["next_cursor"].is_null());
    assert_eq!(
        l.request(
            "GET",
            &format!("/books?cursor={}", p["next_cursor"].as_str().unwrap()),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for path in [
        format!("/trash/books/{}", sid(&a)),
        format!("/trash/books/{}/restore", sid(&a)),
    ] {
        let method = if path.ends_with("restore") {
            "POST"
        } else {
            "DELETE"
        };
        assert_eq!(
            l.request(method, &path, None, Value::Null).await.0,
            StatusCode::PRECONDITION_REQUIRED
        );
        assert_eq!(
            l.request(method, &path, Some(1), Value::Null).await.0,
            StatusCode::PRECONDITION_FAILED
        );
    }
    l.ok(
        "DELETE",
        "/trash/books",
        None,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM books")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    l.get_book(sid(&active)).await;
}

#[tokio::test]
async fn cover_limits_preconditions_and_rollback_cleanup() {
    let l = Library::new().await;
    let b = l.book("封面").await;
    assert_eq!(
        l.upload(sid(&b), 99, &png()).await.0,
        StatusCode::PRECONDITION_FAILED
    );
    let (status, error, _) = l.upload(sid(&b), 1, &vec![0; 10 * 1024 * 1024 + 1]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error["error"]["code"], "COVER_TOO_LARGE");
    sqlx::query("CREATE TRIGGER synthetic_cover_failure BEFORE UPDATE OF cover_path ON books BEGIN SELECT RAISE(ABORT,'synthetic failure'); END").execute(&l.f.pool).await.unwrap();
    assert_eq!(
        l.upload(sid(&b), 1, &png()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let paths: Vec<String> = sqlx::query_scalar("SELECT rel_path FROM file_deletions")
        .fetch_all(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(paths.len(), 1);
    assert!(l.f.files.resolve(&paths[0]).unwrap().exists());
    assert!(l.get_book(sid(&b)).await["cover_url"].is_null());
    assert_eq!(
        l.f.files.drain_deletions(&l.f.pool).await.unwrap().removed,
        1
    );
    assert!(!l.f.files.resolve(&paths[0]).unwrap().exists());
}

#[tokio::test]
async fn runtime_accepts_library_migration_and_rejects_schema_drift() {
    let l = Library::new().await;
    let path = l.f._dir.path().join("test.sqlite");
    let pool = db::open_checked(&path).await.unwrap();
    pool.close().await;
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&l.f.pool)
            .await
            .unwrap();
    assert_eq!(
        versions,
        db::MIGRATOR.iter().map(|m| m.version).collect::<Vec<_>>()
    );
    sqlx::query("CREATE TABLE synthetic_unplanned(id TEXT)")
        .execute(&l.f.pool)
        .await
        .unwrap();
    assert!(db::open_checked(&path).await.is_err());
}
