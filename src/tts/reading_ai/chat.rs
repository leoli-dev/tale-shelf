use super::{hints, profile, *};
use serde_json::{json, Value};
use std::time::Instant;

#[derive(Serialize, Default)]
pub(super) struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct Report {
    profile_id: String,
    profile_version: i64,
    revision_id: Option<String>,
    pub(super) items: Vec<hints::Hint>,
    skipped: usize,
    checks: Vec<hints::Check>,
    usage: Usage,
    latency_ms: u64,
}

#[cfg(not(test))]
pub(super) const ORIGIN: &str = "https://api.openai.com";

// No arbitrary URLs or tool definitions. Keep this request compatible with
// the official Chat Completions endpoint and its strict structured outputs.
pub(super) fn request_body(model: &profile::Profile, text: &str, probe: bool) -> Value {
    let dictionary = hints::choices(text, probe);
    let mut data = json!({"text":text,"readings_map":dictionary});
    if probe {
        data["targets"] = json!(hints::targets());
    } else {
        data["focus"] = json!(hints::focus(text, &dictionary));
    }
    structured(
        model,
        hints::SYSTEM,
        data,
        "mandarin_readings",
        json!({
                "type":"object","additionalProperties":false,
                "properties":{"readings":{"type":"array","maxItems":32,"items":{
                    "type":"object","additionalProperties":false,
                    "properties":{"phrase":{"type":"string"},"character":{"type":"string"},"pinyin":{"type":"string"}},
                    "required":["phrase","character","pinyin"]
                }}},
                "required":["readings"]
        }),
    )
}

pub(super) fn structured(
    model: &profile::Profile,
    system: &str,
    data: Value,
    name: &str,
    schema: Value,
) -> Value {
    let mut body = json!({
        "model":model.model,
        "stream":false,
        "store":false,
        "max_completion_tokens": model.max_output_tokens,
        "messages":[
            {"role":"system","content":system},
            {"role":"user","content":data.to_string()}
        ],
        "response_format":{"type":"json_schema","json_schema":{
            "name":name,"strict":true,"schema":schema
        }}
    });
    // Reserve the limited output tokens for the annotated text itself.
    // Do not assume other selected models support this parameter.
    if model.model == "gpt-6-luna" {
        body["reasoning_effort"] = json!("none");
    }
    body
}

fn usage(response: &Value) -> Usage {
    let get = |name: &str| {
        response["usage"][name]
            .as_u64()
            .filter(|&v| v <= 9_007_199_254_740_991)
    };
    Usage {
        prompt_tokens: get("prompt_tokens"),
        completion_tokens: get("completion_tokens"),
        total_tokens: get("total_tokens"),
    }
}

pub(super) fn malformed() -> ApiError {
    fail(
        StatusCode::BAD_GATEWAY,
        "READING_AI_FORMAT",
        "所选服务未返回符合该步骤要求的数据，请核对模型和输出格式",
    )
}
fn offline() -> ApiError {
    fail(
        StatusCode::BAD_GATEWAY,
        "READING_AI_OFFLINE",
        "没有收到完整的服务响应，请核对接口地址和网络",
    )
}
pub(super) fn disconnected() -> ApiError {
    fail(
        StatusCode::BAD_GATEWAY,
        "WORKFLOW_CONNECT",
        "无法连接所选服务",
    )
}
fn upstream(e: reqwest::Error) -> ApiError {
    if e.is_connect() {
        return disconnected();
    }
    if e.is_timeout() {
        fail(
            StatusCode::GATEWAY_TIMEOUT,
            "READING_AI_TIMEOUT",
            "模型响应超时，本次请求可能已计费",
        )
    } else {
        offline()
    }
}
pub(super) fn decode(
    response: &Value,
    profile: &profile::Profile,
    text: &str,
    manual: &str,
    revision_id: Option<&str>,
    latency_ms: u64,
) -> Result<Report, ApiError> {
    let content = content(response)?;
    let (items, skipped) = hints::decode(content, text, manual).ok_or_else(malformed)?;
    let checks = if revision_id.is_none() {
        hints::check(&items)
    } else {
        Vec::new()
    };
    Ok(Report {
        profile_id: profile.id.clone(),
        profile_version: profile.version,
        revision_id: revision_id.map(str::to_owned),
        items,
        skipped,
        checks,
        usage: usage(response),
        latency_ms,
    })
}

