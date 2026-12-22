//! 通过单个编码器按顺序拼接 MP3，限制缓冲区大小。只接受受控文件句柄，
//! 输入路径和网址都不会传给 FFmpeg。
mod narration;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

use sha2::{Digest, Sha256};
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::Command,
};

const RATE: u32 = 24_000;
const CHANNELS: u32 = 1;
const MAX_CHUNK_PCM: u64 = 256 * 1024 * 1024;
const CHILD_DEADLINE: Duration = Duration::from_secs(45);
// Streaming CBR output uses one byte per three samples, plus framing.
const CHUNK_OUTPUT_LIMIT: u64 = MAX_CHUNK_PCM / 6 + 4096;

async fn stalled(mut pulses: tokio::sync::watch::Receiver<()>, idle: Duration) {
    while matches!(
        tokio::time::timeout(idle, pulses.changed()).await,
        Ok(Ok(()))
    ) {}
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OperationBudget {
    chunk_count: usize,
    output_bytes: u64,
    samples: u64,
}
impl OperationBudget {
    pub(crate) fn publication(chunks: usize) -> io::Result<Self> {
        let n = u64::try_from(chunks).map_err(io::Error::other)?;
        Self::from_plan(
            chunks,
            n.checked_mul(CHUNK_OUTPUT_LIMIT)
                .ok_or_else(|| io::Error::other("output overflow"))?,
            n.checked_mul(MAX_CHUNK_PCM / 2)
                .ok_or_else(|| io::Error::other("sample overflow"))?,
        )
    }

    pub(crate) fn from_plan(
        chunk_count: usize,
        output_bytes: u64,
        samples: u64,
    ) -> io::Result<Self> {
        let count = u64::try_from(chunk_count).map_err(|_| io::Error::other("chunk count"))?;
        let max_output = count
            .checked_mul(CHUNK_OUTPUT_LIMIT)
            .ok_or_else(|| io::Error::other("output bounds overflow"))?;
        let max_samples = count
            .checked_mul(MAX_CHUNK_PCM / 2)
            .ok_or_else(|| io::Error::other("sample bounds overflow"))?;
        if chunk_count == 0
            || output_bytes == 0
            || output_bytes > max_output
            || samples == 0
            || samples > max_samples
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid operation bounds",
            ));
        }
        Ok(Self {
            chunk_count,
            output_bytes,
            samples,
        })
    }
}

#[derive(Debug)]
pub(crate) struct MergeReceipt {
    pub bytes: u64,
    pub lengths: Vec<u64>,
    pub sha256: [u8; 32],
}

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-xerror"])
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

