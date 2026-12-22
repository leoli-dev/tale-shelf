//! 独立于具体引擎的语音转写与语言选择。
use super::{align::RecToken, audio_timings::Span};
use std::{future::Future, pin::Pin};
pub type SpeechResult = Result<Vec<RecToken>, &'static str>;
pub struct Transcription {
    pub tokens: Vec<RecToken>,
    pub duration: Option<f64>,
}
pub type MeasuredResult = Result<Transcription, &'static str>;
#[derive(Clone, Copy)]
pub struct Observation {
    pub started_at_ms: i64,
    pub latency_ms: i64,
}
pub trait SpeechTimestamper: Send + Sync {
    fn observation(&self) -> Option<Observation> {
        None
    }
    fn config_version(&self) -> Option<i64> {
        None
    }
    fn transcribe<'a>(
        &'a self,
        audio: std::fs::File,
        locale: &'a str,
    ) -> Pin<Box<dyn Future<Output = SpeechResult> + Send + 'a>>;
    fn transcribe_chunks<'a>(
        &'a self,
        audio: std::fs::File,
        locale: &'a str,
        _: &'a [Span],
        _: f64,
    ) -> Pin<Box<dyn Future<Output = SpeechResult> + Send + 'a>> {
        self.transcribe(audio, locale)
    }
    fn transcribe_measured<'a>(
        &'a self,
        audio: std::fs::File,
        locale: &'a str,
        chunks: &'a [Span],
        duration: f64,
    ) -> Pin<Box<dyn Future<Output = MeasuredResult> + Send + 'a>> {
        Box::pin(async move {
            self.transcribe_chunks(audio, locale, chunks, duration)
                .await
                .map(|tokens| Transcription {
                    tokens,
                    duration: None,
                })
        })
    }
}
#[cfg(test)]
pub struct FakeTimestamper(pub Vec<RecToken>);
#[cfg(test)]
impl SpeechTimestamper for FakeTimestamper {
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> Pin<Box<dyn Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async { Ok(self.0.clone()) })
    }
}
pub fn locale(language: &str, text: &str) -> &'static str {
    let lang = language
        .trim_matches(super::speech_text::is_whitespace)
        .to_lowercase();
    if lang.starts_with("zh") || lang.contains(['粤', '中']) {
        "zh-CN"
    } else if lang.starts_with("en") || lang.contains('英') {
        "en-US"
    } else if lang.starts_with("ja") || lang.contains('日') {
        "ja-JP"
    } else if lang.starts_with("ko") || lang.contains('韩') {
        "ko-KR"
    } else if text
        .chars()
        .any(|c| matches!(c as u32,0x4e00..=0x9fff|0x3400..=0x4dbf))
    {
        "zh-CN"
    } else {
        "en-US"
    }
}
pub fn asset_language(options: &str, voice_language: &str) -> String {
    let options: serde_json::Value = serde_json::from_str(options).unwrap_or_default();
    if let Some(language) = options
        .get("language")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty() && *s != "auto")
    {
        return language.to_owned();
    }
    if let Some(language) = options.get("language_boost").and_then(|v| v.as_str()) {
        match language {
            "Japanese" => return "ja".into(),
            "English" => return "en".into(),
            "Chinese" | "Chinese,Yue" => return "zh".into(),
            "Korean" => return "ko".into(),
            _ => {}
        }
    }
    if voice_language.eq_ignore_ascii_case("unknown") {
        String::new()
    } else {
        voice_language.to_owned()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_language_precedes_voice() {
        for (options, voice, expected) in [
            (r#"{"language":"ja"}"#, "en", "ja-JP"),
            (r#"{"language_boost":"Japanese"}"#, "zh", "ja-JP"),
            ("{}", "ja-JP", "ja-JP"),
            (r#"{"language":"zh"}"#, "ja", "zh-CN"),
            ("{}", "unknown", "zh-CN"),
            (r#"{"language":"ko"}"#, "zh", "ko-KR"),
        ] {
            assert_eq!(
                locale(&asset_language(options, voice), "漢字の合成"),
                expected
            );
        }
    }
}
