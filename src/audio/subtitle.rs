//! 按 AudioBookMaker 的字节格式生成字幕，保持原有字幕分组。
use super::{align::swift_max, audio_timings::AudioTimings, speech_text};
#[derive(Clone, Copy)]
pub enum Format {
    Vtt,
    Srt,
}
pub fn timestamp(seconds: f64, separator: char) -> String {
    let total = (swift_max(0., seconds) * 1000.).round() as i64;
    format!(
        "{:02}:{:02}:{:02}{}{:03}",
        total / 3_600_000,
        total / 60_000 % 60,
        total / 1000 % 60,
        separator,
        total % 1000
    )
}
pub fn export(timings: &AudioTimings, reference: &str, format: Format) -> Option<String> {
    // Like Swift's one NSString per export, encode once rather than once per cue.
    let reference_utf16: Vec<_> = reference.encode_utf16().collect();
    let spans = timings
        .words
        .as_ref()
        .filter(|w| !w.is_empty())
        .unwrap_or(&timings.chunks);
    let mut out = match format {
        Format::Vtt => "WEBVTT\n\n".to_owned(),
        Format::Srt => String::new(),
    };
    let mut count = 0;
    for span in spans {
        let raw = speech_text::substring_utf16(&reference_utf16, span.lower().max(0)..span.upper());
        let flattened = raw.replace('\n', " ");
        let text = flattened.trim_matches(speech_text::is_whitespace);
        if text.is_empty() {
            continue;
        }
        count += 1;
        if matches!(format, Format::Srt) {
            out.push_str(&format!("{count}\n"));
        }
        let separator = if matches!(format, Format::Srt) {
            ','
        } else {
            '.'
        };
        let start = swift_max(0., span.start);
        let end = swift_max(start + 0.001, span.end);
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            timestamp(start, separator),
            timestamp(end, separator),
            text
        ));
    }
    (count > 0).then_some(out)
}
