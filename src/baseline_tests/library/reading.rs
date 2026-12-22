use super::*;
fn position(s: &Value, offset: i64, ts: i64) -> Value {
    json!({"section_id":sid(s),"revision_id":revision(s),"char_offset":offset,"client_ts_ms":ts})
}
async fn bookmark(l: &Library, s: &Value, offset: i64) -> Value {
    l.ok(
        "POST",
        "/bookmarks",
        None,
        json!({"section_id":sid(s),"revision_id":revision(s),"char_offset":offset}),
        StatusCode::CREATED,
    )
    .await
}

#[tokio::test]
async fn preferences_defaults_patch_validation() {
    let l = Library::new().await;
    let (status, p, h) = l.request("GET", "/me/preferences", None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        p,
        json!({"style":"reading-room","reader_background":"theme","reader_text":"theme","theme":"system","font_family":"serif","font_size":18,"line_height":1.8,"reader_width":"medium","playback_rate":1.0})
    );
    assert_eq!(h["etag"], "\"1\"");
    for (v, b, status) in [
        (None, json!({"theme":"dark"}), 428),
        (Some(0), json!({"theme":"dark"}), 412),
        (Some(1), json!({"unknown":true}), 422),
        (Some(1), json!({"font_size":13}), 422),
        (Some(1), json!({"font_size":18.5}), 422),
        (Some(1), json!({"line_height":1.45}), 422),
        (Some(1), json!({"playback_rate":1.03}), 422),
        (Some(1), json!({"theme":null}), 422),
        (Some(1), json!({"reader_width":"other"}), 422),
    ] {
        assert_eq!(
            l.request("PATCH", "/me/preferences", v, b).await.0.as_u16(),
            status
        );
    }
    let(_,p,h)=l.request("PATCH","/me/preferences",Some(1),json!({"font_size":32,"line_height":2.4,"playback_rate":3,"theme":"dark","font_family":"sans","reader_width":"wide"})).await;
    assert_eq!(p["font_size"], 32);
    assert_eq!(h["etag"], "\"2\"");
    assert_eq!(
        l.request(
            "PATCH",
            "/me/preferences",
            Some(1),
            json!({"theme":"light"})
        )
        .await
        .0,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        l.request("GET", "/me/preferences", None, Value::Null)
            .await
            .1,
        p
    );
}
#[tokio::test]
async fn bookmark_crud_excerpt_and_offset_bounds() {
    let (l, b, s) = populated().await;
    let mark = bookmark(&l, &s, 2).await;
    assert_eq!(mark["excerpt"], "😀\n第二行");
    assert_eq!(mark["book_id"], b["id"]);
    let path = format!("/bookmarks/{}", sid(&mark));
    for offset in [-1, 8] {
        assert_eq!(
            l.request(
                "POST",
                "/bookmarks",
                None,
                json!({"section_id":sid(&s),"revision_id":revision(&s),"char_offset":offset})
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let end = bookmark(&l, &s, 7).await;
    assert_eq!(end["excerpt"], "");
    assert_eq!(
        l.request("PATCH", &path, None, json!({"note":"字".repeat(501)}))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let updated = l
        .ok("PATCH", &path, None, json!({"note":"灯"}), StatusCode::OK)
        .await;
    assert_eq!(updated["note"], "灯");
    let page = l
        .ok(
            "GET",
            "/bookmarks?limit=1",
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let next = l
        .ok(
            "GET",
            &format!(
                "/bookmarks?cursor={}&limit=1",
                page["next_cursor"].as_str().unwrap()
            ),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_ne!(page["items"][0]["id"], next["items"][0]["id"]);
    assert_eq!(
        l.request("GET", "/bookmarks?cursor=bad", None, Value::Null)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    l.ok("DELETE", &path, None, Value::Null, StatusCode::NO_CONTENT)
        .await;
    assert_eq!(
        l.request("PATCH", &path, None, json!({"note":""})).await.0,
        StatusCode::NOT_FOUND
    );
    let b2 = l.book("另一本").await;
    assert!(l
        .ok(
            "GET",
            &format!("/bookmarks?book_id={}", sid(&b2)),
            None,
            Value::Null,
            StatusCode::OK
        )
        .await["items"]
        .as_array()
        .unwrap()
        .is_empty());
    let revised = l
        .ok(
            "POST",
            &format!("/sections/{}/revisions", sid(&s)),
            None,
            json!({"base_revision_id":revision(&s),"text":"😀".repeat(100)}),
            StatusCode::CREATED,
        )
        .await;
    let long = bookmark(&l, &revised, 40).await;
    assert_eq!(long["excerpt"], "😀".repeat(60));
}
#[tokio::test]
async fn bookmark_old_revision_flags() {
    let (l, _, s) = populated().await;
    let mark = bookmark(&l, &s, 2).await;
    l.ok(
        "POST",
        &format!("/sections/{}/revisions", sid(&s)),
        None,
        json!({"base_revision_id":revision(&s),"text":"新版"}),
        StatusCode::CREATED,
    )
    .await;
    let list = l
        .ok("GET", "/bookmarks", None, Value::Null, StatusCode::OK)
        .await;
    assert_eq!(list["items"][0]["is_current_revision"], false);
    assert_eq!(list["items"][0]["revision_id"], mark["revision_id"]);
    assert_eq!(list["items"][0]["excerpt"], mark["excerpt"]);
    let scoped = l
        .ok(
            "GET",
            &format!(
                "/bookmarks?section_id={}&book_id={}&order=position",
                sid(&s),
                s["book_id"].as_str().unwrap()
            ),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(scoped["items"], list["items"]);
}
#[tokio::test]
async fn section_bookmarks_position_cursor_and_containment() {
    let (l, b, s) = populated().await;
    let a = bookmark(&l, &s, 2).await;
    let z = bookmark(&l, &s, 0).await;
    let same = bookmark(&l, &s, 2).await;
    let end = bookmark(&l, &s, 7).await;
    let other = l.book("其他书").await;
    let query = format!(
        "/bookmarks?book_id={}&section_id={}&order=position&limit=1",
        sid(&b),
        sid(&s)
    );
    let mut cursor = None;
    let mut seen = Vec::new();
    let mut first_cursor = String::new();
    loop {
        let path = cursor
            .as_ref()
            .map_or(query.clone(), |c| format!("{query}&cursor={c}"));
        let page = l.ok("GET", &path, None, Value::Null, StatusCode::OK).await;
        seen.push(page["items"][0].clone());
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        if first_cursor.is_empty() {
            first_cursor = cursor.clone().unwrap();
        }
        if cursor.is_none() {
            break;
        }
    }
    let mut repeated = [sid(&a).to_owned(), sid(&same).to_owned()];
    repeated.sort();
    assert_eq!(
        seen.iter()
            .map(|v| v["char_offset"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![0, 2, 2, 7]
    );
    assert_eq!(
        seen.iter().map(|v| sid(v).to_owned()).collect::<Vec<_>>(),
        vec![
            sid(&z).to_owned(),
            repeated[0].clone(),
            repeated[1].clone(),
            sid(&end).to_owned()
        ]
    );
    for path in [
        format!(
            "/bookmarks?section_id={}&cursor={first_cursor}&order=position",
            sid(&s)
        ),
        format!("/bookmarks?cursor={first_cursor}&order=position"),
        format!("/bookmarks?cursor={first_cursor}"),
        "/bookmarks?order=other".to_owned(),
    ] {
        assert_eq!(
            l.request("GET", &path, None, Value::Null).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        l.request(
            "GET",
            &format!("/bookmarks?section_id={}&book_id={}", sid(&s), sid(&other)),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        l.request("GET", "/bookmarks?section_id=missing", None, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let section_only = l
        .ok(
            "GET",
            &format!("/bookmarks?section_id={}&order=position", sid(&s)),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(section_only["items"].as_array().unwrap(), &seen);
    let sibling = l.section(chapter(&b, 0), "其他节", "其他正文").await;
    assert_eq!(
        l.request(
            "POST",
            "/bookmarks",
            None,
            json!({"section_id":sid(&sibling),"revision_id":revision(&s),"char_offset":0})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert!(l
        .ok(
            "GET",
            &format!("/bookmarks?section_id={}&order=position", sid(&sibling)),
            None,
            Value::Null,
            StatusCode::OK
        )
        .await["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        l.request(
            "GET",
            &format!(
                "/bookmarks?book_id={}&section_id={}&order=position&cursor={first_cursor}",
                sid(&b),
                sid(&sibling)
            ),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let mut legacy = seen.clone();
    legacy.sort_by(|a, b| {
        b["created_at_ms"]
            .as_i64()
            .cmp(&a["created_at_ms"].as_i64())
            .then_with(|| sid(b).cmp(sid(a)))
    });
    assert_eq!(
        l.ok("GET", "/bookmarks", None, Value::Null, StatusCode::OK)
            .await["items"]
            .as_array()
            .unwrap(),
        &legacy
    );
    l.ok(
        "DELETE",
        &format!("/bookmarks/{}", sid(&z)),
        None,
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    let after_delete = l
        .ok(
            "GET",
            &format!("{query}&cursor={first_cursor}"),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(after_delete["items"][0]["char_offset"], 2);
    // Cursor scope is authenticated ownership, even without explicit filters.
    let page = l
        .ok(
            "GET",
            "/bookmarks?order=position&limit=1",
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    let cursor = page["next_cursor"].as_str().unwrap();
    let (_,partner,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,json!({"username":"scope-partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&partner))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("scope-partner", "synthetic-user-password").await;
    let csrf = session["csrf_token"].as_str().unwrap();
    for path in [
        format!("/bookmarks?section_id={}&order=position", sid(&s)),
        format!("/bookmarks?section_id={}", sid(&s)),
    ] {
        assert_eq!(
            l.as_user("GET", &path, None, Value::Null, &cookie, csrf, None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        l.as_user(
            "GET",
            &format!("/bookmarks?order=position&cursor={cursor}"),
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
    sqlx::query("UPDATE books SET trashed_at_ms=1 WHERE id=?")
        .bind(sid(&b))
        .execute(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(
        l.request("GET", &query, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        l.request(
            "GET",
            &format!("/bookmarks?section_id={}&order=position", sid(&s)),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert!(l
        .ok(
            "GET",
            "/bookmarks?order=position",
            None,
            Value::Null,
            StatusCode::OK
        )
        .await["items"]
        .as_array()
        .unwrap()
        .is_empty());
}
#[tokio::test]
async fn bookmarks_cascade_on_section_delete() {
    let (l, b, s) = populated().await;
    bookmark(&l, &s, 0).await;
    let progress = format!("/books/{}/reading-progress", sid(&b));
    l.ok("PUT", &progress, None, position(&s, 2, 1), StatusCode::OK)
        .await;
    l.ok(
        "DELETE",
        &format!(
            "/sections/{}?expected_chapter_id={}",
            sid(&s),
            sid(chapter(&b, 0))
        ),
        Some(version(chapter(&b, 0))),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert!(l
        .ok("GET", "/bookmarks", None, Value::Null, StatusCode::OK)
        .await["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        l.request("GET", &progress, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn reading_progress_last_write_wins() {
    let (l, b, s) = populated().await;
    let path = format!("/books/{}/reading-progress", sid(&b));
    assert_eq!(
        l.request("GET", &path, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    let first = l
        .ok("PUT", &path, None, position(&s, 3, 200), StatusCode::OK)
        .await;
    for ts in [100, 200] {
        assert_eq!(
            l.ok("PUT", &path, None, position(&s, 0, ts), StatusCode::OK)
                .await,
            first
        );
    }
    assert_eq!(
        l.ok("PUT", &path, None, position(&s, 4, 201), StatusCode::OK)
            .await["char_offset"],
        4
    );
    assert_eq!(
        l.request("PUT", &path, None, position(&s, 8, 202)).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let other = l.book("其他书").await;
    assert_eq!(
        l.request(
            "PUT",
            &format!("/books/{}/reading-progress", sid(&other)),
            None,
            position(&s, 0, 203)
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let list = l
        .ok(
            "GET",
            "/reading-progress/recent?limit=5",
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(list["items"][0]["char_offset"], 4);
}
#[tokio::test]
async fn reading_owner_isolation() {
    let (l, b, s) = populated().await;
    let mark = bookmark(&l, &s, 0).await;
    let path = format!("/books/{}/reading-progress", sid(&b));
    l.ok("PUT", &path, None, position(&s, 0, 1), StatusCode::OK)
        .await;
    l.ok(
        "PATCH",
        "/me/preferences",
        Some(1),
        json!({"theme":"dark"}),
        StatusCode::OK,
    )
    .await;
    let(_,partner,_)=l.f.call("POST","/admin/users",&l.cookie,&l.csrf,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(sid(&partner))
        .execute(&l.f.pool)
        .await
        .unwrap();
    let (session, cookie) = l.f.login("partner", "synthetic-user-password").await;
    let csrf = session["csrf_token"].as_str().unwrap();
    for (method, path, body) in [
        ("GET", path.clone(), Value::Null),
        ("PUT", path, position(&s, 0, 2)),
        (
            "POST",
            "/bookmarks".into(),
            json!({"section_id":sid(&s),"revision_id":revision(&s),"char_offset":0}),
        ),
        (
            "PATCH",
            format!("/bookmarks/{}", sid(&mark)),
            json!({"note":"other"}),
        ),
        ("DELETE", format!("/bookmarks/{}", sid(&mark)), Value::Null),
        (
            "GET",
            format!("/bookmarks?book_id={}", sid(&b)),
            Value::Null,
        ),
    ] {
        assert_eq!(
            l.as_user(method, &path, None, body, &cookie, csrf, None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    for path in ["/bookmarks", "/reading-progress/recent"] {
        assert!(l
            .as_user("GET", path, None, Value::Null, &cookie, csrf, None)
            .await
            .1["items"]
            .as_array()
            .unwrap()
            .is_empty());
    }
    assert_eq!(
        l.as_user(
            "GET",
            "/me/preferences",
            None,
            Value::Null,
            &cookie,
            csrf,
            None
        )
        .await
        .1["theme"],
        "system"
    );
    l.as_user(
        "PATCH",
        "/me/preferences",
        Some(1),
        json!({"theme":"light"}),
        &cookie,
        csrf,
        None,
    )
    .await;
    assert_eq!(
        l.request("GET", "/me/preferences", None, Value::Null)
            .await
            .1["theme"],
        "dark"
    );
    for (method, path, body) in [
        ("PATCH", "/me/preferences", json!({"theme":"dark"})),
        (
            "POST",
            "/bookmarks",
            json!({"section_id":sid(&s),"revision_id":revision(&s),"char_offset":0}),
        ),
    ] {
        assert_eq!(
            l.as_user(method, path, Some(1), body, &l.cookie, "", None)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn export_contract_fixtures_reading() {
    let (l, b, s) = populated().await;
    l.request("GET", "/me/resume", None, Value::Null).await;
    let path = format!("/books/{}/reading-progress", sid(&b));
    l.request("GET", "/me/preferences", None, Value::Null).await;
    l.request("PATCH", "/me/preferences", Some(1), json!({"theme":"dark","style":"orbit-glass","reader_background":"blue","reader_text":"brown"}))
        .await;
    let mark = bookmark(&l, &s, 2).await;
    l.request("GET", "/bookmarks?limit=1", None, Value::Null)
        .await;
    l.request(
        "PATCH",
        &format!("/bookmarks/{}", sid(&mark)),
        None,
        json!({"note":"备注"}),
    )
    .await;
    l.request(
        "DELETE",
        &format!("/bookmarks/{}", sid(&mark)),
        None,
        Value::Null,
    )
    .await;
    l.request("PUT", &path, None, position(&s, 2, 1)).await;
    l.request("GET", "/me/resume", None, Value::Null).await;
    l.request("GET", &path, None, Value::Null).await;
    l.request("GET", "/reading-progress/recent?limit=5", None, Value::Null)
        .await;
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let wires: Vec<_> = l
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|v| {
                v["path"].as_str().is_some_and(|p| {
                    p.starts_with("/me/")
                        || p.starts_with("/bookmarks")
                        || p.contains("reading-progress")
                })
            })
            .cloned()
            .collect();
        std::fs::write(
            std::path::Path::new(&path).with_file_name("reading-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