async fn cancelled(c: &Cancellation) {
    while !c.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_child(
    child: &mut tokio::process::Child,
    cancel: &Cancellation,
) -> io::Result<std::process::ExitStatus> {
    let result = tokio::select! {
        r = tokio::time::timeout(CHILD_DEADLINE, child.wait()) => r.map_err(|_| io::Error::other("child timeout")).and_then(|r| r),
        _ = cancelled(cancel) => Err(io::Error::other("cancelled")),
    };
    if result.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    result
}

/// 出错时，在返回前终止并回收两个子进程。调用方必须将已写入的目标数据视为尚未提交的临时结果。
#[cfg(test)]
pub(crate) async fn merge<W: AsyncWrite + Unpin>(
    chunks: Vec<std::fs::File>,
    destination: W,
    bounds: OperationBudget,
    cancel: Cancellation,
) -> io::Result<MergeReceipt> {
    merge_parts(
        chunks.into_iter().map(Part::Mp3).collect(),
        destination,
        bounds,
        cancel,
    )
    .await
}

pub(crate) async fn copy_samples<W: AsyncWrite + Unpin>(
    input: std::fs::File,
    start: u64,
    end: u64,
    output: &mut W,
) -> io::Result<()> {
    use tokio::io::AsyncSeekExt;
    let mut input = tokio::fs::File::from_std(input);
    let size = (end - start) * 2;
    input
        .seek(io::SeekFrom::Start(
            start
                .checked_mul(2)
                .ok_or_else(|| io::Error::other("sample offset overflow"))?,
        ))
        .await?;
    if tokio::io::copy(&mut input.take(size), output).await? != size {
        return Err(io::Error::other("short source"));
    }
    Ok(())
}

pub(crate) enum Part {
    Mp3(std::fs::File),
    Narration(std::fs::File, String),
    Pcm(std::fs::File, u64, u64),
}

pub(crate) async fn merge_parts<W: AsyncWrite + Unpin>(
    chunks: Vec<Part>,
    destination: W,
    bounds: OperationBudget,
    cancel: Cancellation,
) -> io::Result<MergeReceipt> {
    if chunks.len() != bounds.chunk_count {
        return Err(io::Error::other("wrong part count"));
    }
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let send = async move {
        for part in chunks {
            if tx.send(part).await.is_err() {
                break;
            }
        }
    };
    let (_, result) = tokio::join!(send, merge_stream(rx, destination, bounds, cancel));
    result
}

/// 有界通道对数据库读取端施加背压。编码器任一侧有进展都会重置空闲计时器，
/// 包括为调整节奏而缓冲短朗读片段的阶段。
pub(crate) async fn merge_stream<W: AsyncWrite + Unpin>(
    mut chunks: tokio::sync::mpsc::Receiver<Part>,
    mut destination: W,
    bounds: OperationBudget,
    cancel: Cancellation,
) -> io::Result<MergeReceipt> {
    if cancel.is_cancelled() {
        return Err(io::Error::other("invalid or cancelled merge"));
    }
    let mut encoder = ffmpeg()
        .args([
            "-f",
            "s16le",
            "-ar",
            "24000",
            "-ac",
            "1",
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "64k",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut encoder_input = encoder
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("encoder stdin"))?;
    let mut encoder_output = encoder
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("encoder stdout"))?;
    let producer_cancel = cancel.clone();
    let (progress, pulses) = tokio::sync::watch::channel(());
    let decoded = progress.clone();
    let producer = async move {
        let mut lengths = Vec::new();
        let mut total_pcm = 0u64;
        let max_pcm = bounds
            .samples
            .checked_mul(2)
            .ok_or_else(|| io::Error::other("sample bounds overflow"))?;
        let mut cadence = narration::Cadence::default();
        while let Some(input) = tokio::select! {
            next=chunks.recv()=>next,
            _=cancelled(&producer_cancel)=>return Err(io::Error::other("cancelled")),
        } {
            if lengths.len() >= bounds.chunk_count {
                return Err(io::Error::other("extra input"));
            }
            if producer_cancel.is_cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let (input, narration) = match input {
                Part::Mp3(f) => {
                    cadence = narration::Cadence::default();
                    (f, None)
                }
                Part::Narration(f, text) => (f, Some(text)),
                Part::Pcm(f, start, end) => {
                    cadence = narration::Cadence::default();
                    let size = end
                        .checked_sub(start)
                        .and_then(|n| n.checked_mul(2))
                        .ok_or_else(|| io::Error::other("invalid source range"))?;
                    total_pcm = total_pcm
                        .checked_add(size)
                        .ok_or_else(|| io::Error::other("PCM overflow"))?;
                    if total_pcm > max_pcm {
                        return Err(io::Error::other("sample limit"));
                    }
                    tokio::select! {
                        r=copy_samples(f,start,end,&mut encoder_input)=>r?,
                        _=cancelled(&producer_cancel)=>return Err(io::Error::other("cancelled")),
                    }
                    decoded.send_replace(());
                    lengths.push(size / 2);
                    continue;
                }
            };
            let mut decoder = ffmpeg()
                .args([
                    "-protocol_whitelist",
                    "pipe",
                    "-f",
                    "mp3",
                    "-i",
                    "pipe:0",
                    "-map",
                    "0:a:0",
                    "-ar",
                    "24000",
                    "-ac",
                    "1",
                    "-f",
                    "s16le",
                    "-acodec",
                    "pcm_s16le",
                    "pipe:1",
                ])
                .stdin(Stdio::from(input))
                .stdout(Stdio::piped())
                .spawn()?;
            let mut output = decoder
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("decoder stdout"))?;
            let copy = async {
                let mut bytes = 0u64;
                let mut packet = Vec::new();
                let mut buf = vec![0u8; 16 * 1024];
                loop {
                    let n = output.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    decoded.send_replace(());
                    bytes = bytes
                        .checked_add(n as u64)
                        .ok_or_else(|| io::Error::other("PCM overflow"))?;
                    if bytes > MAX_CHUNK_PCM {
                        return Err(io::Error::other("chunk PCM limit"));
                    }
                    if bytes > max_pcm - total_pcm {
                        return Err(io::Error::other("sample limit"));
                    }
                    if narration.is_some() && bytes <= narration::MAX_BYTES as u64 {
                        packet.extend_from_slice(&buf[..n]);
                    } else {
                        // Unexpectedly long responses revert to streaming before
                        // growing a large buffer. Preserve every decoded sample.
                        if !packet.is_empty() {
                            cadence = narration::Cadence::default();
                            encoder_input.write_all(&packet).await?;
                            packet.clear();
                        }
                        encoder_input.write_all(&buf[..n]).await?;
                    }
                }
                if bytes == 0 || bytes % 2 != 0 {
                    return Err(io::Error::other("invalid PCM"));
                }
                if let Some(text) = narration.as_deref().filter(|_| !packet.is_empty()) {
                    cadence.shape(text, &mut packet);
                    bytes = packet.len() as u64;
                    if bytes > max_pcm - total_pcm {
                        return Err(io::Error::other("sample limit"));
                    }
                    encoder_input.write_all(&packet).await?;
                }
                total_pcm += bytes;
                lengths.push(bytes / 2);
                Ok(())
            };
            let result = tokio::select! {
                r = copy => r,
                _ = cancelled(&producer_cancel) => Err(io::Error::other("cancelled")),
            };
            if result.is_err() {
                let _ = decoder.kill().await;
            }
            let status = wait_child(&mut decoder, &producer_cancel).await?;
            result?;
            if !status.success() {
                return Err(io::Error::other("decoder failed"));
            }
        }
        encoder_input.shutdown().await?;
        if lengths.len() != bounds.chunk_count {
            return Err(io::Error::other("missing input"));
        }
        Ok(lengths)
    };
    let output = async {
        let mut hash = Sha256::new();
        let mut bytes = 0u64;
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = encoder_output.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            bytes = bytes
                .checked_add(n as u64)
                .ok_or_else(|| io::Error::other("output overflow"))?;
            if bytes > bounds.output_bytes {
                return Err(io::Error::other("output limit"));
            }
            destination.write_all(&buf[..n]).await?;
            progress.send_replace(());
            hash.update(&buf[..n]);
        }
        destination.flush().await?;
        if bytes == 0 {
            return Err(io::Error::other("empty output"));
        }
        Ok(MergeReceipt {
            lengths: vec![],
            bytes,
            sha256: hash.finalize().into(),
        })
    };
    let drain = async {
        let result = tokio::select! {
            r=output=>r,
            _=cancelled(&cancel)=>Err(io::Error::other("cancelled")),
        };
        if result.is_err() {
            cancel.cancel();
        }
        result
    };
    let both = async { tokio::join!(Box::pin(producer), Box::pin(drain)) };
    tokio::pin!(both);
    let (produced, result) = tokio::select! {
        r=&mut both=>r,
        _=stalled(pulses,CHILD_DEADLINE)=>{
            cancel.cancel();
            let _=encoder.kill().await;
            let _=both.await;
            return Err(io::Error::new(io::ErrorKind::TimedOut,"merge stalled"));
        }
    };
    if result.is_err() || produced.is_err() {
        let _ = encoder.kill().await;
    }
    let status = wait_child(&mut encoder, &cancel).await;
    let mut merged = result?;
    merged.lengths = produced?;
    if !status?.success() {
        return Err(io::Error::other("encoder failed"));
    }
    Ok(merged)
}

