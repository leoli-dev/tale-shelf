use super::*;
use crate::audio::merge::{measure_mp3, Cancellation, OperationBudget};
use std::{
    io::{Seek, SeekFrom},
    process::Stdio,
};
pub(super) async fn measure(mut file: std::fs::File) -> Result<i64> {
    file.seek(SeekFrom::Start(0))?;
    let mut cmd = tokio::process::Command::new("ffprobe");
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "pipe",
        "-i",
        "pipe:0",
        "-select_streams",
        "a:0",
        "-show_entries",
        "stream=codec_name,sample_rate,channels",
        "-of",
        "json",
    ])
    .stdin(Stdio::from(file.try_clone()?))
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(45), cmd.output()).await??;
    if !out.status.success() || out.stdout.len() > 65536 {
        return Err("invalid MP3".into());
    }
    let v: Value = serde_json::from_slice(&out.stdout)?;
    let s = &v["streams"][0];
    if s["codec_name"] != "mp3" {
        return Err("invalid MP3".into());
    }
    let rate: u32 = s["sample_rate"].as_str().ok_or("sample rate")?.parse()?;
    let channels = u32::try_from(s["channels"].as_u64().ok_or("channels")?)?;
    if !(8000..=192000).contains(&rate) || !(1..=2).contains(&channels) {
        return Err("invalid audio format".into());
    }
    file.seek(SeekFrom::Start(0))?;
    let bounds = OperationBudget::from_plan(1, 16 * 1024 * 1024, 128 * 1024 * 1024)?;
    let (_, ms) = measure_mp3(file, bounds, Cancellation::new(), rate, channels).await?;
    if ms == 0 {
        return Err("empty MP3".into());
    }
    Ok(i64::try_from(ms)?)
}
