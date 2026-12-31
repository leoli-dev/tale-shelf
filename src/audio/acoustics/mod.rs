//! 仅在所有者主动请求时执行分析，不创建后台任务、不写入文件，也不访问网络。
mod signal;
mod source;
use crate::{
    http::{ApiError, StrictJson},
    library::{fail, LibraryState},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::Semaphore;

static SLOT: Semaphore = Semaphore::const_new(1);

#[cfg(test)]
pub(crate) mod test_sync {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};
    use tokio::sync::Notify;

    type GatePair = (Arc<Notify>, Arc<Notify>);

    static GATES: LazyLock<Mutex<HashMap<String, GatePair>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) struct GateGuard(String);

    impl Drop for GateGuard {
        fn drop(&mut self) {
            if let Ok(mut gates) = GATES.lock() {
                if let Some((acquired, release)) = gates.remove(&self.0) {
                    acquired.notify_waiters();
                    release.notify_waiters();
                }
            }
        }
    }

    pub(crate) fn arm(id: &str) -> (Arc<Notify>, Arc<Notify>, GateGuard) {
        let acquired = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        GATES
            .lock()
            .unwrap()
            .insert(id.to_owned(), (acquired.clone(), release.clone()));
        (acquired, release, GateGuard(id.to_owned()))
    }

    pub(super) async fn wait_if_armed(id: &str) {
        let gate = GATES.lock().unwrap().remove(id);
        if let Some((acquired, release)) = gate {
            acquired.notify_one();
            release.notified().await;
        }
    }
}
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route("/api/v1/audio/{id}/acoustics", post(run))
        .layer(axum::extract::DefaultBodyLimit::max(1024))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    revision_id: String,
}
fn unavailable() -> ApiError {
    fail(
        StatusCode::UNPROCESSABLE_ENTITY,
        "VALIDATION_FAILED",
        "无法验证音频或版本",
    )
}
struct Stop(Arc<AtomicBool>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed)
    }
}
async fn run(
    State(s): State<LibraryState>,
    Path(id): Path<String>,
    h: HeaderMap,
    StrictJson(req): StrictJson<Request>,
) -> Result<impl IntoResponse, ApiError> {
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        inspect(&s, &h, &id, &req.revision_id),
    )
    .await
    .map_err(|_| {
        fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "ACOUSTIC_TIMEOUT",
            "分析超时",
        )
    })??;
    Ok((
        [("cache-control", "private, no-store"), ("vary", "Cookie")],
        Json(result),
    ))
}

async fn inspect(
    s: &LibraryState,
    h: &HeaderMap,
    id: &str,
    revision: &str,
) -> Result<signal::Report, ApiError> {
    let snapshot = source::snapshot(s, h, id, revision).await?;
    // A disconnected client also cancels CPU work. Keep the slot until the
    // blocking task actually exits, even if its JoinHandle has been dropped.
    let slot = Arc::new(SLOT.try_acquire().map_err(|_| {
        fail(
            StatusCode::TOO_MANY_REQUESTS,
            "ACOUSTIC_BUSY",
            "已有分析正在进行",
        )
    })?);
    #[cfg(test)]
    test_sync::wait_if_armed(id).await;
    let stop = Stop(Arc::default());
    let (audio, stamp) = snapshot
        .audio
        .decode(&s.files, "mp3", 600, slot.clone())
        .await
        .map_err(|_| unavailable())?;
    let chunks = snapshot
        .chunks(&s.files, audio.len() / 2)
        .unwrap_or_default();
    let reference = if let Some(r) = &snapshot.reference {
        snapshot.recheck(s, h, id, revision).await?;
        r.decode(&s.files, "wav", 300, slot.clone()).await.ok()
    } else {
        None
    };
    let ref_stamp = reference.as_ref().map(|(_, stamp)| *stamp);
    let flag = stop.0.clone();
    let guard = slot.clone();
    let report = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        signal::analyze(
            &audio,
            reference.as_ref().map(|(bytes, _)| bytes.as_slice()),
            &chunks,
            &flag,
        )
    })
    .await
    .map_err(|_| unavailable())?
    .ok_or_else(unavailable)?;
    snapshot.recheck(s, h, id, revision).await?;
    snapshot.audio.verify(&s.files, stamp)?;
    if let (Some(r), Some(stamp)) = (&snapshot.reference, ref_stamp) {
        r.verify(&s.files, stamp)?
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(hz: f32, ms: usize) -> Vec<u8> {
        (0..ms * 24)
            .flat_map(|i| {
                ((12000. * (i as f32 * std::f32::consts::TAU * hz / 24000.).sin()) as i16)
                    .to_le_bytes()
            })
            .collect()
    }
    fn scan(pcm: &[u8]) -> signal::Report {
        signal::analyze(pcm, None, &[], &AtomicBool::default()).unwrap()
    }
    #[test]
    fn high_tone_requires_level_duration_and_frequency() {
        for (hz, ms) in [(950., 229), (650., 400), (0., 500)] {
            assert!(scan(&tone(hz, ms)).events.is_empty())
        }
        assert_eq!(scan(&tone(925., 230)).events.len(), 1);
        let quiet: Vec<_> = tone(900., 400)
            .chunks_exact(2)
            .flat_map(|s| (i16::from_le_bytes([s[0], s[1]]) / 100).to_le_bytes())
            .collect();
        assert!(scan(&quiet).events.is_empty());
        let silent = scan(&vec![0; 48000 * 11]);
        assert_eq!((silent.voiced_percent, silent.comparisons), (0, 0));
    }
    #[test]
    fn comparisons_require_voice_and_report_no_features() {
        let low = tone(150., 1000);
        let high = tone(280., 1000);
        let chunks = [(0, 1000), (1000, 2000)];
        for (second, count) in [(&low, 0), (&high, 2)] {
            let r = signal::analyze(
                &[low.as_slice(), second].concat(),
                Some(&low),
                &chunks,
                &AtomicBool::default(),
            )
            .unwrap();
            assert_eq!(
                (r.comparisons, r.reference_comparisons, r.events.len()),
                (1, 2, count)
            );
            let json = serde_json::to_string(&r).unwrap();
            for key in ["pitch", "bands", "hash", "text", "path"] {
                assert!(!json.contains(key))
            }
        }
        let r = signal::analyze(&low, Some(&[0; 4800]), &[], &AtomicBool::default()).unwrap();
        assert_eq!(r.reference, "insufficient");
    }
    #[test]
    fn sustained_sliding_change() {
        let mut pcm = tone(160., 12000);
        pcm.extend(tone(275., 6000));
        let r = scan(&pcm);
        assert!(r
            .events
            .iter()
            .any(|e| e.kind == "voice_change" && e.start_ms == 12000));
        assert!(scan(&tone(160., 10000)).events.is_empty());
    }
    #[test]
    fn cap_and_cancellation() {
        let mut pcm = tone(1000., 250);
        pcm.extend([0; 4800]);
        let r = scan(&pcm.repeat(34));
        assert!(r.truncated);
        assert_eq!(r.events.len(), 32);
        let flag = Arc::new(AtomicBool::default());
        drop(Stop(flag.clone()));
        assert!(signal::analyze(&pcm, None, &[], &flag).is_none());
    }
}
