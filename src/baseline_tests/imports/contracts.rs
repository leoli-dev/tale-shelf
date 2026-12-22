use super::*;
#[tokio::test]
async fn export_contract_fixtures_imports() {
    let l = Imports::new().await;
    let bytes = b"[\xc1\x63\xc5\xe9]";
    let manifest = manifest(bytes);
    let i = l.create(bytes).await;
    let list = l
        .json(
            "GET",
            "/imports?status=uploading&limit=1",
            Value::Null,
            None,
            StatusCode::OK,
        )
        .await;
    let (s, uploaded, _) = l.upload(id(&i), bytes).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(uploaded["status"], "needs_encoding");
    let choice = json!({"encoding":"big5"});
    l.json(
        "PATCH",
        &format!("/imports/{}/files/0", id(&i)),
        choice.clone(),
        None,
        StatusCode::OK,
    )
    .await;
    l.json(
        "GET",
        &format!("/imports/{}", id(&i)),
        Value::Null,
        None,
        StatusCode::OK,
    )
    .await;
    // Wire fixture records retained recoding of a ready file, invalid text,
    // restored readiness, and the committed restriction using the same DTO.
    for encoding in ["utf-16be", "utf-8", "big5"] {
        l.json(
            "PATCH",
            &format!("/imports/{}/files/0", id(&i)),
            json!({"encoding":encoding}),
            None,
            StatusCode::OK,
        )
        .await;
    }
    let commit = json!({"skip_failed":false,"confirmed_factory_replacements":[{"idx":0,"encoding":"big5","count":2}]});
    l.json(
        "POST",
        &format!("/imports/{}/commit", id(&i)),
        json!({"skip_failed":false}),
        Some("contract-unconfirmed"),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    l.json(
        "POST",
        &format!("/imports/{}/commit", id(&i)),
        commit.clone(),
        Some("contract-commit-key"),
        StatusCode::CREATED,
    )
    .await;
    l.json(
        "PATCH",
        &format!("/imports/{}/files/0", id(&i)),
        choice.clone(),
        None,
        StatusCode::CONFLICT,
    )
    .await;
    l.json(
        "DELETE",
        &format!("/imports/{}", id(&i)),
        Value::Null,
        None,
        StatusCode::NO_CONTENT,
    )
    .await;
    let (s, preview, _) = l
        .call(
            "POST",
            "/imports/decode-preview",
            Value::Null,
            None,
            None,
            Some((
                "multipart/form-data; boundary=synthetic",
                multipart(bytes, "auto"),
            )),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    for (method, path, body) in [
        ("GET", "/imports/missing", Value::Null),
        ("PATCH", "/imports/missing/files/0", choice.clone()),
        ("POST", "/imports/missing/commit", commit.clone()),
        ("DELETE", "/imports/missing", Value::Null),
    ] {
        l.json(
            method,
            path,
            body,
            Some("missing-key-0001"),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
    l.json(
        "POST",
        "/imports",
        json!({"chapters":[]}),
        Some("invalid-create-key"),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let dto = json!({"ImportEncoding":"big5","ImportCandidate":uploaded["candidates"][0],"DecodePreview":preview,"FactoryReplacementCount":preview["factory_replacement_count"],"ImportFile":uploaded,"ImportCounts":i["counts"],"ImportSummary":list["items"][0],"ImportDetail":i,"ImportList":list,"ImportManifestFile":manifest["chapters"][0]["files"][0],"ImportCreate":manifest,"ImportCommit":commit,"ImportEncodingChoice":choice});
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(
            parent.join("import-dto.json"),
            serde_json::to_vec_pretty(&dto).unwrap(),
        )
        .unwrap();
        std::fs::write(
            parent.join("import-wire.json"),
            serde_json::to_vec_pretty(&*l.records.lock().unwrap()).unwrap(),
        )
        .unwrap();
    }
}
