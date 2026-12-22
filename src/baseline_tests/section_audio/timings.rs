use super::*;

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timings_fifo_returns_opaque_missing_without_waiting_for_a_writer() {
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let backing = a.f.files.resolve(&format!("audio/{id}.mp3")).unwrap();
    std::fs::remove_file(&backing).unwrap();
    let name = std::ffi::CString::new(backing.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let (done, wait) = std::sync::mpsc::channel();
    // Even a regressed blocking open is safely released, rather than stranding
    // Tokio's blocking pool during runtime teardown after a failed assertion.
    let rescue = std::thread::spawn(move || {
        if wait.recv_timeout(std::time::Duration::from_secs(2)).is_ok() {
            return false;
        }
        let _writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(backing)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        true
    });
    let path = format!("/audio/{id}/timings?format=stored-chunks-v1");
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1{path}"))
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    let _ = done.send(());
    assert!(
        !rescue.join().unwrap(),
        "timing projection waited for FIFO writer"
    );
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert!(body.get("chunks").is_none());
}

#[tokio::test]
async fn timings_return_exact_asset_revision_and_safe_legacy_fallback() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let path = format!("/audio/{id}/timings?format=stored-chunks-v1");
    let (status, empty) = a.call("GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["quality"], "unavailable");
    assert_eq!(empty["chunks"], json!([]));
    let map = json!([{"start_char":0,"end_char":2,"start_ms":0,"end_ms":321},{"start_char":2,"end_char":4,"start_ms":321,"end_ms":876}]);
    sqlx::query("UPDATE audio_renditions SET chunk_map_json=? WHERE id=?")
        .bind(map.to_string())
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let new = a.edit().await;
    let (_, old) = a.call("GET", &path, Value::Null).await;
    assert_eq!(old["chunks"], map);
    assert_eq!(old["revision_id"], a.r);
    assert_eq!(old["current_revision_id"], new);
    assert_eq!(old["quality"], "chunk");
    assert_eq!(
        old["duration_ms"], 1000,
        "merged duration does not rescale 876ms boundary"
    );
    assert_eq!(old["cue_version"], "stored-chunks-v1");
    assert!(old.get("text").is_none());
    let new_id = a.audio(&new, 2).await;
    let (_, fresh) = a
        .call(
            "GET",
            &format!("/audio/{new_id}/timings?format=stored-chunks-v1"),
            Value::Null,
        )
        .await;
    assert_eq!(fresh["revision_id"], new);
    assert_eq!(
        fresh["quality"], "unavailable",
        "new generations do not borrow old maps"
    );
    std::fs::remove_file(a.f.files.resolve(&format!("audio/{id}.mp3")).unwrap()).unwrap();
    assert_eq!(
        a.call("GET", &path, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    let backing = a.f.files.resolve(&format!("audio/{id}.mp3")).unwrap();
    std::fs::write(&backing, []).unwrap();
    let (status, empty) = a.call("GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["quality"], "unavailable");
    assert_eq!(empty["chunks"], json!([]));
    std::fs::remove_file(&backing).unwrap();
    std::fs::create_dir(&backing).unwrap();
    let (status, directory) = a.call("GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(directory.get("chunks").is_none());
}

#[tokio::test]
async fn timings_owner_active_book_and_current_location_are_required() {
    for format in ["", "?format=audio-timings-v1", "?format=stored-chunks-v1"] {
        let a = AudioFixture::new().await;
        let id = a.audio(&a.r, 1).await;
        let path = format!("/audio/{id}/timings{format}");
        let (status, _, _) = a.f.call("GET", &path, "", "", None, Value::Null).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        // A second private owner is indistinguishable from a missing rendition.
        sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,active,must_change_password,created_at_ms,updated_at_ms) SELECT 'other','other','other','other',password_hash,'user',1,0,created_at_ms,updated_at_ms FROM users LIMIT 1").execute(&a.f.pool).await.unwrap();
        let (_, cookie) = a.f.login("other", PASSWORD).await;
        assert_eq!(
            a.f.call("GET", &path, &cookie, "", None, Value::Null)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        sqlx::query("UPDATE books SET trashed_at_ms=1 WHERE id=?")
            .bind(&a.b)
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(
            a.call("GET", &path, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
        sqlx::query("UPDATE books SET trashed_at_ms=NULL WHERE id=?")
            .bind(&a.b)
            .execute(&a.f.pool)
            .await
            .unwrap();
        // Move the section to another owned book while the historical asset still
        // names the previous book. It must not remain a usable timing asset.
        let (_, b, _) =
            a.f.call(
                "POST",
                "/books",
                &a.c,
                &a.t,
                None,
                json!({"title":"目标书"}),
            )
            .await;
        let destination = b["id"].as_str().unwrap();
        let chapter: String = sqlx::query_scalar("SELECT chapter_id FROM sections WHERE id=?")
            .bind(&a.s)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE chapters SET book_id=? WHERE id=?")
            .bind(destination)
            .bind(&chapter)
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert_eq!(
            a.call("GET", &path, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
        a.call("DELETE", &format!("/audio/{id}"), Value::Null).await;
        assert_eq!(
            a.call("GET", &path, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
    }
}
