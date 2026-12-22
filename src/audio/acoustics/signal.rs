//! 输入为 24 kHz 单声道小端有符号 16 位采样，仅返回事件区间与覆盖情况。
use rustfft::{num_complex::Complex32, FftPlanner};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};

const FRAME: usize = 960;
const STEP: usize = 240;
const MAX_EVENTS: usize = 32;
type Spectrum = [f32; 13];
// Band edges in 25 Hz bins.
const EDGES: [usize; 14] = [3, 6, 10, 14, 20, 28, 40, 56, 80, 112, 152, 200, 260, 320];

#[derive(Serialize)]
pub struct Event {
    pub kind: &'static str,
    pub start_ms: usize,
    pub end_ms: usize,
}
#[derive(Serialize, Default)]
pub struct Report {
    pub duration_ms: usize,
    pub voiced_percent: usize,
    pub comparisons: usize,
    pub reference_comparisons: usize,
    pub mode: &'static str,
    pub reference: &'static str,
    pub events: Vec<Event>,
    pub truncated: bool,
}
impl Report {
    fn flag(&mut self, kind: &'static str, start_ms: usize, end_ms: usize) {
        if let Some(last) = self.events.iter_mut().rev().find(|e| e.kind == kind) {
            if start_ms <= last.end_ms {
                last.end_ms = last.end_ms.max(end_ms);
                return;
            }
        }
        if self.events.len() == MAX_EVENTS {
            self.truncated = true;
            return;
        }
        self.events.push(Event {
            kind,
            start_ms,
            end_ms,
        })
    }
}
struct Profile {
    pitch: f32,
    bands: Spectrum,
}
fn median(v: &mut [f32]) -> f32 {
    let at = v.len() / 2;
    *v.select_nth_unstable_by(at, f32::total_cmp).1
}
fn distance(a: &Spectrum, b: &Spectrum) -> f32 {
    (a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>() / 13.).sqrt()
}
fn changed(a: &Profile, b: &Profile) -> bool {
    (12. * (a.pitch / b.pitch).log2()).abs() >= 3. && distance(&a.bands, &b.bands) >= 3.
}
// First strong local autocorrelation peak, limited to speech pitch.
// Decimate to 8 kHz after averaging triples.
fn pitch(x: &[f32; FRAME]) -> Option<f32> {
    let y: [f32; 320] = std::array::from_fn(|i| x[3 * i..3 * i + 3].iter().sum());
    let mut corr = [0.; 109];
    for lag in 19..109 {
        let (mut ab, mut aa, mut bb) = (0., 0., 0.);
        for (&a, &b) in y.iter().zip(&y[lag..]) {
            ab += a * b;
            aa += a * a;
            bb += b * b;
        }
        corr[lag] = ab / (aa * bb).sqrt().max(1e-10);
    }
    let floor = 0.55f32.max(0.9 * corr.iter().copied().fold(0., f32::max));
    (20..108)
        .find(|&i| corr[i] >= floor && corr[i] >= corr[i - 1] && corr[i] > corr[i + 1])
        .map(|i| 8000. / i as f32)
}

