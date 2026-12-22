mod acoustics;
use super::*;
async fn wire(
    a: &AudioFixture,
    method: &str,
    path: &str,
    template: &str,
    body: Value,
    range: Option<&str>,
    records: &mut Vec<Value>,
) -> Value {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("cookie", &a.c)
        .header("origin", "https://localhost")
        .header("x-csrf-token", &a.t)
        .header("content-type", "application/json");
    if let Some(range) = range {
        request = request.header("range", range);
    }
    let res =
        a.f.app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
    let status = res.status().as_u16();
    let headers: serde_json::Map<String, Value> = res
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap())))
        .collect();
    let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
    let binary = headers.get("content-type") == Some(&json!("audio/mpeg"));
    let output = if bytes.is_empty() || binary {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    records.push(json!({"path":template,"method":method.to_lowercase(),"status":status,"request":body,"response":output,"headers":headers,"bytes":bytes.len(),"range":range,"binary":binary}));
    output
}
#[tokio::test]
async fn export_contract_fixtures_section_audio() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let _ = a.generate("synthetic-wire-audio").await;
    let mut wires = Vec::new();
    let timings = wire(
        &a,
        "GET",
        &format!("/audio/{id}/timings?format=stored-chunks-v1"),
        "/audio/{id}/timings",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    assert_eq!(timings["quality"], "unavailable");
    sqlx::query("UPDATE audio_renditions SET chunk_map_json=? WHERE id=?")
        .bind(json!([{"start_char":0,"end_char":2,"start_ms":0,"end_ms":321},{"start_char":2,"end_char":4,"start_ms":321,"end_ms":876}]).to_string())
        .bind(&id).execute(&a.f.pool).await.unwrap();
    let timings = wire(
        &a,
        "GET",
        &format!("/audio/{id}/timings?format=stored-chunks-v1"),
        "/audio/{id}/timings",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    assert_eq!(timings["quality"], "chunk");
    // Published Factory reports expose bounded metadata, paginated warnings,
    // and the exact raw documents through owner-scoped routes.
    let timeline_doc = json!({"version":1,"task_id":"synthetic-task","chunks":[]}).to_string();
    let quality_doc = json!({"version":1,"verdict":"passed_with_warnings","summary":{"total_chars":4,"failed_chars":3,"failed_segments":1,"failed_char_percent":75.0,"max_failed_char_percent":80.0}}).to_string();
    let warning = json!({"ordinal":0,"chunk":0,"attempt":1,"aligned":true,"marks":0,"start_char":0,"end_char":3,"start_utf16":0,"end_utf16":3,"start_ms":0,"end_ms":500,"chars":3,"reasons":["pace"],"repair_round":0,"restored":null});
    let summary = json!({"total_chars":4,"failed_chars":3,"failed_segments":1,"failed_char_percent":75.0,"max_failed_char_percent":80.0});
    let blank = "a".repeat(64);
    use sha2::Digest as _;
    let sha = |text: &str| format!("{:x}", sha2::Sha256::digest(text.as_bytes()));
    sqlx::query("INSERT INTO tts_factory_reports(rendition_id,job_id,task_id,resource_id,revision_id,request_sha256,text_sha256,audio_sha256,timeline_sha256,quality_sha256,timeline_json,quality_json,summary_json,verdict,warnings_json,warning_count,duration_ms,samples,created_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&id).bind("synthetic-job").bind("synthetic-task").bind("synthetic-resource").bind(&a.r)
        .bind(&blank).bind(&blank).bind(&blank)
        .bind(sha(&timeline_doc)).bind(sha(&quality_doc))
        .bind(&timeline_doc).bind(&quality_doc).bind(summary.to_string())
        .bind("passed_with_warnings").bind(json!([warning]).to_string()).bind(1i64)
        .bind(1000i64).bind(24000i64).bind(1i64)
        .execute(&a.f.pool).await.unwrap();
    let path = format!("/sections/{}/audio", a.s);
    let view = wire(
        &a,
        "GET",
        &path,
        "/sections/{id}/audio",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    wire(
        &a,
        "PUT",
        &format!("{path}/selection"),
        "/sections/{id}/audio/selection",
        json!({"rendition_id":id}),
        None,
        &mut wires,
    )
    .await;
    wire(
        &a,
        "PUT",
        &format!("{path}/selection"),
        "/sections/{id}/audio/selection",
        json!({"rendition_id":null}),
        None,
        &mut wires,
    )
    .await;
    wire(
        &a,
        "PUT",
        &format!("{path}/selection"),
        "/sections/{id}/audio/selection",
        json!({"rendition_id":"absent"}),
        None,
        &mut wires,
    )
    .await;
    let path = format!("/books/{}/tts-defaults", a.b);
    wire(
        &a,
        "GET",
        &path,
        "/books/{id}/tts-defaults",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    let defaults = wire(
        &a,
        "PUT",
        &path,
        "/books/{id}/tts-defaults",
        a.selection(&a.m, "fake-low", json!({})).await,
        None,
        &mut wires,
    )
    .await;
    wire(
        &a,
        "GET",
        &path,
        "/books/{id}/tts-defaults",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    wire(
        &a,
        "PUT",
        &path,
        "/books/{id}/tts-defaults",
        json!({"model_id":a.m,"voice_key":"missing","options":{}}),
        None,
        &mut wires,
    )
    .await;
    // an explicit `reference_voice_id: null` clears the
    // stored default while an omitted field keeps it; both stay 200s and the
    // request shape stays contract-valid.
    let mut cleared = a.selection(&a.m, "fake-low", json!({})).await;
    cleared["reference_voice_id"] = Value::Null;
    let cleared = wire(
        &a,
        "PUT",
        &path,
        "/books/{id}/tts-defaults",
        cleared,
        None,
        &mut wires,
    )
    .await;
    assert!(cleared["reference_voice_id"].is_null());
    for r in [
        None,
        Some("bytes=0-99"),
        Some("bytes=-100"),
        Some("bytes=250-"),
        Some("bytes=0-1,3-4"),
    ] {
        wire(
            &a,
            "GET",
            &format!("/audio/{id}/file"),
            "/audio/{id}/file",
            Value::Null,
            r,
            &mut wires,
        )
        .await;
    }
    let quality = wire(
        &a,
        "GET",
        &format!("/audio/{id}/quality"),
        "/audio/{id}/quality",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    assert_eq!(quality["verdict"], "passed_with_warnings");
    assert_eq!(quality["warning_count"], 1);
    let warnings = wire(
        &a,
        "GET",
        &format!("/audio/{id}/quality/warnings"),
        "/audio/{id}/quality/warnings",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    assert_eq!(warnings["items"][0]["start_utf16"], 0);
    let raw_quality = wire(
        &a,
        "GET",
        &format!("/audio/{id}/reports/quality"),
        "/audio/{id}/reports/{part}",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    assert_eq!(
        raw_quality,
        serde_json::from_str::<Value>(&quality_doc).unwrap()
    );
    let raw_timeline = wire(
        &a,
        "GET",
        &format!("/audio/{id}/reports/timeline"),
        "/audio/{id}/reports/{part}",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    assert_eq!(
        raw_timeline,
        serde_json::from_str::<Value>(&timeline_doc).unwrap()
    );
    super::conditionals::checks(&a, &id, &mut wires).await;
    wire(
        &a,
        "DELETE",
        &format!("/audio/{id}"),
        "/audio/{id}",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    wire(
        &a,
        "GET",
        &format!("/audio/{id}/file"),
        "/audio/{id}/file",
        Value::Null,
        None,
        &mut wires,
    )
    .await;
    acoustics::checks(&a, &mut wires).await;
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(parent.join("audio-dto.json"),serde_json::to_vec_pretty(&json!({"SectionAudio":view,"AudioRendition":view["items"][0],"BookTtsDefaults":defaults,"PlaybackTimings":timings})).unwrap()).unwrap();
        std::fs::write(
            parent.join("audio-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