/// 在受限内存中完整解码合并后的文件，并统计实际采样数。
pub(crate) async fn measure(
    input: std::fs::File,
    bounds: OperationBudget,
    cancel: Cancellation,
) -> io::Result<(u64, u64)> {
    measure_mp3(input, bounds, cancel, RATE, CHANNELS).await
}

/// 不解码音频，先检查容器只有一条 MP3 流并返回 `(sample_rate, channels)`。
/// 调用方按白名单验证后交给 [`measure_mp3`]，后者会重新探测并按相同参数完整解码。
pub(crate) async fn probe_mp3_format(
    mut input: std::fs::File,
    cancel: &Cancellation,
) -> io::Result<(u32, u32)> {
    use std::io::{Seek, SeekFrom};
    input.seek(SeekFrom::Start(0))?;
    let mut probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mp3",
            "-i",
            "pipe:0",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name,sample_rate,channels",
            "-of",
            "json",
        ])
        .stdin(Stdio::from(input.try_clone()?))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut probe_output = probe
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("probe stdout"))?;
    let read_probe = async {
        let mut bytes = Vec::new();
        (&mut probe_output)
            .take(65_537)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() > 65_536 {
            return Err(io::Error::other("probe limit"));
        }
        Ok(bytes)
    };
    let metadata = tokio::select! {
        r = tokio::time::timeout(CHILD_DEADLINE, read_probe) => r
            .map_err(|_| io::Error::other("probe timeout"))
            .and_then(|r| r),
        _ = cancelled(cancel) => Err(io::Error::other("cancelled")),
    };
    if metadata.is_err() {
        let _ = probe.kill().await;
    }
    let probe_status = wait_child(&mut probe, cancel).await;
    let metadata = metadata?;
    let probe_status = probe_status?;
    if !probe_status.success() {
        return Err(io::Error::other("probe failed"));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&metadata).map_err(|_| io::Error::other("probe JSON"))?;
    let stream = json
        .get("streams")
        .and_then(|v| v.as_array())
        .and_then(|items| items.first())
        .ok_or_else(|| io::Error::other("probe streams"))?;
    if stream.get("codec_name").and_then(|v| v.as_str()) != Some("mp3") {
        return Err(io::Error::other("unexpected media format"));
    }
    let rate = stream
        .get("sample_rate")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<u32>().ok())
        .ok_or_else(|| io::Error::other("unexpected media format"))?;
    let channels = u32::try_from(stream.get("channels").and_then(|v| v.as_u64()).unwrap_or(0))
        .map_err(|_| io::Error::other("unexpected media format"))?;
    Ok((rate, channels))
}