pub(super) fn content(response: &Value) -> Result<&str, ApiError> {
    let first = &response["choices"][0];
    let message = &first["message"];
    if first["finish_reason"] != "stop"
        || message["role"] != "assistant"
        || !message["refusal"].is_null()
        || !(message["tool_calls"].is_null()
            || message["tool_calls"].as_array().is_some_and(Vec::is_empty))
        || !message["function_call"].is_null()
    {
        return Err(malformed());
    }
    message["content"].as_str().ok_or_else(malformed)
}

pub(super) fn request(
    path: &str,
    seconds: i64,
    key: &str,
) -> Result<reqwest::RequestBuilder, ApiError> {
    use std::time::Duration;
    #[cfg(not(test))]
    let base = ORIGIN;
    #[cfg(test)]
    let base = tests::SERVER
        .try_with(|addr| {
            assert!(addr.ip().is_loopback());
            format!("http://{addr}")
        })
        .map_err(|_| offline())?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(seconds as u64))
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| offline())?;
    let req = match path {
        "responses" | "audio/transcriptions" => client.post(format!("{base}/v1/{path}")),
        "models" => client.get(format!("{base}/v1/models")),
        "chat/completions" => client.post(format!("{base}/v1/chat/completions")),
        _ => return Err(invalid()),
    };
    Ok(req.bearer_auth(key))
}

