//! 兼容 AudioBookMaker v1 的音频附属文件。偏移量按 UTF-16 代码单元计，时间以秒计。
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioTimings {
    pub version: i64,
    pub granularity: Granularity,
    pub chunks: Vec<Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<Span>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Granularity {
    Chunk,
    Word,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    // Swift's decoder accepts arrays of any length; retain its accessor behavior.
    pub range: Vec<i64>,
    #[serde(serialize_with = "finite_seconds")]
    pub start: f64,
    #[serde(serialize_with = "finite_seconds")]
    pub end: f64,
}
fn finite_seconds<S: serde::Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if !value.is_finite() {
        return Err(serde::ser::Error::custom("non-finite timing seconds"));
    }
    serializer.serialize_f64(*value)
}
impl Span {
    pub fn new(lower: i64, upper: i64, start: f64, end: f64) -> Self {
        Self {
            range: vec![lower, upper],
            start,
            end,
        }
    }
    pub fn lower(&self) -> i64 {
        self.range.first().copied().unwrap_or(0)
    }
    pub fn upper(&self) -> i64 {
        self.range.get(1).copied().unwrap_or_else(|| self.lower())
    }
}
impl AudioTimings {
    pub const CURRENT_VERSION: i64 = 1;
    pub fn new(granularity: Granularity, chunks: Vec<Span>, words: Option<Vec<Span>>) -> Self {
        Self {
            version: Self::CURRENT_VERSION,
            granularity,
            chunks,
            words,
        }
    }
}

/// 调用方必须提供已完成鉴权和路径解析的音频文件路径。
pub fn sidecar_path(audio: &Path) -> PathBuf {
    let mut name = audio.as_os_str().to_os_string();
    name.push(".timings.json");
    name.into()
}
pub fn load(audio: &Path) -> Option<AudioTimings> {
    serde_json::from_slice(&fs::read(sidecar_path(audio)).ok()?).ok()
}
pub fn load_data(audio: &Path) -> Option<Vec<u8>> {
    fs::read(sidecar_path(audio)).ok()
}
pub fn delete(audio: &Path) {
    let _ = fs::remove_file(sidecar_path(audio));
}
pub fn save(timings: &AudioTimings, audio: &Path) -> io::Result<()> {
    use std::io::Write;
    let destination = sidecar_path(audio);
    let temporary = destination.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let data = serde_json::to_vec(timings)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&data)?;
        file.sync_all()?;
        fs::rename(&temporary, &destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
