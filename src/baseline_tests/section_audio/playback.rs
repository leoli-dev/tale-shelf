use super::*;
fn update(id: &str, position: i64, ts: i64) -> Value {
    json!({"rendition_id":id,"position_ms":position,"duration_ms":1000,"completed":position==1000,"client_ts_ms":ts})
}
#[tokio::test]
async fn resume_listening_recency_owner_and_deleted_audio() {
    let a = AudioFixture::new().await;
    let book_resume = format!("/books/{}/resume", a.b);
    assert_eq!(
        a.call("GET", &book_resume, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        a.call(
            "GET",
            "/books/00000000-0000-0000-0000-000000000000/resume",
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let id = a.audio(&a.r, 1).await;
    assert_eq!(
        a.call("GET", "/me/resume", Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    a.call("PUT", "/playback/progress", update(&id, 500, 1))
        .await;
    sqlx::query("UPDATE audio_renditions SET reference_voice_name='个人声音',preset_name='旧预设' WHERE id=?").bind(&id).execute(&a.f.pool).await.unwrap();
    let (_, resume) = a.call("GET", "/me/resume", Value::Null).await;
    assert_eq!(resume["listen"]["voice_display_name"], "个人声音");
    assert_eq!(resume["kind"], "listen");
    assert_eq!(resume["listen"]["rendition_id"], id);
    assert_eq!(resume["listen"]["duration_ms"], 1000);
    assert_eq!(a.call("GET", &book_resume, Value::Null).await.1, resume);
    let (_, books) = a.call("GET", "/books?sort=activity", Value::Null).await;
    assert_eq!(books["items"][0]["has_listening"], true);
    a.call(
        "PUT",
        &format!("/books/{}/reading-progress", a.b),
        json!({"section_id":a.s,"revision_id":a.r,"char_offset":1,"client_ts_ms":1}),
    )
    .await;
    for (reading, listening, kind) in [(20, 10, "read"), (10, 20, "listen"), (20, 20, "listen")] {
        sqlx::query("UPDATE reading_progress SET updated_at_ms=?")
            .bind(reading)
            .execute(&a.f.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE listening_state SET updated_at_ms=?")
            .bind(listening)
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(
            a.call("GET", "/me/resume", Value::Null).await.1["kind"],
            kind
        );
        assert_eq!(
            a.call("GET", &book_resume, Value::Null).await.1["kind"],
            kind
        );
    }
    let (other, cookie) = a.f.login("admin", PASSWORD).await;
    // A second actor cannot see the owner checkpoint or use its cursor.
    let (_,created,_)=a.f.call("POST","/admin/users",&cookie,other["csrf_token"].as_str().unwrap(),None,json!({"username":"resume-reader","display_name":"读者","role":"user","password":"synthetic-reader-password"})).await;
    let owner = created["id"].as_str().unwrap();
    sqlx::query("UPDATE books SET owner_id=? WHERE id=?")
        .bind(owner)
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("GET", "/me/resume", Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        a.call("GET", &book_resume, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(
        a.call("GET", "/books?sort=activity", Value::Null).await.1["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE books SET owner_id=? WHERE id=?")
        .bind(&a.u)
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM audio_renditions WHERE id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (_, resume) = a.call("GET", "/me/resume", Value::Null).await;
    assert_eq!(resume["kind"], "read");
    assert_eq!(a.call("GET", &book_resume, Value::Null).await.1, resume);
    sqlx::query("DELETE FROM sections WHERE id=?")
        .bind(&a.s)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("GET", "/me/resume", Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
}
#[tokio::test]
async fn completed_queue_result_projection_clears_deleted_rendition() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let job = a.generate("synthetic-playable-result").await;
    let job_id = job["id"].as_str().unwrap();
    sqlx::query(
        "UPDATE tts_jobs SET status='completed',result_rendition_id=?,finished_at_ms=? WHERE id=?",
    )
    .bind(&id)
    .bind(crate::auth::now_ms())
    .bind(job_id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let (_, before) = a.call("GET", &format!("/jobs/{job_id}"), Value::Null).await;
    assert_eq!(before["result_rendition_id"], id);
    assert_eq!(
        a.call("DELETE", &format!("/audio/{id}"), Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, after) = a.call("GET", &format!("/jobs/{job_id}"), Value::Null).await;
    assert_eq!(after["status"], "completed");
    assert!(after["result_rendition_id"].is_null());
    let (_, queue) = a.call("GET", "/queue", Value::Null).await;
    let row = queue["recent"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == job_id)
        .unwrap();
    assert!(row["result_rendition_id"].is_null());
    let historical: Option<String> =
        sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(job_id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(
        historical.as_deref(),
        Some(id.as_str()),
        "history remains in storage; projection exposes only playable results"
    );
}
#[tokio::test]
async fn progress_last_write_wins_and_listening_state() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let other = a.audio(&a.r, 2).await;
    for (r, p, t) in [
        (&id, 500, 20),
        (&id, 200, 10),
        (&id, 100, 20),
        (&other, 700, 30),
        (&id, 600, 25),
    ] {
        assert_eq!(
            a.call("PUT", "/playback/progress", update(r, p, t)).await.0,
            StatusCode::NO_CONTENT
        );
    }
    let (status, p) = a
        .call(
            "GET",
            &format!("/playback/progress?rendition_ids={id},{other}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p["items"][0]["position_ms"], 600);
    assert_eq!(p["items"][0]["client_ts_ms"], 25);
    let (_, l) = a
        .call("GET", &format!("/books/{}/listening", a.b), Value::Null)
        .await;
    assert_eq!(l["rendition_id"], other);
    assert_eq!(l["position_ms"], 700);
    assert_eq!(l["client_ts_ms"], 30);
    let (_, recent) = a.call("GET", "/playback/recent?limit=5", Value::Null).await;
    assert_eq!(recent["items"][0]["book_id"], a.b);
    for body in [
        update(&id, -1, 40),
        update(&id, 1001, 40),
        update(&id, 1, -1),
        json!({"rendition_id":id,"position_ms":0,"duration_ms":0,"completed":false,"client_ts_ms":40}),
        json!({"rendition_id":id,"position_ms":0,"duration_ms":1000,"completed":1,"client_ts_ms":40}),
    ] {
        assert!(a
            .call("PUT", "/playback/progress", body)
            .await
            .0
            .is_client_error());
    }
    for path in [
        "/playback/progress?rendition_ids=",
        "/playback/recent?limit=0",
        "/playback/recent?limit=101",
    ] {
        assert!(a.call("GET", path, Value::Null).await.0.is_client_error());
    }
    assert_eq!(
        a.call("PUT", "/playback/progress", update(&id, 1000, 40))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, p) = a
        .call(
            "GET",
            &format!("/playback/progress?rendition_ids={id}"),
            Value::Null,
        )
        .await;
    assert_eq!(p["items"][0]["completed"], true);
    // Later client timestamps can explicitly rewind and clear completion.
    a.call("PUT", "/playback/progress", update(&id, 0, 41))
        .await;
    let (_, p) = a
        .call(
            "GET",
            &format!("/playback/progress?rendition_ids={id}"),
            Value::Null,
        )
        .await;
    assert_eq!(p["items"][0]["completed"], false);
    assert_eq!(p["items"][0]["position_ms"], 0);
}
#[tokio::test]
async fn progress_cascade_on_rendition_delete() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    a.call("PUT", "/playback/progress", update(&id, 500, 20))
        .await;
    assert_eq!(
        a.call("DELETE", &format!("/audio/{id}"), Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    for table in ["playback_progress", "listening_state"] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&a.f.pool)
                .await
                .unwrap(),
            0
        );
    }
    assert_eq!(
        a.call("GET", &format!("/books/{}/listening", a.b), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn playback_owner_isolation() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    a.call("PUT", "/playback/progress", update(&id, 500, 20))
        .await;
    let (status,_,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"other","display_name":"合成家人","password":"synthetic-other-password","role":"user"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (session, c) = a.f.login("other", "synthetic-other-password").await;
    let(_,_,c)=a.f.call("POST","/auth/password",&c,session["csrf_token"].as_str().unwrap(),None,json!({"current_password":"synthetic-other-password","new_password":"synthetic-changed-password"})).await;
    for (method, path, body) in [
        (
            "GET",
            format!("/playback/progress?rendition_ids={id}"),
            Value::Null,
        ),
        ("GET", format!("/books/{}/listening", a.b), Value::Null),
        ("PUT", "/playback/progress".into(), update(&id, 800, 30)),
    ] {
        let (_, session, _) =
            a.f.call("GET", "/auth/session", &c, "", None, Value::Null)
                .await;
        assert_eq!(
            a.f.call(
                method,
                &path,
                &c,
                session["csrf_token"].as_str().unwrap(),
                None,
                body
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    let (_, recent, _) =
        a.f.call("GET", "/playback/recent", &c, "", None, Value::Null)
            .await;
    assert_eq!(recent["items"], json!([]));
    assert_eq!(
        a.f.call(
            "PUT",
            "/playback/progress",
            &a.c,
            "",
            None,
            update(&id, 0, 99)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}
#[tokio::test]
async fn export_contract_fixtures_playback() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let input = update(&id, 400, 20);
    let mut wires = Vec::new();
    let mut outputs = Vec::new();
    for (method, path, template, body) in [
        (
            "PUT",
            "/playback/progress".to_owned(),
            "/playback/progress",
            input.clone(),
        ),
        (
            "GET",
            format!("/playback/progress?rendition_ids={id}"),
            "/playback/progress",
            Value::Null,
        ),
        (
            "GET",
            format!("/books/{}/listening", a.b),
            "/books/{id}/listening",
            Value::Null,
        ),
        (
            "GET",
            "/playback/recent?limit=5".into(),
            "/playback/recent",
            Value::Null,
        ),
    ] {
        let (status, response) = a.call(method, &path, body.clone()).await;
        assert!(status.is_success());
        wires.push(json!({"path":template,"method":method.to_lowercase(),"status":status.as_u16(),"request":body,"response":response}));
        outputs.push(response);
    }
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let parent = std::path::Path::new(&path).parent().unwrap();
        std::fs::write(parent.join("playback-dto.json"),serde_json::to_vec_pretty(&json!({"PlaybackUpdate":input,"PlaybackProgress":outputs[1]["items"][0],"ListeningState":outputs[2],"RecentListening":outputs[3]["items"][0]})).unwrap()).unwrap();
        std::fs::write(
            parent.join("playback-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}