/// 旧版章节成品可能使用立体声和服务商原始采样率。
pub(crate) async fn measure_mp3(
    mut input: std::fs::File,
    bounds: OperationBudget,
    cancel: Cancellation,
    rate: u32,
    channels: u32,
) -> io::Result<(u64, u64)> {
    use std::io::{Seek, SeekFrom};
    input.seek(SeekFrom::Start(0))?;
    let mut probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mp3",
            "-i",
            "pipe:0",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name,sample_rate,channels",
            "-of",
            "json",
        ])
        .stdin(Stdio::from(input.try_clone()?))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut probe_output = probe
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("probe stdout"))?;
    let read_probe = async {
        let mut bytes = Vec::new();
        (&mut probe_output)
            .take(65_537)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() > 65_536 {
            return Err(io::Error::other("probe limit"));
        }
        Ok(bytes)
    };
    let metadata = tokio::select! {
        r = tokio::time::timeout(CHILD_DEADLINE, read_probe) => r.map_err(|_| io::Error::other("probe timeout")).and_then(|r| r),
        _ = cancelled(&cancel) => Err(io::Error::other("cancelled")),
    };
    if metadata.is_err() {
        let _ = probe.kill().await;
    }
    let probe_status = wait_child(&mut probe, &cancel).await;
    let metadata = metadata?;
    let probe_status = probe_status?;
    if !probe_status.success() {
        return Err(io::Error::other("probe failed"));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&metadata).map_err(|_| io::Error::other("probe JSON"))?;
    let streams = json
        .get("streams")
        .and_then(|v| v.as_array())
        .filter(|v| v.len() == 1)
        .ok_or_else(|| io::Error::other("probe streams"))?;
    let stream = &streams[0];
    if stream.get("codec_name").and_then(|v| v.as_str()) != Some("mp3")
        || stream
            .get("sample_rate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u32>().ok())
            != Some(rate)
        || stream.get("channels").and_then(|v| v.as_u64()) != Some(u64::from(channels))
    {
        return Err(io::Error::other("unexpected media format"));
    }
    input.seek(SeekFrom::Start(0))?;
    let mut child = ffmpeg()
        .args([
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mp3",
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-ar",
            &rate.to_string(),
            "-ac",
            &channels.to_string(),
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("decoder stdout"))?;
    let read = async {
        let frame_bytes = 2 * u64::from(channels);
        let mut total = 0u64;
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = tokio::time::timeout(CHILD_DEADLINE, output.read(&mut buf))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "measurement stalled"))??;
            if n == 0 {
                break;
            }
            total = total
                .checked_add(n as u64)
                .ok_or_else(|| io::Error::other("sample overflow"))?;
            if total > bounds.samples.saturating_mul(frame_bytes) {
                return Err(io::Error::other("sample limit"));
            }
        }
        if total == 0 || total % frame_bytes != 0 {
            return Err(io::Error::other("invalid PCM"));
        }
        let samples = total / frame_bytes;
        Ok((
            samples,
            samples
                .checked_mul(1000)
                .ok_or_else(|| io::Error::other("duration overflow"))?
                / u64::from(rate),
        ))
    };
    let result = tokio::select! {
        r = read => r,
        _ = cancelled(&cancel) => Err(io::Error::other("cancelled")),
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    let status = wait_child(&mut child, &cancel).await;
    let measurement = result?;
    if !status?.success() {
        return Err(io::Error::other("validation failed"));
    }
    Ok(measurement)
}

