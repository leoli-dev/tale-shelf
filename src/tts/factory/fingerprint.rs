//! 语音工厂 0.6 校验后对键排序、紧凑编码的 UTF-8 JSON 计算摘要。两个可为空的默认字段须存在，
//! 沿用默认值的质检阈值须省略。即使 POST 响应丢失、首次通过 GET 恢复，也要匹配同一请求标识，
//! 且不额外保存原文。
use super::input::{Break, Model, Reading, Section};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct Payload<'a> {
    reference_file_sha256: &'a str,
    spec: Spec<'a>,
}

#[derive(Serialize)]
struct Spec<'a> {
    breaks: &'a [Break],
    #[serde(skip_serializing_if = "Option::is_none")]
    max_failed_char_percent: Option<Box<serde_json::value::RawValue>>,
    model: Model,
    readings: Vec<Mark<'a>>,
    reference_text: &'a str,
    retry_of: Option<&'a str>,
    revision_id: &'a str,
    speed: f64,
    text: &'a str,
}

#[derive(Serialize)]
struct Mark<'a> {
    end_char: usize,
    phonetic: Option<&'a str>,
    spoken: &'a str,
    start_char: usize,
}

impl<'a> From<&'a Reading> for Mark<'a> {
    fn from(r: &'a Reading) -> Self {
        Self {
            end_char: r.end_char,
            phonetic: r.phonetic.as_deref(),
            spoken: &r.spoken,
            start_char: r.start_char,
        }
    }
}

// Python renders a nonzero percentage below 1e-4 in scientific notation,
// with at least two exponent digits. Keep serde_json's shortest digits.
fn percentage(value: f64) -> Box<serde_json::value::RawValue> {
    let mut number = serde_json::to_string(&value).expect("validated percentage");
    if value > 0. && value < 1e-4 {
        if let Some((m, e)) = number.split_once("e-") {
            number = format!("{m}e-{e:0>2}");
        } else {
            let fraction = number.trim_start_matches("0.");
            let digits = fraction.trim_start_matches('0');
            let exponent = fraction.len() - digits.len() + 1;
            let (first, rest) = digits.split_at(1);
            let point = if rest.is_empty() { "" } else { "." };
            number = format!("{first}{point}{rest}e-{exponent:02}");
        }
    }
    serde_json::value::RawValue::from_string(number).expect("finite number")
}

impl Section {
    #[cfg(test)]
    pub(crate) fn fingerprint(&self, wav: &[u8]) -> String {
        self.fingerprint_from_digest(&format!("{:x}", Sha256::digest(wav)))
    }

    pub(crate) fn fingerprint_from_digest(&self, reference_file_sha256: &str) -> String {
        let c = &self.config;
        let payload = Payload {
            reference_file_sha256,
            spec: Spec {
                breaks: &c.breaks,
                max_failed_char_percent: c.max_failed_char_percent.map(percentage),
                model: c.model,
                readings: c.readings.iter().map(Mark::from).collect(),
                reference_text: &c.reference_text,
                retry_of: c.retry_of.as_deref(),
                revision_id: &c.revision_id,
                speed: c.speed,
                text: &self.text,
            },
        };
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &payload).expect("validated request");
        format!("{:x}", hash.finalize())
    }
}
