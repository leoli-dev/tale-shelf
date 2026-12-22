use super::*;
#[tokio::test]
async fn backups_admin_auth_csrf_single_active_and_retention_validation() {
    let f = Fixture::new().await;
    let (session, cookie) = f.login("admin", PASSWORD).await;
    let csrf = session["csrf_token"].as_str().unwrap();
    for path in [
        "/admin/backups",
        "/admin/backups/not-an-id/download",
        "/admin/backups/not-an-id/checksum",
    ] {
        assert_eq!(
            f.call("GET", path, "", "", None, Value::Null).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        f.call("POST", "/admin/backups", &cookie, "", None, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, list, _) = f
        .call("GET", "/admin/backups", &cookie, csrf, None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["keep_count"], 7);
    for n in [0, 31] {
        assert_eq!(
            f.call(
                "PATCH",
                "/admin/settings/backup",
                &cookie,
                csrf,
                None,
                json!({"keep_count":n})
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        f.call(
            "PATCH",
            "/admin/settings/backup",
            &cookie,
            csrf,
            None,
            json!({"keep_count":2})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (status, first, _) = f
        .call("POST", "/admin/backups", &cookie, csrf, None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = first["id"].as_str().unwrap();
    assert_eq!(
        f.call("POST", "/admin/backups", &cookie, csrf, None, Value::Null)
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        f.call(
            "DELETE",
            &format!("/admin/backups/{id}"),
            &cookie,
            csrf,
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        f.call(
            "GET",
            &format!("/admin/backups/{id}/download"),
            &cookie,
            csrf,
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    sqlx::query("UPDATE backups SET status='failed'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        f.call(
            "DELETE",
            &format!("/admin/backups/{id}"),
            &cookie,
            csrf,
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT value_json FROM system_settings WHERE key='backup_scratch_delete_queue'"
        )
        .fetch_one(&f.pool)
        .await
        .unwrap(),
        format!("[\"{id}\"]")
    );
    sqlx::query("UPDATE users SET role='user'")
        .execute(&f.pool)
        .await
        .unwrap();
    for (method, path, body) in [
        ("GET", "/admin/backups", Value::Null),
        ("POST", "/admin/backups", Value::Null),
        ("DELETE", "/admin/backups/id", Value::Null),
        ("GET", "/admin/backups/id/download", Value::Null),
        ("GET", "/admin/backups/id/checksum", Value::Null),
        ("PATCH", "/admin/settings/backup", json!({"keep_count":3})),
    ] {
        assert_eq!(
            f.call(method, path, &cookie, csrf, None, body).await.0,
            StatusCode::FORBIDDEN,
            "{method} {path}"
        );
    }
}