fn extract(
    bytes: &[u8],
    mut report: Option<&mut Report>,
    stop: &AtomicBool,
) -> Option<Vec<Option<Profile>>> {
    let fft = FftPlanner::new().plan_fft_forward(FRAME);
    let mut scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
    let hann: [f32; FRAME] = std::array::from_fn(|i| {
        0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (FRAME - 1) as f32).cos()
    });
    let mut run = 0;
    let mut frames = Vec::new();
    for (i, raw) in bytes.windows(2 * FRAME).step_by(2 * STEP).enumerate() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let x: [f32; FRAME] = std::array::from_fn(|j| {
            i16::from_le_bytes([raw[j * 2], raw[j * 2 + 1]]) as f32 / 32768.
        });
        if x.iter().map(|v| v * v).sum::<f32>() <= FRAME as f32 * 10f32.powf(-4.2) {
            run = 0;
            frames.push(None);
            continue;
        }
        let mut buf: [Complex32; FRAME] =
            std::array::from_fn(|j| Complex32::new(x[j] * hann[j], 0.));
        fft.process_with_scratch(&mut buf, &mut scratch);
        let p: [f32; 481] = std::array::from_fn(|j| buf[j].norm_sqr());
        let total: f32 = p[3..].iter().sum();
        let (bin, peak) = p[3..]
            .windows(3)
            .enumerate()
            .map(|(k, w)| (k + 4, w.iter().sum::<f32>()))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        if bin >= 28 && peak >= total * 0.65 && total > 0. {
            run += 1;
            if run >= 20 {
                if let Some(r) = report.as_deref_mut() {
                    r.flag("high_tone", (i + 1 - run) * 10, i * 10 + 40)
                }
            }
            frames.push(None);
            continue;
        }
        run = 0;
        frames.push(pitch(&x).map(|pitch| {
            let mut bands: Spectrum = std::array::from_fn(|k| {
                10. * p[EDGES[k]..EDGES[k + 1]]
                    .iter()
                    .sum::<f32>()
                    .max(1e-8)
                    .log10()
            });
            let mean = bands.iter().sum::<f32>() / 13.;
            for b in &mut bands {
                *b -= mean
            }
            Profile { pitch, bands }
        }));
    }
    Some(frames)
}
fn profile(frames: &[Option<Profile>]) -> Option<Profile> {
    let voices: Vec<_> = frames.iter().flatten().collect();
    if voices.len() < 50 || voices.len() * 5 < frames.len() {
        return None;
    }
    let pitch = median(&mut voices.iter().map(|v| v.pitch).collect::<Vec<_>>());
    let bands =
        std::array::from_fn(|i| median(&mut voices.iter().map(|v| v.bands[i]).collect::<Vec<_>>()));
    Some(Profile { pitch, bands })
}

pub fn analyze(
    bytes: &[u8],
    reference: Option<&[u8]>,
    chunks: &[(usize, usize)],
    stop: &AtomicBool,
) -> Option<Report> {
    let duration = bytes.len() / 48;
    let mut r = Report {
        duration_ms: duration,
        ..Default::default()
    };
    let frames = extract(bytes, Some(&mut r), stop)?;
    r.voiced_percent = 100 * frames.iter().flatten().count() / frames.len().max(1);
    let baseline = if let Some(wav) = reference {
        profile(&extract(wav, None, stop)?)
    } else {
        None
    };
    r.reference = if baseline.is_some() {
        "available"
    } else if reference.is_some() {
        "insufficient"
    } else {
        "unavailable"
    };
    let exact = chunks.len() >= 2;
    r.mode = if exact { "chunks" } else { "windows" };
    let windows: Vec<_> = if exact {
        chunks.to_vec()
    } else {
        (4000..=duration)
            .step_by(2000)
            .map(|end| (end - 4000, end))
            .collect()
    };
    let profiles: Vec<_> = windows
        .iter()
        .map(|&(start, end)| {
            let first = start.div_ceil(10);
            let last = (end / 10).saturating_sub(3).min(frames.len());
            profile(frames.get(first..last)?)
        })
        .collect();
    let good: Vec<_> = profiles.iter().flatten().collect();
    let typical: Spectrum = if good.is_empty() {
        [0.; 13]
    } else {
        std::array::from_fn(|i| median(&mut good.iter().map(|v| v.bands[i]).collect::<Vec<_>>()))
    };
    for (i, &(start, end)) in windows.iter().enumerate() {
        let Some(current) = &profiles[i] else {
            continue;
        };
        if let Some(base) = &baseline {
            r.reference_comparisons += 1;
            if changed(base, current) {
                r.flag("reference_difference", start, end)
            }
        }
        let Some(prev) = i
            .checked_sub(if exact { 1 } else { 2 })
            .and_then(|j| profiles[j].as_ref())
        else {
            continue;
        };
        // Without exact seams, require sustained departure across two overlapping windows.
        let sustained = if exact {
            true
        } else {
            let Some(Some(next)) = profiles.get(i + 1) else {
                continue;
            };
            distance(&current.bands, &typical) >= 3.5 && distance(&next.bands, &typical) >= 3.5
        };
        r.comparisons += 1;
        if sustained && changed(prev, current) {
            r.flag("voice_change", start, end)
        }
    }
    r.events.sort_by_key(|e| e.start_ms);
    Some(r)
}
