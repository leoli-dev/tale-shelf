use super::*;
struct Case {
    name: &'static str,
    method: &'static str,
    headers: Vec<(&'static str, String)>,
    status: u16,
    bytes: usize,
}
pub(super) async fn checks(a: &AudioFixture, id: &str, wires: &mut Vec<Value>) {
    let tag = format!("\"{id}\"");
    let get = |name, headers, status, bytes| Case {
        name,
        method: "GET",
        headers,
        status,
        bytes,
    };
    let head = |name, headers, status| Case {
        name,
        method: "HEAD",
        headers,
        status,
        bytes: 0,
    };
    let range = || ("range", "bytes=0-99".into());
    let cases = vec![
        get("full", vec![], 200, 250),
        get("single", vec![range()], 206, 100),
        get("suffix", vec![("range", "bytes=-100".into())], 206, 100),
        get("strong match", vec![("if-none-match", tag.clone())], 304, 0),
        get(
            "weak match",
            vec![("if-none-match", format!("W/{tag}"))],
            304,
            0,
        ),
        get(
            "list with opaque comma",
            vec![("if-none-match", format!("\"other,tag\", W/{tag}"))],
            304,
            0,
        ),
        get("wildcard", vec![("if-none-match", "*".into())], 304, 0),
        get(
            "multiple none-match lines",
            vec![
                ("if-none-match", "\"other\"".into()),
                ("if-none-match", tag.clone()),
            ],
            304,
            0,
        ),
        get(
            "nonmatch",
            vec![("if-none-match", "\"other\"".into())],
            200,
            250,
        ),
        get(
            "nonmatch and range",
            vec![("if-none-match", "\"other\"".into()), range()],
            206,
            100,
        ),
        get(
            "malformed none-match",
            vec![("if-none-match", format!("{tag} invalid"))],
            200,
            250,
        ),
        get(
            "condition before invalid range",
            vec![
                ("if-none-match", tag.clone()),
                ("range", "bytes=999-".into()),
            ],
            304,
            0,
        ),
        get(
            "condition before multiple if-range",
            vec![
                ("if-none-match", tag.clone()),
                range(),
                ("if-range", tag.clone()),
                ("if-range", tag.clone()),
            ],
            304,
            0,
        ),
        get(
            "if-range match",
            vec![range(), ("if-range", tag.clone())],
            206,
            100,
        ),
        get(
            "if-range nonmatch",
            vec![range(), ("if-range", "\"other\"".into())],
            200,
            250,
        ),
        get(
            "if-range optional whitespace",
            vec![range(), ("if-range", format!(" \t{tag} \t"))],
            206,
            100,
        ),
        get(
            "if-range weak",
            vec![range(), ("if-range", format!("W/{tag}"))],
            200,
            250,
        ),
        get(
            "if-range invalid",
            vec![range(), ("if-range", "invalid".into())],
            200,
            250,
        ),
        get(
            "if-range date",
            vec![
                range(),
                ("if-range", "Wed, 21 Oct 2015 07:28:00 GMT".into()),
            ],
            200,
            250,
        ),
        get(
            "if-range duplicate match",
            vec![
                range(),
                ("if-range", tag.clone()),
                ("if-range", tag.clone()),
            ],
            200,
            250,
        ),
        get(
            "if-range duplicate nonmatch",
            vec![
                range(),
                ("if-range", tag.clone()),
                ("if-range", "\"other\"".into()),
            ],
            200,
            250,
        ),
        get(
            "if-range combined",
            vec![range(), ("if-range", format!("{tag}, \"other\""))],
            200,
            250,
        ),
        get(
            "if-range mismatch ignores unsatisfiable range",
            vec![
                ("range", "bytes=999-".into()),
                ("if-range", "invalid".into()),
            ],
            200,
            250,
        ),
        head("head full", vec![], 200),
        head("head ignores range", vec![range()], 200),
        head(
            "head ignores unsatisfiable range",
            vec![("range", "bytes=999-".into())],
            200,
        ),
        head("head ignores multiple ranges", vec![range(), range()], 200),
        head(
            "head ignores multiple if-range",
            vec![
                range(),
                ("if-range", tag.clone()),
                ("if-range", tag.clone()),
            ],
            200,
        ),
        head(
            "head matching condition before range",
            vec![
                ("if-none-match", tag.clone()),
                ("range", "bytes=999-".into()),
            ],
            304,
        ),
        head(
            "head nonmatching condition",
            vec![
                ("if-none-match", "\"other\"".into()),
                ("range", "bytes=999-".into()),
            ],
            200,
        ),
    ];
    for case in cases {
        let mut request = Request::builder()
            .method(case.method)
            .uri(format!("/api/v1/audio/{id}/file"))
            .header("cookie", &a.c);
        for (k, v) in &case.headers {
            request = request.header(*k, v);
        }
        let response =
            a.f.app
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
        assert_eq!(response.status().as_u16(), case.status, "{}", case.name);
        let headers: serde_json::Map<String, Value> = response
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap())))
            .collect();
        for (name, value) in [
            ("vary", "Cookie"),
            ("etag", tag.as_str()),
            ("cache-control", "private, max-age=31536000, immutable"),
            ("accept-ranges", "bytes"),
            ("content-type", "audio/mpeg"),
        ] {
            assert_eq!(headers[name], value, "{} {name}", case.name);
        }
        if case.status == 200 {
            assert_eq!(headers["content-length"], "250");
        }
        if case.status != 206 {
            assert!(!headers.contains_key("content-range"));
        }
        if case.status == 304 {
            assert_eq!(headers["content-length"], "250");
        }
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        assert_eq!(bytes.len(), case.bytes, "{}", case.name);
        wires.push(json!({"case":case.name,"path":"/audio/{id}/file","method":case.method.to_lowercase(),"status":case.status,"request":null,"response":null,"headers":headers,"bytes":bytes.len(),"range":null,"binary":true,"request_headers":case.headers}));
    }
    // Preconditions never bypass normal owner/session/missing-file checks.
    let(status,_,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"conditional-reader","display_name":"合成家人","password":"synthetic-reader-password","role":"user"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (session, c) =
        a.f.login("conditional-reader", "synthetic-reader-password")
            .await;
    let(status,_,other)=a.f.call("POST","/auth/password",&c,session["csrf_token"].as_str().unwrap(),None,json!({"current_password":"synthetic-reader-password","new_password":"synthetic-reader-changed"})).await;
    assert_eq!(status, StatusCode::OK);
    for method in ["GET", "HEAD"] {
        for (cookie, resource, status) in [
            ("", id, 401),
            (other.as_str(), id, 404),
            (a.c.as_str(), "missing", 404),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(format!("/api/v1/audio/{resource}/file"))
                .header("cookie", cookie)
                .header("if-none-match", "*")
                .header("range", "bytes=999-")
                .body(Body::empty())
                .unwrap();
            let response = a.f.app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status().as_u16(), status);
            let headers: serde_json::Map<String, Value> = response
                .headers()
                .iter()
                .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap())))
                .collect();
            assert_eq!(headers["cache-control"], "private, no-store");
            assert!(!headers.contains_key("etag"));
            assert!(!headers.contains_key("content-range"));
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            if method == "HEAD" {
                assert!(bytes.is_empty());
            }
            let body = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            };
            wires.push(json!({"case":"opaque conditional failure","path":"/audio/{id}/file","method":method.to_lowercase(),"status":status,"request":null,"response":body,"headers":headers,"bytes":bytes.len(),"range":null,"binary":false}));
        }
    }
    let path = a.f.files.resolve(&format!("audio/{id}.mp3")).unwrap();
    std::fs::remove_file(path).unwrap();
    let request = Request::builder()
        .uri(format!("/api/v1/audio/{id}/file"))
        .header("cookie", &a.c)
        .header("if-none-match", "*")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        a.f.app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn audio_file_conditionals_and_head() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    checks(&a, &id, &mut Vec::new()).await;
}
