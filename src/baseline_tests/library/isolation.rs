use super::*;

#[tokio::test]
async fn owner_isolation_all_routes() {
    let (l, b, s) = populated().await;
    let book = sid(&b);
    let chap = sid(chapter(&b, 0));
    let sec = sid(&s);
    let rev = revision(&s);
    let(_,partner,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&partner))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("partner", "synthetic-user-password").await;
    let csrf = session["csrf_token"].as_str().unwrap();
    let routes = vec![
        ("GET", format!("/books/{book}"), Value::Null),
        ("PATCH", format!("/books/{book}"), json!({"title":"改"})),
        ("DELETE", format!("/books/{book}"), Value::Null),
        ("GET", format!("/books/{book}/cover"), Value::Null),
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
        ("PATCH", format!("/chapters/{chap}"), json!({"title":"章"})),
        ("DELETE", format!("/chapters/{chap}"), Value::Null),
        (
            "POST",
            format!("/chapters/{chap}/sections"),
            json!({"title":"节","text":"正文"}),
        ),
        (
            "PUT",
            format!("/chapters/{chap}/section-order"),
            json!({"section_ids":[sec]}),
        ),
        ("GET", format!("/sections/{sec}"), Value::Null),
        (
            "GET",
            format!("/sections/{sec}/reading-advice"),
            Value::Null,
        ),
        (
            "POST",
            format!("/sections/{sec}/reading-advice"),
            json!({"profile_id":"private","profile_version":1,"revision_id":rev,"consent":true}),
        ),
        ("PATCH", format!("/sections/{sec}"), json!({"title":"节"})),
        (
            "DELETE",
            format!("/sections/{sec}?expected_chapter_id={chap}"),
            Value::Null,
        ),
        ("GET", format!("/sections/{sec}/text"), Value::Null),
        (
            "GET",
            format!("/sections/{sec}/text?revision_id={rev}"),
            Value::Null,
        ),
        ("GET", format!("/sections/{sec}/revisions"), Value::Null),
        (
            "POST",
            format!("/sections/{sec}/revisions"),
            json!({"base_revision_id":rev,"text":"改"}),
        ),
        (
            "POST",
            format!("/sections/{sec}/revisions/{rev}/restore"),
            json!({"base_revision_id":rev}),
        ),
        (
            "POST",
            format!("/sections/{sec}/move?expected_chapter_id={chap}"),
            json!({"target_chapter_id":chap,"target_chapter_version":2}),
        ),
        ("POST", format!("/trash/books/{book}/restore"), Value::Null),
        ("DELETE", format!("/trash/books/{book}"), Value::Null),
    ];
    for (method, path, body) in &routes {
        for target in [
            path.clone(),
            path.replace(book, &uuid::Uuid::new_v4().to_string())
                .replace(chap, &uuid::Uuid::new_v4().to_string())
                .replace(sec, &uuid::Uuid::new_v4().to_string()),
        ] {
            let (status, b, _) = l
                .as_user(method, &target, Some(1), body.clone(), &cookie, csrf, None)
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {target}: {b}");
            assert_eq!(
                b,
                json!({"error":{"code":"NOT_FOUND","message":"资源不存在"}})
            );
        }
    }
    let multipart=b"--synthetic\r\nContent-Disposition: form-data; name=\"image\"; filename=\"x.png\"\r\nContent-Type: image/png\r\n\r\nx\r\n--synthetic--\r\n";
    assert_eq!(
        l.as_user(
            "PUT",
            &format!("/books/{book}/cover"),
            Some(1),
            Value::Null,
            &cookie,
            csrf,
            Some(multipart.to_vec())
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    for path in ["/books", "/trash/books"] {
        let (status, v, _) = l
            .as_user("GET", path, None, Value::Null, &cookie, csrf, None)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["items"], json!([]));
    }
    l.ok(
        "DELETE",
        &format!("/books/{book}"),
        Some(version(&b)),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    for (method, path, body) in &routes {
        assert_eq!(
            l.request(method, path, Some(1), body.clone()).await.0,
            if path.starts_with("/trash/") {
                StatusCode::PRECONDITION_FAILED
            } else {
                StatusCode::NOT_FOUND
            },
            "{method} {path}"
        );
    }
    let (status, _, _) = l
        .as_user(
            "DELETE",
            "/trash/books",
            None,
            Value::Null,
            &cookie,
            csrf,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        l.as_user(
            "POST",
            &format!("/trash/books/{book}/restore"),
            Some(version(&b) + 1),
            Value::Null,
            &cookie,
            csrf,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        l.as_user(
            "DELETE",
            &format!("/trash/books/{book}"),
            Some(version(&b) + 1),
            Value::Null,
            &cookie,
            csrf,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM books WHERE id=?")
        .bind(book)
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn concurrent_revisions_and_ordering_are_atomic() {
    let (l, _, s) = populated().await;
    let path = format!("/sections/{}/revisions", sid(&s));
    let body = json!({"base_revision_id":revision(&s),"text":"并发修改"});
    let (a, b) = tokio::join!(
        l.request("POST", &path, None, body.clone()),
        l.request("POST", &path, None, body)
    );
    let mut statuses = vec![a.0.as_u16(), b.0.as_u16()];
    statuses.sort();
    assert_eq!(statuses, vec![201, 409]);
    let b = l.get_book(s["book_id"].as_str().unwrap()).await;
    let path = format!("/books/{}/chapters", sid(&b));
    let body = json!({"title":"并发章","position":0});
    let (a, b) = tokio::join!(
        l.request("POST", &path, Some(version(&b)), body.clone()),
        l.request("POST", &path, Some(version(&b)), body)
    );
    let mut statuses = vec![a.0.as_u16(), b.0.as_u16()];
    statuses.sort();
    assert_eq!(statuses, vec![201, 412]);
    let b = l.get_book(s["book_id"].as_str().unwrap()).await;
    for (i, c) in b["chapters"].as_array().unwrap().iter().enumerate() {
        assert_eq!(c["position"], i);
    }
}