pub(super) async fn send(req: reqwest::RequestBuilder, max: usize) -> Result<Value, ApiError> {
    // Never forward error content or headers. These may echo credentials or text.
    let mut res = req.send().await.map_err(upstream)?;
    match res.status().as_u16() {
        200 => {}
        401 | 403 => {
            return Err(fail(
                StatusCode::BAD_GATEWAY,
                "READING_AI_AUTH",
                "所选服务拒绝了密钥或模型权限",
            ))
        }
        402 | 429 => {
            return Err(fail(
                StatusCode::BAD_GATEWAY,
                "READING_AI_LIMIT",
                "所选服务忙、请求频率受限或可用额度不足",
            ))
        }
        400 | 404 | 422 => {
            return Err(fail(
                StatusCode::BAD_GATEWAY,
                "READING_AI_REQUEST",
                "请检查接口地址、模型权限和请求格式",
            ))
        }
        _ => return Err(offline()),
    }
    if res.content_length().is_some_and(|n| n > max as u64) {
        return Err(malformed());
    }
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(upstream)? {
        if data.len().saturating_add(chunk.len()) > max {
            return Err(malformed());
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| malformed())
}

#[derive(Serialize)]
pub(super) struct Catalog {
    models: Vec<String>,
    latency_ms: u64,
}

pub(super) async fn catalog(key: &str) -> Result<Catalog, ApiError> {
    let start = Instant::now();
    let response = send(request("models", 15, key)?, 1024 * 1024).await?;
    let models = response["data"].as_array().ok_or_else(malformed)?;
    // Model listing says nothing about Chat Completions or JSON Schema support.
    // Offer likely text models as suggestions and keep manual entry available.
    let mut models: Vec<_> = models
        .iter()
        .filter_map(|m| m["id"].as_str())
        .filter(|m| {
            profile::valid_model(m)
                && m.starts_with("gpt-")
                && !m.contains(key)
                && ![
                    "audio",
                    "tts",
                    "transcribe",
                    "realtime",
                    "image",
                    "search",
                    "codex",
                    "embedding",
                ]
                .iter()
                .any(|name| m.contains(name))
        })
        .map(str::to_owned)
        .collect();
    models.sort();
    models.dedup();
    models.truncate(512);
    Ok(Catalog {
        models,
        latency_ms: start.elapsed().as_millis() as u64,
    })
}

pub(super) async fn call(
    conn: &profile::Connection,
    text: &str,
    manual: &str,
    revision_id: Option<&str>,
) -> Result<Report, ApiError> {
    let start = Instant::now();
    let p = &conn.view;
    let outer = completion(conn, request_body(p, text, revision_id.is_none())).await?;
    decode(
        &outer,
        p,
        text,
        manual,
        revision_id,
        start.elapsed().as_millis() as u64,
    )
}

pub(super) async fn connected(
    conn: &Connection,
    path: &str,
) -> Result<reqwest::RequestBuilder, ApiError> {
    let p = &conn.view;
    let base = profile::service_base(&p.service, Some(&p.base_url))?;
    if p.service == "openai" {
        return request(path, p.timeout_seconds, &conn.key()?);
    }
    if !matches!(
        (p.service.as_str(), path),
        ("hanziflow", "pronunciations") | ("local" | "deepseek", "models" | "chat/completions")
    ) {
        return Err(invalid());
    }
    let url = reqwest::Url::parse(&format!("{base}/{path}")).map_err(|_| invalid())?;
    let client = crate::stt::client(&url, p.timeout_seconds)
        .await
        .map_err(|_| disconnected())?;
    let req = if path == "models" {
        client.get(url)
    } else {
        client.post(url)
    };
    if p.service == "hanziflow" && !p.has_api_key {
        Ok(req)
    } else {
        Ok(req.bearer_auth(conn.key()?.as_str()))
    }
}

pub(super) fn compatible(mut body: Value, service: &str) -> Value {
    if service == "openai" {
        return body;
    }
    let schema = body["response_format"]["json_schema"]["schema"].take();
    let instructions = body["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    body["messages"][0]["content"] = json!(format!(
        "{instructions}\n只返回符合下列 JSON Schema 的 JSON 对象，无需解释或代码块。\n{schema}"
    ));
    let obj = body.as_object_mut().unwrap();
    obj.remove("store");
    obj.remove("reasoning_effort");
    obj.remove("response_format");
    if service == "deepseek" {
        obj.insert("response_format".into(), json!({"type":"json_object"}));
    }
    let limit = obj.remove("max_completion_tokens").unwrap();
    obj.insert("max_tokens".into(), limit);
    body
}

pub(super) async fn completion(conn: &Connection, body: Value) -> Result<Value, ApiError> {
    let req = connected(conn, "chat/completions")
        .await?
        .json(&compatible(body, &conn.view.service));
    send(req, 128 * 1024).await
}

pub(super) async fn connected_catalog(conn: &Connection) -> Result<Catalog, ApiError> {
    service_catalog(&conn.view.service, Some(&conn.view.base_url), &conn.key()?).await
}

pub(super) async fn service_catalog(
    service: &str,
    base: Option<&str>,
    key: &str,
) -> Result<Catalog, ApiError> {
    let base = profile::service_base(service, base)?;
    if service == "openai" {
        return catalog(key).await;
    }
    if !matches!(service, "deepseek" | "local") {
        return Err(invalid());
    }
    let start = Instant::now();
    let url = reqwest::Url::parse(&format!("{base}/models")).map_err(|_| invalid())?;
    let client = crate::stt::client(&url, 15)
        .await
        .map_err(|_| disconnected())?;
    let data = send(client.get(url).bearer_auth(key), 1024 * 1024).await?;
    let mut models: Vec<String> = data["data"]
        .as_array()
        .ok_or_else(malformed)?
        .iter()
        .filter_map(|m| m["id"].as_str())
        .filter(|m| profile::model_for(service, m) && !m.contains(key))
        .map(str::to_owned)
        .collect();
    models.sort();
    models.dedup();
    models.truncate(512);
    Ok(Catalog {
        models,
        latency_ms: start.elapsed().as_millis() as u64,
    })
}