/// 通过文件解复用器测量已保存的 MP3，让 FFmpeg 应用 Xing/LAME 的无缝播放延迟与填充信息。
/// 管道输入无法定位，会保留尾部填充，不能用于核对语音工厂成品时长。
pub(crate) async fn measure_mp3_file(
    path: &std::path::Path,
    bounds: OperationBudget,
    cancel: Cancellation,
) -> io::Result<(u64, u64)> {
    use std::process::Stdio;
    let mut probe = Command::new("ffprobe");
    probe
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name,sample_rate,channels",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut probe = probe.spawn()?;
    let mut probe_output = probe
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("probe stdout"))?;
    let read_probe = async {
        let mut bytes = Vec::new();
        (&mut probe_output)
            .take(65_537)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() > 65_536 {
            return Err(io::Error::other("probe limit"));
        }
        Ok(bytes)
    };
    let metadata = tokio::select! {
        r = tokio::time::timeout(CHILD_DEADLINE, read_probe) => r.map_err(|_| io::Error::other("probe timeout")).and_then(|r| r),
        _ = cancelled(&cancel) => Err(io::Error::other("cancelled")),
    };
    if metadata.is_err() {
        let _ = probe.kill().await;
    }
    let probe_status = wait_child(&mut probe, &cancel).await;
    let metadata = metadata?;
    let probe_status = probe_status?;
    if !probe_status.success() {
        return Err(io::Error::other("probe failed"));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&metadata).map_err(|_| io::Error::other("probe JSON"))?;
    let streams = json
        .get("streams")
        .and_then(|v| v.as_array())
        .filter(|v| v.len() == 1)
        .ok_or_else(|| io::Error::other("probe streams"))?;
    let stream = &streams[0];
    if stream.get("codec_name").and_then(|v| v.as_str()) != Some("mp3")
        || stream.get("sample_rate").and_then(|v| v.as_str()) != Some("24000")
        || stream.get("channels").and_then(|v| v.as_u64()) != Some(1)
    {
        return Err(io::Error::other("unexpected media format"));
    }
    let max_bytes = bounds
        .samples
        .checked_mul(2)
        .ok_or_else(|| io::Error::other("sample overflow"))?;
    let mut child = ffmpeg()
        .args(["-protocol_whitelist", "file", "-f", "mp3", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-ar",
            "24000",
            "-ac",
            "1",
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("decoder stdout"))?;
    let read = async {
        let mut total = 0u64;
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = tokio::time::timeout(CHILD_DEADLINE, output.read(&mut buf))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "measurement stalled"))??;
            if n == 0 {
                break;
            }
            total = total
                .checked_add(n as u64)
                .ok_or_else(|| io::Error::other("sample overflow"))?;
            if total > max_bytes {
                return Err(io::Error::other("sample limit"));
            }
        }
        if total == 0 || total % 2 != 0 {
            return Err(io::Error::other("invalid PCM"));
        }
        let samples = total / 2;
        let ms = samples
            .checked_mul(1000)
            .ok_or_else(|| io::Error::other("duration overflow"))?
            / 24_000;
        Ok((samples, ms))
    };
    let result = tokio::select! {
        r = read => r,
        _ = cancelled(&cancel) => Err(io::Error::other("cancelled")),
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    let status = wait_child(&mut child, &cancel).await;
    let measurement = result?;
    if !status?.success() {
        return Err(io::Error::other("validation failed"));
    }
    Ok(measurement)
}

