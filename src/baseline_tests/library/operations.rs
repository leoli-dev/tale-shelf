use super::*;

#[tokio::test]
async fn book_crud_and_list_search() {
    let l = Library::new().await;
    let a = l.book("甲%_书").await;
    let b = l.book("乙书").await;
    let a = l
        .ok(
            "PATCH",
            &format!("/books/{}", sid(&a)),
            Some(1),
            json!({"author":"特定作者","title":"甲%_书"}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(a["version"], 2);
    for q in ["%E7%89%B9%E5%AE%9A", "%25_"] {
        let page = l
            .ok(
                "GET",
                &format!("/books?q={q}"),
                None,
                Value::Null,
                StatusCode::OK,
            )
            .await;
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["id"], a["id"]);
    }
    let p = l
        .ok("GET", "/books?limit=1", None, Value::Null, StatusCode::OK)
        .await;
    let next = l
        .ok(
            "GET",
            &format!(
                "/books?limit=1&cursor={}",
                p["next_cursor"].as_str().unwrap()
            ),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_ne!(p["items"][0]["id"], next["items"][0]["id"]);
    assert!(next["next_cursor"].is_null());
    assert!(p["items"][0]["id"] == a["id"] || p["items"][0]["id"] == b["id"]);
    assert_eq!(
        l.request("GET", "/books?cursor=garbage", None, Value::Null)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
#[tokio::test]
async fn chapter_order_permutation() {
    let l = Library::new().await;
    let b = l.book("书").await;
    let b = l.chapter(&b, "一").await;
    let b = l.chapter(&b, "二").await;
    let other = l.book("另一本书").await;
    let other = l.chapter(&other, "别书章").await;
    let ids = vec![sid(chapter(&b, 1)), sid(chapter(&b, 0))];
    for invalid in [
        json!([ids[0]]),
        json!([ids[0], ids[0]]),
        json!([ids[0], sid(chapter(&other, 0))]),
    ] {
        let (s, e, _) = l
            .request(
                "PUT",
                &format!("/books/{}/chapter-order", sid(&b)),
                Some(version(&b)),
                json!({"chapter_ids":invalid}),
            )
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(e["error"]["code"], "ORDER_MISMATCH");
    }
    let b = l
        .ok(
            "PUT",
            &format!("/books/{}/chapter-order", sid(&b)),
            Some(version(&b)),
            json!({"chapter_ids":ids}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(chapter(&b, 0)["id"], ids[0]);
    assert_eq!(chapter(&b, 0)["position"], 0);
    assert_eq!(chapter(&b, 1)["position"], 1);
}
#[tokio::test]
async fn section_move_within_book() {
    let (l, b, s) = populated().await;
    let b = l.chapter(&b, "目标").await;
    let dest = chapter(&b, 1);
    let target = l.section(dest, "已有", "a").await;
    let b = l.get_book(s["book_id"].as_str().unwrap()).await;
    let payload =
        json!({"target_chapter_id":sid(chapter(&b,1)),"target_chapter_version":1,"position":0});
    assert_eq!(
        l.request(
            "POST",
            &format!(
                "/sections/{}/move?expected_chapter_id={}",
                sid(&s),
                sid(chapter(&b, 0))
            ),
            Some(version(chapter(&b, 0))),
            payload
        )
        .await
        .0,
        StatusCode::PRECONDITION_FAILED
    );
    let other = l.book("别书").await;
    let other = l.chapter(&other, "别章").await;
    assert_eq!(
        l.request(
            "POST",
            &format!(
                "/sections/{}/move?expected_chapter_id={}",
                sid(&s),
                sid(chapter(&b, 0))
            ),
            Some(2),
            json!({"target_chapter_id":sid(chapter(&other,0)),"target_chapter_version":1})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let moved=l.ok("POST",&format!("/sections/{}/move?expected_chapter_id={}",sid(&s),sid(chapter(&b,0))),Some(version(chapter(&b,0))),json!({"target_chapter_id":sid(chapter(&b,1)),"target_chapter_version":version(chapter(&b,1)),"position":0}),StatusCode::OK).await;
    assert_eq!(chapter(&moved, 0)["sections"], json!([]));
    assert_eq!(chapter(&moved, 0)["version"], 3);
    assert_eq!(chapter(&moved, 1)["version"], 3);
    assert_eq!(chapter(&moved, 1)["sections"][0]["id"], s["id"]);
    assert_eq!(chapter(&moved, 1)["sections"][1]["id"], target["id"]);
    assert_eq!(chapter(&moved, 1)["sections"][1]["position"], 1);
    assert_eq!(l.get_section(sid(&s)).await["version"], 1);
}
#[tokio::test]
async fn delete_chapter_cascades() {
    let (l, b, s) = populated().await;
    let b = l.chapter(&b, "保留").await;
    l.ok(
        "DELETE",
        &format!("/chapters/{}", sid(chapter(&b, 0))),
        Some(version(&b)),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_gone(&l, &s).await;
    let b = l.get_book(sid(&b)).await;
    assert_eq!(chapter(&b, 0)["position"], 0);
}
pub(super) async fn assert_gone(l: &Library, s: &Value) {
    for table in ["sections", "section_revisions"] {
        let field = if table == "sections" {
            "id"
        } else {
            "section_id"
        };
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE {field}=?"))
            .bind(sid(s))
            .fetch_one(&l.f.pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }
}
#[tokio::test]
async fn delete_section_cascades() {
    let (l, b, s) = populated().await;
    let second = l.section(chapter(&b, 0), "第二节", "x").await;
    l.ok(
        "DELETE",
        &format!(
            "/sections/{}?expected_chapter_id={}",
            sid(&s),
            sid(chapter(&b, 0))
        ),
        Some(3),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_gone(&l, &s).await;
    assert_eq!(l.get_section(sid(&second)).await["position"], 0);
}
#[tokio::test]
async fn trash_restore_purge() {
    let (l, b, s) = populated().await;
    let (status, b, _) = l.upload(sid(&b), version(&b), &png()).await;
    assert_eq!(status, StatusCode::OK);
    let id = sid(&b);
    l.ok(
        "DELETE",
        &format!("/books/{id}"),
        Some(version(&b)),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_eq!(
        l.request("GET", &format!("/sections/{}", sid(&s)), None, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let list = l
        .ok("GET", "/books", None, Value::Null, StatusCode::OK)
        .await;
    assert_eq!(list["items"], json!([]));
    let trash = l
        .ok("GET", "/trash/books", None, Value::Null, StatusCode::OK)
        .await;
    let v = version(&trash["items"][0]);
    assert_eq!(
        l.request(
            "POST",
            &format!("/trash/books/{id}/restore"),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::PRECONDITION_REQUIRED
    );
    l.ok(
        "POST",
        &format!("/trash/books/{id}/restore"),
        Some(v),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_eq!(
        l.get_section(sid(&s)).await["current_revision"],
        s["current_revision"]
    );
    l.ok(
        "DELETE",
        &format!("/books/{id}"),
        Some(v + 1),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    l.ok(
        "DELETE",
        &format!("/trash/books/{id}"),
        Some(v + 2),
        Value::Null,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert_gone(&l, &s).await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM file_deletions")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        l.f.files.drain_deletions(&l.f.pool).await.unwrap().removed,
        1
    );
}
#[tokio::test]
async fn revision_edit_conflict_and_no_change() {
    let (l, _, s) = populated().await;
    let path = format!("/sections/{}/revisions", sid(&s));
    let (e, b, _) = l
        .request(
            "POST",
            &path,
            None,
            json!({"base_revision_id":revision(&s),"text":"初稿😀\n第二行"}),
        )
        .await;
    assert_eq!(e, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b["error"]["code"], "NO_CHANGE");
    let updated = l
        .ok(
            "POST",
            &path,
            None,
            json!({"base_revision_id":revision(&s),"text":"\u{feff}改稿😀\r\n甲\r乙"}),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(updated["current_revision"]["number"], 2);
    assert_eq!(updated["current_revision"]["char_count"], 7);
    let (e, b, _) = l
        .request(
            "POST",
            &path,
            None,
            json!({"base_revision_id":revision(&s),"text":"冲突"}),
        )
        .await;
    assert_eq!(e, StatusCode::CONFLICT);
    assert_eq!(b["error"]["current_revision_id"], revision(&updated));
    let old = l
        .ok(
            "GET",
            &format!("/sections/{}/text?revision_id={}", sid(&s), revision(&s)),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(old["text"], "初稿😀\n第二行");
    let row = sqlx::query("SELECT text,sha256 FROM section_revisions WHERE id=?")
        .bind(revision(&updated))
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    use sha2::{Digest, Sha256};
    assert_eq!(
        row.get::<String, _>("sha256"),
        format!("{:x}", Sha256::digest("改稿😀\n甲\n乙".as_bytes()))
    );
}
#[tokio::test]
async fn revision_restore_creates_new() {
    let (l, _, s) = populated().await;
    let updated = l
        .ok(
            "POST",
            &format!("/sections/{}/revisions", sid(&s)),
            None,
            json!({"base_revision_id":revision(&s),"text":"改稿"}),
            StatusCode::CREATED,
        )
        .await;
    let restored = l
        .ok(
            "POST",
            &format!("/sections/{}/revisions/{}/restore", sid(&s), revision(&s)),
            None,
            json!({"base_revision_id":revision(&updated)}),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(restored["current_revision"]["number"], 3);
    let list = l
        .ok(
            "GET",
            &format!("/sections/{}/revisions?limit=1", sid(&s)),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(list["items"][0]["restored_from_number"], 1);
    assert_eq!(list["items"][0]["origin"], "restore");
    let next = l
        .ok(
            "GET",
            &format!(
                "/sections/{}/revisions?cursor={}",
                sid(&s),
                list["next_cursor"].as_str().unwrap()
            ),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(next["items"][0]["number"], 2);
    let text = l
        .ok(
            "GET",
            &format!("/sections/{}/text", sid(&s)),
            None,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(text["text"], "初稿😀\n第二行");
}
#[tokio::test]
async fn limits_and_validation() {
    let (l, b, s) = populated().await;
    for title in ["".into(), "字".repeat(201)] {
        assert_eq!(
            l.request("POST", "/books", None, json!({"title":title}))
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    for (etag, status) in [
        (None, StatusCode::PRECONDITION_REQUIRED),
        (Some(99), StatusCode::PRECONDITION_FAILED),
    ] {
        assert_eq!(
            l.request(
                "PATCH",
                &format!("/books/{}", sid(&b)),
                etag,
                json!({"title":"改"})
            )
            .await
            .0,
            status
        );
    }
    for body in [
        json!({"title":null}),
        json!({}),
        json!({"unknown":1}),
        json!({"author":null}),
    ] {
        assert_eq!(
            l.request(
                "PATCH",
                &format!("/books/{}", sid(&b)),
                Some(version(&b)),
                body
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let (status, error, _) = l
        .request(
            "POST",
            &format!("/sections/{}/revisions", sid(&s)),
            None,
            json!({"base_revision_id":revision(&s),"text":"字".repeat(500001)}),
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error["error"]["code"], "SECTION_TOO_LARGE");
    assert_eq!(
        l.as_user(
            "POST",
            "/books",
            None,
            json!({"title":"书"}),
            &l.cookie,
            "",
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        l.as_user("GET", "/books", None, Value::Null, "", "", None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    for uri in ["/books?limit=0", "/books?limit=101"] {
        assert_eq!(
            l.request("GET", uri, None, Value::Null).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}
#[tokio::test]
async fn prev_next_across_chapters_skips_empty() {
    let (l, b, s) = populated().await;
    let b = l.chapter(&b, "空章").await;
    let b = l.chapter(&b, "尾章").await;
    let last = l.section(chapter(&b, 2), "末节", "末").await;
    let first = l.get_section(sid(&s)).await;
    assert!(first["prev"].is_null());
    assert_eq!(first["next"]["section_id"], last["id"]);
    assert_eq!(last["prev"]["section_id"], s["id"]);
    assert!(last["next"].is_null());
}
#[tokio::test]
async fn cover_upload_replace_remove() {
    let l = Library::new().await;
    let b = l.book("封面").await;
    let (status, b, _) = l.upload(sid(&b), 1, &png()).await;
    assert_eq!(status, StatusCode::OK, "{b}");
    let url = b["cover_url"]
        .as_str()
        .unwrap()
        .strip_prefix("/api/v1")
        .unwrap();
    let (status, _, headers) = l.request("GET", url, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers["cache-control"],
        "private, max-age=31536000, immutable"
    );
    let path: String = sqlx::query_scalar("SELECT cover_path FROM books WHERE id=?")
        .bind(sid(&b))
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    let image = image::load_from_memory(&std::fs::read(l.f.files.resolve(&path).unwrap()).unwrap())
        .unwrap();
    assert_eq!(image.width(), 1200);
    let (status, new, _) = l.upload(sid(&b), version(&b), &png()).await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(new["cover_url"], b["cover_url"]);
    assert_eq!(
        l.request("GET", url, None, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    let b = l
        .ok(
            "DELETE",
            &format!("/books/{}/cover", sid(&new)),
            Some(version(&new)),
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert!(b["cover_url"].is_null());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM file_deletions")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(count, 2);
    assert!(l.f.files.resolve(&path).unwrap().exists());
    l.f.files.drain_deletions(&l.f.pool).await.unwrap();
    assert!(!l.f.files.resolve(&path).unwrap().exists());
    assert_eq!(
        l.upload(sid(&b), version(&b), b"invalid").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
