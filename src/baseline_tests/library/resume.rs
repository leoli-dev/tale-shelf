use super::*;

#[tokio::test]
async fn book_resume_filters_global_activity_and_hides_trashed_books() {
    let l = Library::new().await;
    let first = l.book("第一本").await;
    let first = l.chapter(&first, "第一章").await;
    let first_section = l.section(chapter(&first, 0), "第一节", "第一本正文").await;
    let second = l.book("第二本").await;
    let second = l.chapter(&second, "第一章").await;
    let second_section = l.section(chapter(&second, 0), "第一节", "第二本正文").await;
    for (b, s) in [(&first, &first_section), (&second, &second_section)] {
        l.ok(
            "PUT",
            &format!("/books/{}/reading-progress", sid(b)),
            None,
            json!({"section_id":sid(s),"revision_id":revision(s),"char_offset":2,"client_ts_ms":1}),
            StatusCode::OK,
        )
        .await;
    }
    sqlx::query(
        "UPDATE reading_progress SET updated_at_ms=CASE WHEN book_id=? THEN 10 ELSE 20 END",
    )
    .bind(sid(&first))
    .execute(&l.f.pool)
    .await
    .unwrap();
    assert_eq!(
        l.request("GET", "/me/resume", None, Value::Null).await.1["book_id"],
        second["id"]
    );
    let path = format!("/books/{}/resume", sid(&first));
    let (_, resume, _) = l.request("GET", &path, None, Value::Null).await;
    assert_eq!(resume["book_id"], first["id"]);
    assert_eq!(resume["read"]["revision_id"], revision(&first_section));
    let current = l.get_book(sid(&first)).await;
    l.ok(
        "DELETE",
        &format!("/books/{}", sid(&first)),
        Some(version(&current)),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_eq!(
        l.request("GET", &path, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn library_total_and_mutable_title_cursor_keep_filter_and_trash_semantics() {
    let l = Library::new().await;
    let mut books = Vec::new();
    for n in 0..31 {
        books.push(l.book(&format!("总数{n:02}")).await);
    }
    let (_, first, _) = l
        .request(
            "GET",
            "/books?sort=title&limit=30&q=总数",
            None,
            Value::Null,
        )
        .await;
    assert_eq!(first["total"], 31);
    assert_eq!(first["items"].as_array().unwrap().len(), 30);
    l.ok(
        "PATCH",
        &format!("/books/{}", sid(&books[0])),
        Some(1),
        json!({"title":"总数99"}),
        StatusCode::OK,
    )
    .await;
    let cursor = first["next_cursor"].as_str().unwrap();
    let (_, second, _) = l
        .request(
            "GET",
            &format!("/books?sort=title&limit=30&q=总数&cursor={cursor}"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(second["total"], 31);
    assert_eq!(second["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        second["items"][1]["id"], books[0]["id"],
        "a mutable key may cross the cursor; clients deduplicate identity"
    );
    let (_, filtered, _) = l.request("GET", "/books?q=99", None, Value::Null).await;
    assert_eq!(filtered["total"], 1);
    l.ok(
        "DELETE",
        &format!("/books/{}", sid(&books[0])),
        Some(2),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let (_, active, _) = l.request("GET", "/books?limit=1", None, Value::Null).await;
    assert_eq!(active["total"], 30);
    let (_, trash, _) = l.request("GET", "/trash/books", None, Value::Null).await;
    assert!(trash.get("total").is_none());
    assert_eq!(trash["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn resume_read_cross_chapter_ratio_and_removed_targets() {
    let l = Library::new().await;
    assert_eq!(
        l.request("GET", "/me/resume", None, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    let b = l.book("跨章阅读").await;
    let b = l.chapter(&b, "一").await;
    l.section(chapter(&b, 0), "一节", "正文").await;
    let b = l.get_book(sid(&b)).await;
    let b = l.chapter(&b, "二").await;
    let s = l.section(chapter(&b, 1), "二节", "跨章正文").await;
    let directory = l.get_book(sid(&b)).await;
    l.section(chapter(&directory, 1), "三节", "尾声").await;
    let path = format!("/books/{}/reading-progress", sid(&b));
    for (offset, ts) in [(0, 1), (3, 2)] {
        l.ok("PUT",&path,None,json!({"section_id":sid(&s),"revision_id":revision(&s),"char_offset":offset,"client_ts_ms":ts}),StatusCode::OK).await;
        let (_, r, _) = l.request("GET", "/me/resume", None, Value::Null).await;
        assert_eq!(r["kind"], "read");
        assert_eq!(r["section_id"], s["id"]);
        assert_eq!(r["read"]["char_offset"], offset);
        assert_eq!(r["read"]["revision_id"], revision(&s));
        let (_, books, _) = l.request("GET", "/books", None, Value::Null).await;
        assert_eq!(books["items"][0]["read_ratio"], 2.0 / 3.0);
        assert_eq!(books["items"][0]["has_listening"], false);
    }
    let other = l.book("稍后更新的书").await;
    sqlx::query("UPDATE books SET updated_at_ms=10 WHERE id=?")
        .bind(sid(&b))
        .execute(&l.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE books SET updated_at_ms=20 WHERE id=?")
        .bind(sid(&other))
        .execute(&l.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE reading_progress SET updated_at_ms=30 WHERE book_id=?")
        .bind(sid(&b))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (_, legacy, _) = l.request("GET", "/books", None, Value::Null).await;
    let (_, active, _) = l
        .request("GET", "/books?sort=activity", None, Value::Null)
        .await;
    assert_eq!(legacy["items"][0]["id"], other["id"]);
    assert_eq!(active["items"][0]["id"], b["id"]);
    sqlx::query("UPDATE books SET trashed_at_ms=1 WHERE id=?")
        .bind(sid(&b))
        .execute(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(
        l.request("GET", "/me/resume", None, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    sqlx::query("UPDATE books SET trashed_at_ms=NULL WHERE id=?")
        .bind(sid(&b))
        .execute(&l.f.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM sections WHERE id=?")
        .bind(sid(&s))
        .execute(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(
        l.request("GET", "/me/resume", None, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn book_sort_total_order_cursors_search_and_legacy() {
    let l = Library::new().await;
    for title in ["乙", "甲", "甲", "A", "a"] {
        l.book(title).await;
    }
    sqlx::query("UPDATE books SET updated_at_ms=10")
        .execute(&l.f.pool)
        .await
        .unwrap();
    for sort in ["", "&sort=title", "&sort=activity"] {
        let path = format!("/books?limit=2{sort}");
        let mut cursor = None;
        let mut ids = Vec::new();
        let mut titles = Vec::new();
        loop {
            let url = match cursor {
                None => path.clone(),
                Some(ref c) => format!("{path}&cursor={c}"),
            };
            let (status, p, _) = l.request("GET", &url, None, Value::Null).await;
            assert_eq!(status, StatusCode::OK, "{p}");
            for b in p["items"].as_array().unwrap() {
                ids.push(sid(b).to_owned());
                titles.push(b["title"].as_str().unwrap().to_owned());
            }
            cursor = p["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 5);
        if sort == "&sort=title" {
            assert_eq!(titles, vec!["A", "a", "乙", "甲", "甲"]);
            assert!(ids[3] < ids[4]);
        } else {
            let mut expected = ids.clone();
            expected.sort_by(|a, b| b.cmp(a));
            assert_eq!(ids, expected);
        }
    }
    let (_, p, _) = l
        .request("GET", "/books?sort=title&limit=1&q=甲", None, Value::Null)
        .await;
    let c = p["next_cursor"].as_str().unwrap();
    for suffix in ["sort=activity&q=甲", "sort=title&q=乙", "q=甲"] {
        assert_eq!(
            l.request(
                "GET",
                &format!("/books?{suffix}&cursor={c}"),
                None,
                Value::Null
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        l.request("GET", "/books?sort=updated", None, Value::Null)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn resume_and_sorted_cursors_are_actor_scoped() {
    let (l, b, s) = populated().await;
    l.book("另一书").await;
    l.ok(
        "PUT",
        &format!("/books/{}/reading-progress", sid(&b)),
        None,
        json!({"section_id":sid(&s),"revision_id":revision(&s),"char_offset":1,"client_ts_ms":1}),
        StatusCode::OK,
    )
    .await;
    let (_,partner,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,json!({"username":"resume-partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&partner))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("resume-partner", "synthetic-user-password").await;
    let csrf = session["csrf_token"].as_str().unwrap();
    assert_eq!(
        l.as_user("GET", "/me/resume", None, Value::Null, &cookie, csrf, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    for sort in ["title", "activity"] {
        let (_, page, _) = l
            .request(
                "GET",
                &format!("/books?sort={sort}&limit=1"),
                None,
                Value::Null,
            )
            .await;
        let cursor = page["next_cursor"].as_str().unwrap();
        assert_eq!(
            l.as_user(
                "GET",
                &format!("/books?sort={sort}&cursor={cursor}"),
                None,
                Value::Null,
                &cookie,
                csrf,
                None
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let (_, page, _) = l
            .as_user(
                "GET",
                &format!("/books?sort={sort}"),
                None,
                Value::Null,
                &cookie,
                csrf,
                None,
            )
            .await;
        assert_eq!(page["total"], 0);
        assert!(page["items"].as_array().unwrap().is_empty());
    }
}