// A non-seekable libmp3lame output has no gapless Xing trim. Decoder delay
// (529) plus encoder lookahead (576) precedes the first input sample.
pub(crate) const DELAY: u64 = 1105;
// Only recognize the 24 kHz, mono MPEG-2 Layer III framing produced by
// our streaming writer, or a validated gapless tag. FFmpeg's pipe demuxer
// drops the front skip indicated by Xing, but may retain the final padding.
pub(crate) fn offset(file: &std::fs::File, samples: u64) -> Option<u64> {
    use std::os::unix::fs::FileExt;
    let mut header = [0u8; 256];
    file.read_exact_at(&mut header, 0).ok()?;
    let tag = header.starts_with(b"ID3");
    let pos = if tag {
        if header[5] != 0 || header[6..10].iter().any(|b| *b >= 128) {
            return None;
        }
        10 + header[6..10]
            .iter()
            .fold(0usize, |n, b| 128 * n + usize::from(*b))
    } else {
        0
    };
    let frame = header.get(pos..pos + 160)?;
    if frame[..2] != [0xff, 0xf3] || frame[2] & 0x0c != 4 || frame[3] & 0xc0 != 0xc0 {
        return None;
    }
    if matches!(&frame[13..17], b"Xing" | b"Info") {
        let flags = u32::from_be_bytes(frame[17..21].try_into().ok()?);
        if flags > 15 || flags & 1 == 0 {
            return None;
        }
        let frames = u32::from_be_bytes(frame[21..25].try_into().ok()?) as u64;
        let p = 25
            + if flags & 2 != 0 { 4 } else { 0 }
            + if flags & 4 != 0 { 100 } else { 0 }
            + if flags & 8 != 0 { 4 } else { 0 };
        let encoder = frame.get(p..p + 24)?;
        if !matches!(&encoder[..4], b"Lavc" | b"LAME") {
            return None;
        }
        let skip = (u64::from(encoder[21]) << 4) + u64::from(encoder[22] >> 4) + 529;
        return (frames * 576 == samples + skip).then_some(0);
    }
    (tag && header[10..pos].windows(4).any(|w| w == b"Lavf")
        && frame[2] == 0x84
        && samples.is_multiple_of(576)
        && file.metadata().ok()?.len() == pos as u64 + samples / 576 * 192)
        .then_some(DELAY)
}

