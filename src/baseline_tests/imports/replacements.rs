use super::*;

const RAW: &str = "\u{feff}甲[乙]\r\n😀<|词|><|>\u{7}丙\t丁";
const CLEAN: &str = "甲【乙】\n😀<｜词｜><｜> 丙\t丁";
const COUNT: usize = 6;

#[tokio::test]
async fn preview_paste_and_txt_only_save_confirmed_replacements() {
    let l = Imports::new().await;
    let form = "multipart/form-data; boundary=synthetic";
    let (status, preview, _) = l
        .call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((form, multipart(RAW.as_bytes(), "auto"))),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["text"], CLEAN);
    assert_eq!(preview["factory_replacement_count"], COUNT);
    assert_eq!(preview["replacement_count"], 0);

    let book = l
        .json(
            "POST",
            "/books",
            json!({"title":"测试"}),
            None,
            StatusCode::CREATED,
        )
        .await;
    let (_, b, _) = l
        .call(
            "POST",
            &format!("/books/{}/chapters", id(&book)),
            json!({"title":"章"}),
            None,
            Some(1),
            None,
        )
        .await;
    let path = format!("/chapters/{}/sections", id(&b["chapters"][0]));
    for (version, source) in [(1, "paste"), (2, "import_txt")] {
        for confirmed in [None, Some(COUNT - 1), Some(COUNT)] {
            let mut body = json!({"title":"标题[原样]","text":RAW});
            let mut bytes = multipart(RAW.as_bytes(), "utf-8");
            if let Some(n) = confirmed {
                body["confirmed_factory_replacements"] = json!(n);
                let extra = format!("--synthetic\r\nContent-Disposition: form-data; name=\"confirmed_factory_replacements\"\r\n\r\n{n}\r\n");
                bytes.splice(0..0, extra.bytes());
            }
            let (s, v, _) = l
                .call(
                    "POST",
                    &path,
                    body,
                    None,
                    Some(version),
                    (source == "import_txt").then_some((form, bytes)),
                )
                .await;
            if confirmed != Some(COUNT) {
                assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
                assert_eq!(v["error"]["code"], "IMPORT_REPLACEMENTS_UNCONFIRMED");
                assert!(!v.to_string().contains("甲["));
                continue;
            }
            assert_eq!(s, StatusCode::CREATED, "{v}");
            assert_eq!(v["current_revision"]["origin"], source);
            if source == "paste" {
                assert_eq!(v["title"], "标题[原样]");
            }
            let saved = l
                .json(
                    "GET",
                    &format!("/sections/{}/text", id(&v)),
                    Value::Null,
                    None,
                    StatusCode::OK,
                )
                .await;
            assert_eq!(saved["text"], preview["text"]);
            assert_eq!(saved["char_count"], CLEAN.chars().count());
        }
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM section_revisions")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn folder_commit_binds_replacements_to_exact_ready_files_and_encodings() {
    let l = Imports::new().await;
    let mut input = manifest(RAW.as_bytes());
    let other = "保留 A | B".as_bytes();
    input["chapters"][0]["files"].as_array_mut().unwrap().extend([
        json!({"rel_path":"plain.txt","title":"无须替换","byte_size":other.len(),"sha256":hash(other)}),
        json!({"rel_path":"later.txt","title":"后上传","byte_size":3,"sha256":hash(b"[B]")}),
    ]);
    let task = l
        .json(
            "POST",
            "/imports",
            input,
            Some("replace-folder-create"),
            StatusCode::CREATED,
        )
        .await;
    let iid = id(&task);
    let (s, f, _) = l.upload(iid, RAW.as_bytes()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(f["factory_replacement_count"], COUNT);
    assert_eq!(f["sha256"], hash(RAW.as_bytes()));
    assert!(f.get("text").is_none());
    let (_, clean, _) = l
        .call(
            "PUT",
            &format!("/imports/{iid}/files/1"),
            Value::Null,
            None,
            None,
            Some(("application/octet-stream", other.to_vec())),
        )
        .await;
    assert_eq!(clean["factory_replacement_count"], 0);
    let path = format!("/imports/{iid}/commit");
    let first = json!({"idx":0,"encoding":"utf-8","count":COUNT});
    let last = json!({"idx":2,"encoding":"utf-8","count":2});
    for wrong in [
        json!([]),
        json!([{"idx":0,"encoding":"big5","count":COUNT}]),
        json!([last]),
        json!([first, first]),
    ] {
        let b = l
            .json(
                "POST",
                &path,
                json!({"skip_failed":true,"confirmed_factory_replacements":wrong}),
                Some("folder-before-confirm"),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        assert_eq!(b["error"]["code"], "IMPORT_REPLACEMENTS_UNCONFIRMED");
    }
    l.call(
        "PUT",
        &format!("/imports/{iid}/files/2"),
        Value::Null,
        None,
        None,
        Some(("application/octet-stream", b"[B]".to_vec())),
    )
    .await;
    let b = l
        .json(
            "POST",
            &path,
            json!({"skip_failed":true,"confirmed_factory_replacements":[first]}),
            Some("folder-stale-confirm"),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert_eq!(b["error"]["code"], "IMPORT_REPLACEMENTS_UNCONFIRMED");
    let books: i64 = sqlx::query_scalar("SELECT count(*) FROM books")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(books, 0);
    let body = json!({"skip_failed":false,"confirmed_factory_replacements":[first,last]});
    let b = l
        .json(
            "POST",
            &path,
            body.clone(),
            Some("folder-after-confirm"),
            StatusCode::CREATED,
        )
        .await;
    let replay = l
        .json(
            "POST",
            &path,
            body,
            Some("folder-after-confirm"),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(replay, b);
    let rows:Vec<(String,i64,String)>=sqlx::query_as("SELECT r.text,r.char_count,r.sha256 FROM section_revisions r JOIN sections s ON s.id=r.section_id ORDER BY s.position").fetch_all(&l.f.pool).await.unwrap();
    assert_eq!(rows.len(), 3);
    for ((text, count, digest), expected) in rows.into_iter().zip([CLEAN, "保留 A | B", "【B】"])
    {
        assert_eq!(text, expected);
        assert_eq!(count as usize, expected.chars().count());
        assert_eq!(digest, hash(expected.as_bytes()));
    }
}

#[tokio::test]
async fn previously_staged_text_requires_confirmation_and_preserves_bom() {
    let l = Imports::new().await;
    let task = l.create(b"[A]").await;
    let iid = id(&task);
    l.upload(iid, b"[A]").await;
    sqlx::query("UPDATE import_files SET factory_replacement_count=NULL,text=?,char_count=4 WHERE import_id=?")
        .bind("\u{feff}[A]").bind(iid).execute(&l.f.pool).await.unwrap();
    let detail = l
        .json(
            "GET",
            &format!("/imports/{iid}"),
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    assert_eq!(detail["files"][0]["factory_replacement_count"], 2);
    assert!(!detail.to_string().contains("[A]"));
    let p = format!("/imports/{iid}/commit");
    let b = l
        .json(
            "POST",
            &p,
            json!({"skip_failed":false}),
            Some("older-unconfirmed"),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert_eq!(b["error"]["code"], "IMPORT_REPLACEMENTS_UNCONFIRMED");
    l.json("POST",&p,json!({"skip_failed":false,"confirmed_factory_replacements":[{"idx":0,"encoding":"utf-8","count":2}]}),Some("older-confirmed"),StatusCode::CREATED).await;
    let saved: String = sqlx::query_scalar("SELECT text FROM section_revisions")
        .fetch_one(&l.f.pool)
        .await
        .unwrap();
    assert_eq!(saved, "\u{feff}【A】");
}
