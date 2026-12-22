use super::{Config, Result};
use crate::audio::{
    align::RecToken,
    audio_timings::Span,
    speech::{MeasuredResult, Observation, SpeechResult, SpeechTimestamper, Transcription},
};
use std::{future::Future, pin::Pin, process::Stdio};
pub struct OpenAiCompatibleTimestamper {
    pub config: Config,
    pub(crate) quality: Option<crate::tts::worker::quality::Reservation>,
    lease: Option<(sqlx::SqlitePool, crate::audio::alignment::Claim)>,
    observation: std::sync::Mutex<Option<Observation>>,
}
struct RequestObservation<'a> {
    target: &'a std::sync::Mutex<Option<Observation>>,
    started: i64,
    timer: std::time::Instant,
}
impl Drop for RequestObservation<'_> {
    fn drop(&mut self) {
        *self.target.lock().unwrap_or_else(|e| e.into_inner()) = Some(Observation {
            started_at_ms: self.started,
            latency_ms: self.timer.elapsed().as_millis().min(i64::MAX as u128) as i64,
        });
    }
}
pub const MAX_AUDIO_SECONDS: f64 = 6. * 3600.;
pub const MAX_AUDIO_BYTES: u64 = 1024 * 1024 * 1024;
pub const PROBE_TEXT: &str = "北京今天的天气很好，我们一起出去走走。";
pub(crate) struct JobAllowance {
    responses: usize,
    tokens: usize,
    text: usize,
    response_limit: usize,
    token_limit: usize,
    text_limit: usize,
}
impl JobAllowance {
    pub(crate) fn new(duration: f64) -> Self {
        let seconds = duration.ceil() as usize;
        Self {
            responses: 0,
            tokens: 0,
            text: 0,
            response_limit: (seconds * 4096 + 1024 * 1024).min(64 * 1024 * 1024),
            token_limit: (seconds * 32 + 1024).min(250_000),
            text_limit: (seconds * 256 + 16384).min(8 * 1024 * 1024),
        }
    }
    fn remaining(&self) -> usize {
        self.response_limit - self.responses
    }
    pub(crate) fn charge(&mut self, bytes: usize, tokens: &[RecToken]) -> Result<()> {
        self.responses = self.responses.saturating_add(bytes);
        self.tokens = self.tokens.saturating_add(tokens.len());
        self.text = self
            .text
            .saturating_add(tokens.iter().map(|t| t.text.len()).sum::<usize>());
        if self.responses > self.response_limit
            || self.tokens > self.token_limit
            || self.text > self.text_limit
        {
            Err("stt response limit")
        } else {
            Ok(())
        }
    }
}
impl OpenAiCompatibleTimestamper {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            quality: None,
            lease: None,
            observation: std::sync::Mutex::new(None),
        }
    }
    pub fn leased(
        config: Config,
        pool: sqlx::SqlitePool,
        claim: crate::audio::alignment::Claim,
    ) -> Self {
        Self {
            config,
            quality: None,
            lease: Some((pool, claim)),
            observation: std::sync::Mutex::new(None),
        }
    }
    async fn check_lease(&self) -> Result<()> {
        if let Some((pool, claim)) = &self.lease {
            let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rendition_alignments j JOIN alignment_stt s ON s.singleton=1 WHERE j.rendition_id=? AND j.generation=? AND j.lease_owner=? AND j.status='running' AND j.lease_expires_at_ms>? AND j.stt_version=s.version AND s.version=? AND s.enabled=1 AND s.endpoint_url!='' AND s.health_status!='auth_failed')")
                .bind(&claim.id).bind(claim.generation).bind(&claim.owner).bind(crate::auth::now_ms()).bind(self.config.view.version).fetch_one(pool).await.map_err(|_|"stt revoked")?;
            if !valid {
                return Err("stt revoked");
            }
        }
        Ok(())
    }
    pub async fn request(&self, wav: Vec<u8>, language: &str, duration: f64) -> SpeechResult {
        self.request_inner(wav, language, duration, "probe.wav", 4 * 1024 * 1024)
            .await
            .map(|(tokens, _)| tokens)
    }
    pub(crate) async fn window(
        &self,
        wav: Vec<u8>,
        language: &str,
        actual: f64,
        allowance: &mut JobAllowance,
    ) -> SpeechResult {
        let (tokens, bytes) = self
            .request_inner(wav, language, actual, "segment.wav", allowance.remaining())
            .await?;
        allowance.charge(bytes, &tokens)?;
        Ok(tokens)
    }
    async fn request_inner(
        &self,
        wav: Vec<u8>,
        language: &str,
        duration: f64,
        filename: &str,
        remaining: usize,
    ) -> Result<(Vec<RecToken>, usize)> {
        let u = super::endpoint(&self.config.view.endpoint_url)?;
        let secret = self.config.secret()?;
        let resolving_at = crate::auth::now_ms();
        let resolving_timer = std::time::Instant::now();
        let client = super::client(&u, self.config.view.timeout_seconds)
            .await
            .inspect_err(|_| {
                *self.observation.lock().unwrap_or_else(|e| e.into_inner()) = Some(Observation {
                    started_at_ms: resolving_at,
                    latency_ms: resolving_timer.elapsed().as_millis().min(i64::MAX as u128) as i64,
                });
            })?;
        let form = reqwest::multipart::Form::new()
            .part(
                "file",
                reqwest::multipart::Part::bytes(wav)
                    .file_name(filename.to_owned())
                    .mime_str("audio/wav")
                    .map_err(|_| "stt unavailable")?,
            )
            .text("model", self.config.view.model.clone())
            .text(
                "language",
                language.split('-').next().unwrap_or("zh").to_owned(),
            )
            .text("response_format", "verbose_json")
            .text("timestamp_granularities[]", "word");
        let form = if self.config.official() {
            form
        } else {
            form.text("word_timestamps", "true")
        };
        let mut request = client.post(u).multipart(form);
        if let Some(key) = secret {
            let mut h = reqwest::header::HeaderValue::from_str(&format!("Bearer {}", key.as_str()))
                .map_err(|_| "stt key unavailable")?;
            h.set_sensitive(true);
            request = request.header(reqwest::header::AUTHORIZATION, h);
        }
        // Distinguish bounded service timeouts from connectivity outages.
        self.check_lease().await?;
        if let Some(reservation) = &self.quality {
            reservation.reserve().await?;
        }
        // Each upload has its own observation clock, independent of previous
        // windows, media preparation, and the containing job's claim time.
        let _observation = RequestObservation {
            target: &self.observation,
            started: crate::auth::now_ms(),
            timer: std::time::Instant::now(),
        };
        let mut response = request.send().await.map_err(|e| {
            if e.is_timeout() && !e.is_connect() {
                "stt timeout"
            } else {
                "stt offline"
            }
        })?;
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                401 | 403 => "stt auth failed",
                408 | 504 => "stt timeout",
                429 | 503 => "stt offline",
                _ => "stt unavailable",
            });
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            if e.is_timeout() && !e.is_connect() {
                "stt timeout"
            } else {
                "stt offline"
            }
        })? {
            if body.len() + chunk.len() > remaining.min(4 * 1024 * 1024) {
                return Err("stt response limit");
            }
            body.extend_from_slice(&chunk);
        }
        let tokens = parse(&body, duration)?;
        Ok((tokens, body.len()))
    }
    pub async fn segments(
        &self,
        audio: std::fs::File,
        language: &str,
        chunks: &[Span],
        duration: f64,
    ) -> MeasuredResult {
        tokio::time::timeout(
            std::time::Duration::from_secs(2 * 3600),
            self.segments_inner(audio, language, chunks, duration),
        )
        .await
        .map_err(|_| "audio job limit")?
    }
    async fn segments_inner(
        &self,
        audio: std::fs::File,
        language: &str,
        chunks: &[Span],
        _duration: f64,
    ) -> MeasuredResult {
        if !self.config.view.enabled {
            return Err("stt disabled");
        }
        self.check_lease().await?;
        if !audio
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_AUDIO_BYTES)
        {
            return Err("audio unavailable");
        }
        let duration = media_duration(&audio).await?;
        if chunks
            .iter()
            .any(|c| c.start > duration || c.end > duration + 0.05)
        {
            return Err("audio map exceeds media");
        }
        let windows = windows(
            chunks,
            duration,
            self.config.view.segment_max_seconds as f64,
        )?;
        let mut allowance = JobAllowance::new(duration);
        let mut uploaded = false;
        let mut out: Vec<RecToken> = Vec::new();
        for (start, end, core_start, core_end) in windows {
            self.check_lease().await?;
            use std::os::fd::AsRawFd;
            let input = std::fs::File::open(format!("/proc/self/fd/{}", audio.as_raw_fd()))
                .map_err(|_| "audio unavailable")?;
            let wav = match wav(input, start, end - start).await {
                Err("empty audio window") => continue,
                result => result?,
            };
            let actual = pcm_duration(&wav)?;
            let tokens = self.window(wav, language, actual, &mut allowance).await?;
            uploaded = true;
            for mut t in tokens {
                t.start += start;
                t.end += start;
                // Midpoint ownership removes duplicate overlap tokens without dropping
                // repeated words in the authoritative reference.
                let midpoint = (t.start + t.end) / 2.;
                if midpoint < core_start || midpoint >= core_end {
                    continue;
                }
                if out.last().is_some_and(|last| t.start < last.start) {
                    continue;
                }
                t.end = t.end.min(start + actual);
                out.push(t);
            }
        }
        if out.is_empty() {
            Err(if uploaded {
                "invalid stt response"
            } else {
                "empty audio window"
            })
        } else {
            Ok(Transcription {
                tokens: out,
                duration: Some(duration),
            })
        }
    }
}
async fn media_duration(audio: &std::fs::File) -> Result<f64> {
    use std::os::fd::AsRawFd;
    let input = std::fs::File::open(format!("/proc/self/fd/{}", audio.as_raw_fd()))
        .map_err(|_| "audio unavailable")?;
    let mut command = tokio::process::Command::new("ffprobe");
    let conversion = command
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            "/proc/self/fd/0",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(std::time::Duration::from_secs(15), conversion)
        .await
        .map_err(|_| "audio inspection failed")?
        .map_err(|_| "audio inspection failed")?;
    let duration = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0. && *d <= MAX_AUDIO_SECONDS)
        .ok_or("audio job limit")?;
    if !output.status.success() {
        return Err("audio inspection failed");
    }
    Ok(duration)
}
pub fn pcm_duration(wav: &[u8]) -> Result<f64> {
    if wav.len() < 44 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("audio conversion failed");
    }
    let mut cursor = 12;
    let mut format = false;
    while cursor + 8 <= wav.len() {
        let name = &wav[cursor..cursor + 4];
        let size = u32::from_le_bytes(wav[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
        cursor += 8;
        if name == b"fmt " {
            if size < 16
                || cursor + size > wav.len()
                || u16::from_le_bytes(wav[cursor..cursor + 2].try_into().unwrap()) != 1
                || u16::from_le_bytes(wav[cursor + 2..cursor + 4].try_into().unwrap()) != 1
                || u32::from_le_bytes(wav[cursor + 4..cursor + 8].try_into().unwrap()) != 16000
                || u16::from_le_bytes(wav[cursor + 14..cursor + 16].try_into().unwrap()) != 16
            {
                return Err("audio conversion failed");
            }
            format = true;
        }
        if name == b"data" {
            let bytes = if size == u32::MAX as usize {
                wav.len() - cursor
            } else {
                if cursor + size > wav.len() {
                    return Err("audio conversion failed");
                }
                size
            };
            if !format || bytes % 2 != 0 {
                return Err("audio conversion failed");
            }
            if bytes == 0 {
                return Err("empty audio window");
            }
            return Ok(bytes as f64 / 32000.);
        }
        cursor = cursor
            .checked_add(size + (size % 2))
            .ok_or("audio conversion failed")?;
    }
    Err("audio conversion failed")
}
impl SpeechTimestamper for OpenAiCompatibleTimestamper {
    fn observation(&self) -> Option<Observation> {
        *self.observation.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn config_version(&self) -> Option<i64> {
        Some(self.config.view.version)
    }
    fn transcribe<'a>(
        &'a self,
        _: std::fs::File,
        _: &'a str,
    ) -> Pin<Box<dyn Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async { Err("audio boundaries required") })
    }
    fn transcribe_chunks<'a>(
        &'a self,
        audio: std::fs::File,
        language: &'a str,
        chunks: &'a [Span],
        duration: f64,
    ) -> Pin<Box<dyn Future<Output = SpeechResult> + Send + 'a>> {
        Box::pin(async move {
            self.segments(audio, language, chunks, duration)
                .await
                .map(|r| r.tokens)
        })
    }
    fn transcribe_measured<'a>(
        &'a self,
        audio: std::fs::File,
        language: &'a str,
        chunks: &'a [Span],
        duration: f64,
    ) -> Pin<Box<dyn Future<Output = MeasuredResult> + Send + 'a>> {
        Box::pin(self.segments(audio, language, chunks, duration))
    }
}
pub async fn wav(audio: std::fs::File, start: f64, duration: f64) -> Result<Vec<u8>> {
    if !start.is_finite()
        || start < 0.
        || !duration.is_finite()
        || duration <= 0.
        || duration > 300.001
    {
        return Err("invalid audio window");
    }
    let mut command = tokio::process::Command::new("ffmpeg");
    let conversion = command
        .args([
            "-v",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "file,pipe",
            "-ss",
            &format!("{start:.6}"),
            "-i",
            "/proc/self/fd/0",
            "-t",
            &format!("{duration:.6}"),
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
            "-f",
            "wav",
            "-fs",
            "9700000",
            "pipe:1",
        ])
        .stdin(Stdio::from(audio))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(std::time::Duration::from_secs(120), conversion)
        .await
        .map_err(|_| "audio conversion failed")?
        .map_err(|_| "audio conversion failed")?;
    if !output.status.success() || output.stdout.len() < 44 || output.stdout.len() > 9_700_000 {
        return Err("audio conversion failed");
    }
    pcm_duration(&output.stdout)?;
    Ok(output.stdout)
}
pub fn windows(chunks: &[Span], duration: f64, max: f64) -> Result<Vec<(f64, f64, f64, f64)>> {
    if !duration.is_finite()
        || duration <= 0.
        || duration > MAX_AUDIO_SECONDS
        || !(10. ..=300.).contains(&max)
    {
        return Err("invalid audio boundaries");
    }
    let boundaries: Vec<_> = if chunks.is_empty() {
        vec![(0., duration)]
    } else {
        chunks.iter().map(|c| (c.start, c.end)).collect()
    };
    let mut out = Vec::new();
    let mut previous = 0.;
    for (start, end) in boundaries {
        if !start.is_finite()
            || !end.is_finite()
            || start < previous
            || end < start
            || end > MAX_AUDIO_SECONDS
        {
            return Err("invalid audio boundaries");
        }
        if end == start {
            previous = end;
            continue;
        }
        if end - start <= max {
            out.push((start, end, start, end));
            if out.len() > 3000 {
                return Err("audio job limit");
            }
            previous = end;
            continue;
        }
        let mut cursor = start;
        // Reserve 0.2 s per edge inside the configured upload limit.
        while cursor < end {
            let core_end = (cursor + max - 0.4).min(end);
            out.push((
                (cursor - 0.2).max(start),
                (core_end + 0.2).min(end),
                cursor,
                core_end,
            ));
            cursor = core_end;
            if out.len() > 3000 {
                return Err("audio job limit");
            }
        }
        previous = end;
    }
    if out.is_empty() {
        Err("no positive audio windows")
    } else {
        Ok(out)
    }
}
pub fn parse(bytes: &[u8], duration: f64) -> SpeechResult {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "invalid stt response")?;
    let words: Vec<&serde_json::Value> = if let Some(w) = value
        .get("words")
        .and_then(|w| w.as_array())
        .filter(|w| !w.is_empty())
    {
        w.iter().collect()
    } else if let Some(s) = value.get("segments").and_then(|w| w.as_array()) {
        s.iter()
            .flat_map(|segment| {
                segment
                    .get("words")
                    .and_then(|w| w.as_array())
                    .filter(|w| !w.is_empty())
                    .map(|w| w.iter().collect())
                    .unwrap_or_else(|| vec![segment])
            })
            .collect()
    } else if value.get("words").is_some_and(|w| w.is_array()) {
        Vec::new()
    } else {
        return Err("invalid stt response");
    };
    if words.len() > (duration.ceil() as usize * 64 + 128).min(20_000) {
        return Err("stt response limit");
    }
    let mut text_bytes = 0;
    let mut out: Vec<RecToken> = Vec::new();
    for word in words {
        let Some(text) = word
            .get("word")
            .and_then(|t| t.as_str())
            .filter(|t| !t.trim().is_empty())
            .or_else(|| word.get("text").and_then(|t| t.as_str()))
        else {
            continue;
        };
        let (Some(start), Some(end)) = (
            word.get("start").and_then(|v| v.as_f64()),
            word.get("end").and_then(|v| v.as_f64()),
        ) else {
            continue;
        };
        if text.trim().is_empty()
            || text.len() > 16384
            || !start.is_finite()
            || !end.is_finite()
            || start < 0.
            || end < start
            || end > duration + 0.1
            || out.last().is_some_and(|t| start < t.start)
        {
            continue;
        }
        text_bytes += text.len();
        if text_bytes > (duration.ceil() as usize * 1024 + 16384).min(512 * 1024) {
            return Err("stt response limit");
        }
        out.push(RecToken {
            text: text.to_owned(),
            start,
            end: end.min(duration),
        });
    }
    if out.is_empty() && !words_empty(&value) {
        Err("invalid stt response")
    } else {
        Ok(out)
    }
}
fn words_empty(v: &serde_json::Value) -> bool {
    // A `text` field counts as silent only when it is absent or a blank
    // string; a wrong type stays malformed.
    let blank_text = |value: &serde_json::Value| match value.get("text") {
        None => true,
        Some(t) => t.as_str().is_some_and(|t| t.trim().is_empty()),
    };
    v.get("words")
        .and_then(|v| v.as_array())
        .is_some_and(|v| v.is_empty())
        || v.get("segments")
            .and_then(|v| v.as_array())
            .is_some_and(|v| v.is_empty())
        // some providers (Cohere Transcribe 2) report a silent
        // window as HTTP 200 with a non-empty `segments` array whose every
        // segment has blank text and a present but empty `words` list.
        // That is a legal empty window, not an invalid response: it yields
        // no tokens, and the aligner treats the interval as unanchored
        // (interpolation and the completeness gate stay in charge).
        // Genuinely malformed shapes (missing `words`, wrong types,
        // contradictory top-level text) still fail.
        || (blank_text(v)
            && v.get("segments")
                .and_then(|s| s.as_array())
                .is_some_and(|s| {
                    !s.is_empty()
                        && s.iter().all(|seg| {
                            blank_text(seg)
                                && seg
                                    .get("words")
                                    .and_then(|w| w.as_array())
                                    .is_some_and(|w| w.is_empty())
                        })
                }))
}
