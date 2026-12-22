use super::*;

#[tokio::test]
async fn export_contract_fixtures() {
    let f = Fixture::new().await;
    let (session, c) = f.login("admin", PASSWORD).await;
    let (_, user, _) = f
        .call(
            "GET",
            "/me",
            &c,
            session["csrf_token"].as_str().unwrap(),
            None,
            Value::Null,
        )
        .await;
    let (_, list, _) = f
        .call(
            "GET",
            "/admin/users",
            &c,
            session["csrf_token"].as_str().unwrap(),
            None,
            Value::Null,
        )
        .await;
    let (_, error, _) = f.call("GET", "/me", "", "", None, Value::Null).await;
    let fixtures =
        json!({"User":user,"AdminUser":list["items"][0],"Session":session,"Error":error});
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        std::fs::write(path, serde_json::to_vec_pretty(&fixtures).unwrap()).unwrap();
    }
    export_wire_fixtures().await;
}

#[allow(clippy::too_many_arguments)]
async fn wire_call(
    f: &Fixture,
    records: &mut Vec<Value>,
    method: &str,
    path: &str,
    contract_path: &str,
    cookie: &str,
    csrf: &str,
    etag: Option<&str>,
    body: Value,
) -> (StatusCode, Value, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("origin", "https://localhost")
        .header("content-type", "application/json");
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    if !csrf.is_empty() {
        request = request.header("x-csrf-token", csrf);
    }
    if let Some(etag) = etag {
        request = request.header("if-match", etag);
    }
    let response = f
        .app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let cookies = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let next_cookie = cookies
        .iter()
        .map(|v| v.split(';').next().unwrap())
        .filter(|v| !v.ends_with('='))
        .collect::<Vec<_>>()
        .join("; ");
    let masked = cookies
        .iter()
        .map(|v| {
            let (name, rest) = v.split_once('=').unwrap();
            format!("{name}=<synthetic>;{}", rest.split_once(';').unwrap().1)
        })
        .collect::<Vec<_>>();
    let headers = json!({"content-type":response.headers().get("content-type").map(|v|v.to_str().unwrap()),"ETag":response.headers().get("etag").map(|v|v.to_str().unwrap()),"Set-Cookie":masked});
    let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
    let value: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    records.push(json!({"path":contract_path,"method":method.to_lowercase(),"status":status.as_u16(),"request":{"body":body,"if_match":etag,"cookie_names":cookie.split(';').filter_map(|c|c.trim().split_once('=').map(|p|p.0)).collect::<Vec<_>>(),"csrf":!csrf.is_empty()},"response":{"headers":headers,"body":value}}));
    (status, value, next_cookie)
}
async fn export_wire_fixtures() {
    let f = Fixture::new().await;
    let mut records = Vec::new();
    let (_, anonymous, cookie) = wire_call(
        &f,
        &mut records,
        "GET",
        "/auth/session",
        "/auth/session",
        "",
        "",
        None,
        Value::Null,
    )
    .await;
    let token = anonymous["csrf_token"].as_str().unwrap();
    wire_call(
        &f,
        &mut records,
        "POST",
        "/auth/login",
        "/auth/login",
        "",
        token,
        None,
        json!({"username":"admin","password":PASSWORD}),
    )
    .await;
    let (status, session, cookie) = wire_call(
        &f,
        &mut records,
        "POST",
        "/auth/login",
        "/auth/login",
        &cookie,
        token,
        None,
        json!({"username":"admin","password":PASSWORD}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = session["csrf_token"].as_str().unwrap();
    wire_call(
        &f,
        &mut records,
        "POST",
        "/auth/login",
        "/auth/login",
        &cookie,
        token,
        None,
        json!({"username":"admin","password":PASSWORD}),
    )
    .await;
    let(status,user,_)=wire_call(&f,&mut records,"POST","/admin/users","/admin/users",&cookie,token,None,json!({"username":"partner","display_name":"家人","role":"user","password":"synthetic-user-password"})).await;
    assert_eq!(status, StatusCode::CREATED);
    wire_call(
        &f,
        &mut records,
        "GET",
        "/admin/users",
        "/admin/users",
        &cookie,
        token,
        None,
        Value::Null,
    )
    .await;
    let path = format!("/admin/users/{}", user["id"].as_str().unwrap());
    for (etag, body) in [
        (None, json!({"display_name":"新名字"})),
        (Some("\"99\""), json!({"display_name":"新名字"})),
        (Some("\"1\""), json!({"active":null})),
        (Some("\"1\""), json!({"display_name":"新名字"})),
    ] {
        wire_call(
            &f,
            &mut records,
            "PATCH",
            &path,
            "/admin/users/{id}",
            &cookie,
            token,
            etag,
            body,
        )
        .await;
    }
    wire_call(
        &f,
        &mut records,
        "POST",
        &format!("{path}/reset-password"),
        "/admin/users/{id}/reset-password",
        &cookie,
        token,
        None,
        json!({"password":"synthetic-reset-password"}),
    )
    .await;
    wire_call(
        &f,
        &mut records,
        "GET",
        "/me",
        "/me",
        &cookie,
        token,
        None,
        Value::Null,
    )
    .await;
    if let Ok(path) = std::env::var("TALESHELF_DTO_FIXTURES") {
        std::fs::write(
            std::path::Path::new(&path).with_file_name("wire.json"),
            serde_json::to_vec_pretty(&records).unwrap(),
        )
        .unwrap();
    }
}
