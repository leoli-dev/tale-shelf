use super::super::*;
use serde_json::json;
pub struct FakeAdapter;
#[cfg(test)]
static CALLS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, usize>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
tokio::task_local! {
    pub(crate) static IN_FLIGHT: std::sync::Arc<tokio::sync::Barrier>;
}

#[cfg(test)]
pub(crate) fn calls(text: &str) -> usize {
    *CALLS.lock().unwrap().get(text).unwrap_or(&0)
}
#[cfg(test)]
static ENSURE_CALLS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, usize>>,
> = std::sync::LazyLock::new(Default::default);
#[cfg(test)]
static VOICES_USED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, usize>>,
> = std::sync::LazyLock::new(Default::default);
#[cfg(test)]
static FAKE_VOICE_GONE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);
/// 仅供测试，按内容摘要统计模拟适配器完成的远端注册次数，用于验证上传次数。
#[cfg(test)]
pub(crate) fn ensure_calls(content_hash: &str) -> usize {
    *ENSURE_CALLS.lock().unwrap().get(content_hash).unwrap_or(&0)
}
/// 按声音标识统计模拟适配器处理的合成请求数。
#[cfg(test)]
pub(crate) fn voice_calls(voice_key: &str) -> usize {
    *VOICES_USED.lock().unwrap().get(voice_key).unwrap_or(&0)
}
static INFO: std::sync::LazyLock<KindInfo> = std::sync::LazyLock::new(|| KindInfo {
    kind: ProviderKind::Fake,
    display_name: "测试用假来源",
    default_base_url: "internal:",
    needs_secret: false,
    allow_http: true,
    default_max_concurrency: 2,
    default_chunk_chars: 500,
    max_chunk_chars: 5000,
    default_timeout_s: 60,
    settings_schema: OptionSchema::default(),
    // The fake provider mirrors the clone-sync lifecycle so worker tests can
    // exercise lazy registration, caching and self-healing in process.
    reference_voice_policy: ReferenceVoicePolicy::Supported {
        min_duration_ms: 3_000,
        max_duration_ms: 300_000,
        uses_transcript: false,
    },
});
impl TtsAdapter for FakeAdapter {
    fn info(&self) -> &'static KindInfo {
        &INFO
    }
    fn validate_settings(&self, s: &Value) -> Result<(), String> {
        schema::validate(&INFO.settings_schema, s)
            .map(|_| ())
            .map_err(|_| "来源设置无效".into())
    }
    async fn health(&self, _: &ProviderCtx<'_>) -> Result<(), AdapterError> {
        Ok(())
    }
    async fn discover(&self, _: &ProviderCtx<'_>) -> Result<Catalog, AdapterError> {
        Ok(catalog())
    }
    async fn synthesize(
        &self,
        _: &ProviderCtx<'_>,
        r: SynthRequest<'_>,
    ) -> Result<SynthOutput, AdapterError> {
        #[cfg(test)]
        {
            *CALLS.lock().unwrap().entry(r.text.into()).or_default() += 1;
            *VOICES_USED
                .lock()
                .unwrap()
                .entry(r.voice_key.into())
                .or_default() += 1;
        }
        // Synthetic remote-voice loss: the first request carrying the marker
        // for a voice fails once with VoiceNotFound; the worker rebinds to a
        // fresh fake voice id and the retry succeeds.
        #[cfg(test)]
        if r.text.contains("[[fail:voice_gone]]")
            && FAKE_VOICE_GONE
                .lock()
                .unwrap()
                .insert(r.voice_key.to_owned())
        {
            return Err(AdapterError::VoiceNotFound { code: 0 });
        }
        // Synthetic persistent remote-voice loss: never recovers, so the
        // worker's single re-registration must end in an explicit failure.
        #[cfg(test)]
        if r.text.contains("[[fail:voice_gone_persistent]]") {
            return Err(AdapterError::VoiceNotFound { code: 7 });
        }
        // Synthetic remote-voice loss on demand for a specific registration
        // round; used to prove the persisted per-job rebind limit survives
        // lease restarts.
        #[cfg(test)]
        if r.text.contains("[[fail:vng]]") {
            return Err(AdapterError::VoiceNotFound { code: 9 });
        }
        for (marker, error) in [
            (
                "429",
                AdapterError::RateLimited {
                    retry_after_s: Some(1),
                    message: String::new(),
                },
            ),
            ("500", AdapterError::Unavailable(String::new())),
            ("auth", AdapterError::Auth(String::new())),
            ("offline", AdapterError::Offline(String::new())),
            ("bad", AdapterError::BadResponse(String::new())),
            ("invalid", AdapterError::InvalidRequest(String::new())),
        ] {
            if r.text.contains(&format!("[[fail:{marker}]]")) {
                return Err(error);
            }
        }
        if !["fake-fast", "fake-slow"].contains(&r.model_key)
            || !("fake-low" == r.voice_key
                || "fake-high" == r.voice_key
                || r.voice_key.starts_with("fake_ref_"))
            || r.text.chars().count() > 5000
        {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
        let options = schema::validate(
            &catalog().models[0].option_schema,
            &Value::Object(r.options.clone()),
        )
        .map_err(|_| AdapterError::InvalidRequest(String::new()))?;
        let chars = r.text.chars().count();
        let duration = (chars as f64 / (8.0 * options["speed"].as_f64().unwrap())).max(1.0);
        if r.model_key == "fake-slow" {
            tokio::time::sleep(std::time::Duration::from_millis(
                (chars as u64 * 20).min(20000),
            ))
            .await;
        }
        let frequency = if r.voice_key == "fake-low" { 220 } else { 440 };
        let mut cmd = tokio::process::Command::new("ffmpeg");
        cmd.args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={frequency}:duration={duration}"),
            "-ac",
            "1",
            "-b:a",
            "64k",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .kill_on_drop(true);
        let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
            .await
            .map_err(|_| AdapterError::Timeout(String::new()))?
            .map_err(|_| AdapterError::Unavailable(String::new()))?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err(AdapterError::BadResponse(String::new()));
        }
        #[cfg(test)]
        if let Ok(barrier) = IN_FLIGHT.try_with(std::sync::Arc::clone) {
            barrier.wait().await;
            barrier.wait().await;
        }
        Ok(SynthOutput {
            mp3: output.stdout,
            duration_ms: Some((duration * 1000.0).round() as u64),
            char_timestamps: None,
        })
    }
    async fn ensure_reference_voice(
        &self,
        _: &ProviderCtx<'_>,
        payload: &ReferenceVoicePayload<'_>,
    ) -> Result<RemoteVoiceBinding, AdapterError> {
        // Synthetic registration failures for the provider-health flow tests.
        #[cfg(test)]
        if payload.transcript.contains("[[fail:auth]]") {
            return Err(AdapterError::Auth(String::new()));
        }
        #[cfg(test)]
        if payload.transcript.contains("[[fail:offline]]") {
            return Err(AdapterError::Offline(String::new()));
        }
        #[cfg(test)]
        {
            *ENSURE_CALLS
                .lock()
                .unwrap()
                .entry(payload.content_hash.into())
                .or_default() += 1;
            // A slow registration makes concurrent first-use observable.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        if payload.duration_ms < 3_000 || payload.duration_ms > 300_000 {
            return Err(AdapterError::InvalidRequest(String::new()));
        }
        Ok(RemoteVoiceBinding {
            engines: None,
            remote_voice_id: format!("fake_ref_{}", &payload.content_hash[..12]),
            remote_file_id: None,
        })
    }
}
pub(crate) fn catalog() -> Catalog {
    let schema:OptionSchema=serde_json::from_value(json!({"fields":[{"key":"speed","label":"语速","type":"number","min":0.5,"max":2.0,"step":0.05,"default":1.0}]})).unwrap();
    Catalog {
        profiles: vec![],
        warning: None,
        models: ["fake-fast", "fake-slow"]
            .into_iter()
            .map(|key| ModelSpec {
                model_key: key.into(),
                display_name: key.into(),
                capabilities: Capabilities {
                    max_input_chars: 5000,
                    count_rule: CountRule::Chars,
                    timestamps: TimestampKind::None,
                    languages: vec!["zh".into()],
                },
                option_schema: schema.clone(),
                default_options: json!({"speed":1.0}).as_object().unwrap().clone(),
            })
            .collect(),
        voices: ["fake-low", "fake-high"]
            .into_iter()
            .map(|key| VoiceSpec {
                model_key: String::new(),
                voice_key: key.into(),
                display_name: key.into(),
                language: None,
                gender: None,
                description: None,
                kind: VoiceKind::Builtin,
            })
            .collect(),
    }
}
