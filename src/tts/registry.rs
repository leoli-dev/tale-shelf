use super::*;
pub fn adapter(kind: ProviderKind) -> Option<Adapter> {
    adapter_with_enabled(
        kind,
        std::env::var("TALESHELF_ENABLE_FAKE_TTS").as_deref() == Ok("1"),
    )
}
pub fn adapter_with_enabled(kind: ProviderKind, enabled: bool) -> Option<Adapter> {
    if kind == ProviderKind::Minimax {
        Some(Adapter::Minimax(adapters::minimax::MinimaxAdapter))
    } else if kind == ProviderKind::Xai {
        Some(Adapter::Xai(adapters::xai::XaiAdapter))
    } else if kind == ProviderKind::VoiceStudio {
        Some(Adapter::VoiceStudio(
            adapters::voicestudio::VoiceStudioAdapter,
        ))
    } else if kind == ProviderKind::Fake && enabled {
        Some(Adapter::Fake(adapters::fake::FakeAdapter))
    } else {
        None
    }
}
pub fn info(kind: ProviderKind, fake_enabled: bool) -> Option<&'static KindInfo> {
    if kind == ProviderKind::Factory {
        return Some(&factory::provider::INFO);
    }
    adapter_with_enabled(kind, fake_enabled).map(|a| a.info())
}
pub fn kinds(fake_enabled: bool) -> Vec<&'static KindInfo> {
    [
        ProviderKind::Minimax,
        ProviderKind::Xai,
        ProviderKind::VoiceStudio,
        ProviderKind::Factory,
        ProviderKind::Fake,
    ]
    .into_iter()
    .filter_map(|kind| info(kind, fake_enabled))
    .collect()
}
pub fn base_url(
    kind: ProviderKind,
    allow_http: bool,
    input: &str,
    exceptions: &str,
) -> Result<String, &'static str> {
    if kind == ProviderKind::Factory {
        return factory::provider::origin(input, exceptions)
            .map_err(|_| "请填写来源原点或 /v1 地址");
    }
    if kind == ProviderKind::Fake {
        return Ok("internal:".into());
    }
    let url = Url::parse(input).map_err(|_| "地址格式无效")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err("地址不能包含用户信息、查询或片段");
    }
    let exception = url.host_str().is_some_and(|h| {
        exceptions
            .split(',')
            .any(|v| !v.trim().is_empty() && v.trim().eq_ignore_ascii_case(h))
    });
    if url.scheme() != "https" && !(url.scheme() == "http" && (allow_http || exception)) {
        return Err("地址需要 HTTPS");
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}
pub fn http_client(timeout: u64) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout))
        .connect_timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("TaleShelf/", env!("CARGO_PKG_VERSION")))
        .build()
}
