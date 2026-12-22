use super::tts::{admin, fixture};
use super::*;
#[tokio::test]
async fn voice_override_http_is_admin_provider_and_version_scoped() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (status, p, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"合成来源"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let pid = p["id"].as_str().unwrap();
    let (_, page, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{pid}/voices"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    let vid = page["items"][0]["id"].as_str().unwrap();
    let path = format!("/admin/tts/providers/{pid}/voices/{vid}");
    for (cookie, csrf, etag, status) in [
        ("", "", Some("\"1\""), StatusCode::UNAUTHORIZED),
        (&*c, "", Some("\"1\""), StatusCode::FORBIDDEN),
        (&*c, &*t, None, StatusCode::PRECONDITION_REQUIRED),
        (&*c, &*t, Some("\"9\""), StatusCode::PRECONDITION_FAILED),
    ] {
        let (got, _, _) = f
            .call(
                "PATCH",
                &path,
                cookie,
                csrf,
                etag,
                json!({"language_override":"unknown"}),
            )
            .await;
        assert_eq!(got, status);
    }
    let (status, p2, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"其他合成来源"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let foreign = format!(
        "/admin/tts/providers/{}/voices/{vid}",
        p2["id"].as_str().unwrap()
    );
    assert_eq!(
        f.call(
            "PATCH",
            &foreign,
            &c,
            &t,
            Some("\"1\""),
            json!({"language_override":"en"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    for input in [
        json!({}),
        json!({"other":null}),
        json!({"language_override":""}),
        json!({"language_override":true}),
        json!({"gender_override":"other"}),
    ] {
        assert_eq!(
            f.call("PATCH", &path, &c, &t, Some("\"1\""), input).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let (status, row, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            Some("\"1\""),
            json!({"language_override":"unknown","gender_override":"male"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(row["language"].is_null());
    assert_eq!(row["gender"], "male");
    let (status, _, _) = f
        .call(
            "POST",
            &format!("/admin/tts/providers/{pid}/refresh"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, page, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{pid}/voices?language=unknown&gender=male"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], vid);
    let (status, row, _) = f
        .call(
            "PATCH",
            &path,
            &c,
            &t,
            Some("\"2\""),
            json!({"language_override":null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(row["gender_override"], "male");
    assert!(row["language_override"].is_null());
    sqlx::query("INSERT INTO users(id,username,username_normalized,display_name,role,password_hash,must_change_password,created_at_ms,updated_at_ms) SELECT ?,'viewer','viewer','家人','user',password_hash,0,1,1 FROM users WHERE username='admin'").bind(uuid::Uuid::new_v4().to_string()).execute(&f.pool).await.unwrap();
    let (user, cookie) = f.login("viewer", PASSWORD).await;
    assert_eq!(
        f.call(
            "PATCH",
            &path,
            &cookie,
            user["csrf_token"].as_str().unwrap(),
            Some("\"3\""),
            json!({"language_override":"en"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}
