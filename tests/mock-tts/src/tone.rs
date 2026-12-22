use tokio::process::Command;
pub async fn mp3(voice: &str, duration: f64) -> Option<Vec<u8>> {
    mp3_at_rate(voice, duration, 32000).await
}
pub async fn mp3_at_rate(voice: &str, duration: f64, sample_rate: u32) -> Option<Vec<u8>> {
    // Stable FNV-1a, shared across all future provider mocks.
    let hash = voice.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    let frequency = 200 + hash % 401;
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        &format!("sine=frequency={frequency}:duration={duration}"),
        "-ar",
        &sample_rate.to_string(),
        "-ac",
        "1",
        "-b:a",
        "128k",
        "-f",
        "mp3",
        "pipe:1",
    ])
    .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .ok()?
        .ok()?;
    output.status.success().then_some(output.stdout)
}