pub(crate) async fn decode_pcm(input: std::fs::File, output: std::fs::File) -> io::Result<u64> {
    // Even an 8 kb/s MP3 expands to only 48 bytes of mono PCM per byte.
    let limit = input
        .metadata()?
        .len()
        .checked_mul(64)
        .ok_or_else(|| io::Error::other("PCM overflow"))?;
    decode_bounded(input, tokio::fs::File::from_std(output), "mp3", limit).await
}
pub(crate) async fn decode_bounded(
    input: std::fs::File,
    mut out: impl AsyncWrite + Unpin,
    format: &str,
    limit: u64,
) -> io::Result<u64> {
    let mut decoder = ffmpeg()
        .args([
            "-protocol_whitelist",
            "pipe",
            "-f",
            format,
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-ar",
            "24000",
            "-ac",
            "1",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = decoder.stdout.take().unwrap().take(limit.saturating_add(1));
    let copy = async {
        let mut n = 0;
        let mut buf = vec![0; 16384];
        loop {
            let read = tokio::time::timeout(CHILD_DEADLINE, pipe.read(&mut buf)).await??;
            if read == 0 {
                break;
            }
            tokio::time::timeout(CHILD_DEADLINE, out.write_all(&buf[..read])).await??;
            n += read as u64;
        }
        tokio::time::timeout(CHILD_DEADLINE, out.flush()).await??;
        Ok::<u64, io::Error>(n)
    }
    .await;
    if !matches!(copy, Ok(n) if n>0 && n<=limit && n%2==0) {
        let _ = decoder.kill().await;
    }
    let status = wait_child(&mut decoder, &Cancellation::new()).await;
    let n = copy?;
    if n == 0 || n > limit || n % 2 != 0 || !status?.success() {
        return Err(io::Error::other("invalid decoded media"));
    }
    Ok(n / 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_scales_with_verified_leaves() {
        let b = OperationBudget::publication(513).unwrap();
        // Simulate 513 long leaves at the streaming encoder's 64 kb/s
        // without allocating multi-gigabyte fixture files.
        let (mut bytes, mut samples) = (0u64, 0u64);
        for _ in 0..b.chunk_count {
            bytes += 12 * 1024 * 1024;
            samples += 36 * 1024 * 1024;
            assert!(bytes <= b.output_bytes && samples <= b.samples);
        }
        assert!(bytes > 2144 * 1024 * 1024);
        assert!(samples > 134 * 128 * 1024 * 1024);
        assert!(OperationBudget::from_plan(b.chunk_count, bytes, samples).is_ok());
        assert!(OperationBudget::publication(usize::MAX).is_err());
    }

    #[tokio::test]
    async fn progress_renews_watchdog_then_idle_expires() {
        let (tx, rx) = tokio::sync::watch::channel(());
        let watch = stalled(rx, Duration::from_millis(200));
        tokio::pin!(watch);
        for _ in 0..8 {
            assert!(tokio::time::timeout(Duration::from_millis(40), &mut watch)
                .await
                .is_err());
            tx.send_replace(());
        }
        tokio::time::timeout(Duration::from_secs(2), watch)
            .await
            .unwrap();
    }

    async fn tone(path: &std::path::Path, frequency: u32) {
        assert!(Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={frequency}:sample_rate=24000:duration=0.25"),
                "-ac",
                "1",
                "-c:a",
                "libmp3lame"
            ])
            .arg(path)
            .status()
            .await
            .unwrap()
            .success());
    }
    #[tokio::test]
    async fn ordered_distinct_tones_and_cancellation_during_output() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a.mp3");
        let b = tmp.path().join("b.mp3");
        tone(&a, 440).await;
        tone(&b, 880).await;
        let bounds = OperationBudget::from_plan(2, 1024 * 1024, 24000).unwrap();
        let mut joined = Vec::new();
        merge(
            vec![
                std::fs::File::open(&a).unwrap(),
                std::fs::File::open(&b).unwrap(),
            ],
            &mut joined,
            bounds,
            Cancellation::new(),
        )
        .await
        .unwrap();
        let file = tmp.path().join("ordered.mp3");
        std::fs::write(&file, &joined).unwrap();
        let pcm = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(file)
            .args(["-f", "s16le", "-ac", "1", "-ar", "24000", "pipe:1"])
            .output()
            .await
            .unwrap();
        assert!(pcm.status.success());
        let samples = pcm
            .stdout
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect::<Vec<_>>();
        let crossings = |start: usize| {
            samples[start..start + 2400]
                .windows(2)
                .filter(|pair| pair[0] <= 0 && pair[1] > 0)
                .count()
        };
        let first = crossings(1920);
        let second = crossings(8400);
        assert!((35..=55).contains(&first));
        assert!((75..=100).contains(&second));
        struct Blocked(std::sync::Arc<tokio::sync::Notify>);
        impl tokio::io::AsyncWrite for Blocked {
            fn poll_write(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                _: &[u8],
            ) -> std::task::Poll<io::Result<usize>> {
                self.0.notify_one();
                std::task::Poll::Pending
            }
            fn poll_flush(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<io::Result<()>> {
                std::task::Poll::Pending
            }
            fn poll_shutdown(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<io::Result<()>> {
                std::task::Poll::Pending
            }
        }
        let started = std::sync::Arc::new(tokio::sync::Notify::new());
        let cancel = Cancellation::new();
        let running = cancel.clone();
        let writer = Blocked(started.clone());
        let files = vec![
            std::fs::File::open(a).unwrap(),
            std::fs::File::open(b).unwrap(),
        ];
        let task = tokio::spawn(async move { merge(files, writer, bounds, running).await });
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        cancel.cancel();
        assert!(tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .is_err());
    }
    #[tokio::test]
    async fn synthetic_mp3_merge_measure_and_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("input.mp3");
        let result = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=24000:duration=0.1",
                "-ac",
                "1",
                "-c:a",
                "libmp3lame",
            ])
            .arg(&input)
            .status()
            .await
            .unwrap();
        assert!(result.success());
        let bounds = OperationBudget::from_plan(2, 1024 * 1024, 24000).unwrap();
        let mut output = Vec::new();
        let merged = merge(
            vec![
                std::fs::File::open(&input).unwrap(),
                std::fs::File::open(&input).unwrap(),
            ],
            &mut output,
            bounds,
            Cancellation::new(),
        )
        .await
        .unwrap();
        assert_eq!(merged.bytes, output.len() as u64);
        let joined = tmp.path().join("joined.mp3");
        std::fs::write(&joined, &output).unwrap();
        let (samples, duration) = measure(
            std::fs::File::open(&joined).unwrap(),
            bounds,
            Cancellation::new(),
        )
        .await
        .unwrap();
        assert!(samples > 0 && duration > 0);
        let cancel = Cancellation::new();
        cancel.cancel();
        assert!(merge(
            vec![
                std::fs::File::open(&input).unwrap(),
                std::fs::File::open(&input).unwrap()
            ],
            tokio::io::sink(),
            bounds,
            cancel
        )
        .await
        .is_err());
        assert!(OperationBudget::from_plan(0, 1, 1).is_err());
        for limits in [
            OperationBudget::from_plan(2, 1, 24000).unwrap(),
            OperationBudget::from_plan(2, 1024 * 1024, 1).unwrap(),
        ] {
            assert!(merge(
                vec![
                    std::fs::File::open(&input).unwrap(),
                    std::fs::File::open(&input).unwrap()
                ],
                tokio::io::sink(),
                limits,
                Cancellation::new()
            )
            .await
            .is_err());
        }
        assert!(merge(
            vec![std::fs::File::open(&input).unwrap()],
            tokio::io::sink(),
            bounds,
            Cancellation::new()
        )
        .await
        .is_err());
        let bad = tmp.path().join("bad.mp3");
        std::fs::write(&bad, b"invalid synthetic mp3").unwrap();
        assert!(measure(
            std::fs::File::open(&bad).unwrap(),
            bounds,
            Cancellation::new()
        )
        .await
        .is_err());
    }
}
