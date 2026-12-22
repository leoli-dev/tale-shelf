//! 每块使用一种标记音，每 80 毫秒再叠加另一种计时音。无需语音或识别服务。
//! 第三块将节拍 `168..179` 分配给合成字符 `515..518`。
use super::{decode_pcm_24k_mono, Command};
use std::f64::consts::TAU;

const TICK: usize = 80 * 24;
const GAP: usize = 11 * TICK;

fn signal(block: usize) -> Vec<i16> {
    let ticks = if block == 2 { 200 } else { 6 + block % 3 };
    (0..ticks * TICK)
        .map(|i| {
            let t = TAU * (i % TICK) as f64 / 24000.;
            let identity = 300 + 50 * block;
            let clock = 1500 + 25 * ((i / TICK * 73) % 211);
            (6000. * ((identity as f64 * t).sin() + (clock as f64 * t).sin())) as i16
        })
        .collect()
}

async fn encode(pcm: &[i16]) -> Vec<u8> {
    let file = tempfile::NamedTempFile::new().unwrap();
    let data: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
    std::fs::write(file.path(), data).unwrap();
    let out = Command::new("ffmpeg")
        .args([
            "-nostdin", "-v", "error", "-f", "s16le", "-ar", "24000", "-ac", "1", "-i",
        ])
        .arg(file.path())
        .args(["-c:a", "libmp3lame", "-b:a", "64k", "-f", "mp3", "pipe:1"])
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn energy(x: &[i16]) -> f64 {
    if x.is_empty() {
        return 0.;
    }
    x.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / x.len() as f64
}

// Estimate one global encoder delay using the first two ticks only. Never
// resynchronize per seam or per window, which would hide a skip or insertion.
fn delay(reference: &[i16], decoded: &[i16]) -> usize {
    let lag = (0..=1500)
        .min_by_key(|&lag| {
            (0..2 * TICK)
                .step_by(4)
                .map(|i| (i64::from(reference[i]) - i64::from(decoded[i + lag])).pow(2))
                .sum::<i64>()
        })
        .unwrap();
    assert!(energy(&decoded[..lag]) < 100_000.);
    lag
}

// Compare energy and normalized correlation. Include quiet encoder padding
// on both sides of every join, where correlation alone is ill-conditioned.
fn intact(x: &[i16], y: &[i16]) -> bool {
    if x.len() != y.len() {
        return false;
    }
    let (a, b) = (energy(x), energy(y));
    if a < 100_000. {
        return b < 200_000.;
    }
    let dot = x
        .iter()
        .zip(y)
        .map(|(&u, &v)| f64::from(u) * f64::from(v))
        .sum::<f64>();
    (0.65..1.25).contains(&(b / a)) && dot > 0.94 * x.len() as f64 * (a * b).sqrt()
}

pub(super) async fn bank(n: usize) -> (Vec<Vec<u8>>, Vec<i16>) {
    let mut bank = Vec::new();
    let mut ordered = Vec::new();
    for i in 0..n {
        let source = signal(i);
        let bytes = encode(&source).await;
        let raw = decode_pcm_24k_mono(&bytes).await;
        let start = delay(&source, &raw);
        assert_eq!(detect(&source, &raw[start..]), None, "raw {i}");
        ordered.extend(raw);
        bank.push(bytes);
    }
    (bank, ordered)
}

pub(super) async fn verify(ordered: &[i16], mp3: &[u8]) -> Vec<i16> {
    let final_pcm = decode_pcm_24k_mono(mp3).await;
    let lag = delay(ordered, &final_pcm);
    let (body, pad) = final_pcm[lag..].split_at(ordered.len());
    assert!(pad.len() < 576 && energy(pad) < 100_000.);
    for (i, (x, y)) in ordered.chunks(480).zip(body.chunks(480)).enumerate() {
        assert!(intact(x, y), "PCM divergence at {} ms, lag {lag}", i * 20);
    }
    eprintln!(
        "{} ordered samples, delay {lag}, padding {}",
        ordered.len(),
        pad.len()
    );
    body.to_vec()
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Fault {
    Silence,
    Deleted,
    Repeated,
    Other,
}

// Identify the first differing tick and test the entire remaining marker
// sequence at zero, advanced and delayed offsets (independent of file size).
fn detect(clean: &[i16], observed: &[i16]) -> Option<(usize, Fault)> {
    let at = clean
        .chunks_exact(TICK)
        .enumerate()
        .find(|(i, x)| {
            !observed
                .get(i * TICK..(i + 1) * TICK)
                .is_some_and(|y| intact(x, y))
        })?
        .0
        * TICK;
    let follows = |a: usize, b: usize| {
        clean.get(a..).is_some_and(|tail| {
            !tail.is_empty()
                && tail.chunks_exact(TICK).enumerate().all(|(i, x)| {
                    observed
                        .get(b + i * TICK..b + (i + 1) * TICK)
                        .is_some_and(|y| intact(x, y))
                })
        })
    };
    let Some(window) = observed.get(at..at + GAP) else {
        return Some((at / 24, Fault::Other));
    };
    let fault = if energy(window) < 100_000. && follows(at + GAP, at + GAP) {
        Fault::Silence
    } else if follows(at + GAP, at) {
        Fault::Deleted
    } else if at >= GAP && intact(&clean[at - GAP..at], window) && follows(at, at + GAP) {
        Fault::Repeated
    } else {
        Fault::Other
    };
    Some((at / 24, fault))
}

#[tokio::test]
async fn third_block_known_faults() {
    use crate::audio::merge::{merge, Cancellation, OperationBudget};
    let clean = signal(2);
    let at = 13_440 * 24;
    let end = 14_320 * 24;
    for fault in [
        None,
        Some(Fault::Silence),
        Some(Fault::Deleted),
        Some(Fault::Repeated),
    ] {
        let mut pcm = clean.clone();
        match fault {
            None => (),
            Some(Fault::Silence) => pcm[at..end].fill(0),
            Some(Fault::Deleted) => {
                pcm.drain(at..end);
            }
            Some(Fault::Repeated) => {
                pcm.splice(at..at, clean[at - (end - at)..at].iter().copied());
            }
            _ => unreachable!(),
        }
        let mp3 = encode(&pcm).await;
        let raw = decode_pcm_24k_mono(&mp3).await;
        let start = delay(&clean, &raw);
        let expected = fault.map(|f| (13440, f));
        assert_eq!(detect(&clean, &raw[start..]), expected, "raw response");

        // A faithful re-encode should preserve even a defective response.
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), mp3).unwrap();
        let mut merged = Vec::new();
        merge(
            vec![file.reopen().unwrap()],
            &mut merged,
            OperationBudget::from_plan(1, 1_000_000, 1_000_000).unwrap(),
            Cancellation::new(),
        )
        .await
        .unwrap();
        let body = verify(&raw, &merged).await;
        assert_eq!(detect(&clean, &body[start..]), expected, "merged");
    }
}
