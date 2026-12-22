use super::*;
use crate::tts::reading_ai::{
    detection::{self, ToneReport},
    listening::{Confidence, Fault, Finding},
};
use decision::{Match, Transcript};
use tokio::sync::{watch, Mutex};

// Queue before reserving any send. Recheck the lease and credentials after
// waiting. A CPU detector may accept only one recording at a time.
const TRANSCRIPTION: u8 = 1;
const PHONES: u8 = 2;
static DETECTORS: std::sync::LazyLock<Detectors> = std::sync::LazyLock::new(Detectors::new);

struct Detectors {
    transcription: Mutex<()>,
    phones: Mutex<()>,
    busy: watch::Sender<u8>,
}

impl Detectors {
    fn new() -> Self {
        Self {
            transcription: Mutex::new(()),
            phones: Mutex::new(()),
            busy: watch::channel(0).0,
        }
    }

    async fn acquire(&self, mask: u8) -> DetectorSlot<'_> {
        // FIFO admission per detector, always in the same order. Once a pair
        // reaches the head, later singles cannot keep alternating past it.
        // These guards only order waiters. Cancellation releases them, and
        // neither detector is marked busy until the whole set is available.
        let _asr = if mask & TRANSCRIPTION != 0 {
            Some(self.transcription.lock().await)
        } else {
            None
        };
        let _tone = if mask & PHONES != 0 {
            Some(self.phones.lock().await)
        } else {
            None
        };
        let mut changes = self.busy.subscribe();
        loop {
            if self.busy.send_if_modified(|busy| {
                if *busy & mask != 0 {
                    return false;
                }
                *busy |= mask;
                true
            }) {
                return DetectorSlot(self, mask);
            }
            changes.changed().await.expect("live detector state");
        }
    }
}

struct DetectorSlot<'a>(&'a Detectors, u8);

impl DetectorSlot<'_> {
    fn split(mut self) -> (Self, Self) {
        debug_assert_eq!(self.1, TRANSCRIPTION | PHONES);
        self.1 = TRANSCRIPTION;
        let phones = Self(self.0, PHONES);
        (self, phones)
    }
}

impl Drop for DetectorSlot<'_> {
    fn drop(&mut self) {
        self.0.busy.send_modify(|busy| *busy &= !self.1);
    }
}

#[cfg(test)]
tokio::task_local! {
    static QUEUED: Arc<tokio::sync::Notify>;
}

#[cfg(test)]
pub(in crate::tts) async fn wait_for_detector_settlement() {
    // The HTTP fixture has already received both requests. Each slot is
    // released only after that detector's ledger transaction has finished.
    drop(DETECTORS.acquire(TRANSCRIPTION | PHONES).await);
}

#[cfg(test)]
pub(in crate::tts) async fn during_detector_wait(
    job: impl std::future::Future<Output = ()>,
    change: impl std::future::Future<Output = ()>,
) {
    let slot = DETECTORS.acquire(PHONES).await;
    let queued = Arc::new(tokio::sync::Notify::new());
    tokio::join!(QUEUED.scope(queued.clone(), job), async {
        tokio::time::timeout(Duration::from_secs(5), queued.notified())
            .await
            .unwrap();
        change.await;
        drop(slot);
    });
}

#[tokio::test]
async fn detector_pair_has_priority_over_later_singles_and_releases_independently() {
    use std::future::{poll_fn, Future};
    use std::task::Poll;
    async fn pending(f: &mut std::pin::Pin<Box<impl Future>>) {
        poll_fn(|cx| {
            assert!(f.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await
    }
    let pool = Detectors::new();
    let first = pool.acquire(TRANSCRIPTION).await;
    let mut pair = Box::pin(pool.acquire(TRANSCRIPTION | PHONES));
    pending(&mut pair).await;
    assert_eq!(*pool.busy.borrow(), TRANSCRIPTION);
    let mut tone = Box::pin(pool.acquire(PHONES));
    let mut asr = Box::pin(pool.acquire(TRANSCRIPTION));
    pending(&mut tone).await;
    pending(&mut asr).await;
    drop(first);
    pending(&mut asr).await;
    pending(&mut tone).await;
    let (left, right) = pair.await.split();
    drop(right);
    let next = tone.await;
    pending(&mut asr).await;
    drop(left);
    let last = asr.await;
    drop((next, last));
    assert_eq!(*pool.busy.borrow(), 0);

    let held = pool.acquire(PHONES).await;
    let mut canceled = Box::pin(pool.acquire(TRANSCRIPTION | PHONES));
    pending(&mut canceled).await;
    drop(canceled);
    let independent = pool.acquire(TRANSCRIPTION).await;
    drop((held, independent));
    drop(pool.acquire(TRANSCRIPTION | PHONES).await);
    assert_eq!(*pool.busy.borrow(), 0);
}

fn clear() -> Finding {
    Finding {
        fault: Fault::Clean,
        confidence: Confidence::High,
        correction: None,
        confirmed: false,
    }
}

// A skipped recognizer is not positive evidence. Require two real,
// independent passes, not the defaults used when STT or acoustics are off.
fn advisory(w: &Settings, report: &ToneReport, heard: Transcript, signal: Signal) -> bool {
    w.tone_policy.unwrap_or_default() == workflow::TonePolicy::Lenient
        && w.tones
        && w.transcribe
        && w.acoustic
        && matches!(heard, Transcript::Verdict(Match::Exact))
        && signal == Signal::Normal
        && (!report.aligned || report.compared == 0)
        && report.issues.is_empty()
}

#[test]
fn incomplete_alignment_needs_two_clean_checks_and_no_conflict() {
    let mut w:Settings=serde_json::from_value(json!({"mode":"standard","transcribe":true,"tones":true,"acoustic":true,"retake":false,"limit":2,"listen":"off"})).unwrap();
    let mut report = ToneReport::default();
    let exact = Transcript::Verdict(Match::Exact);
    assert!(advisory(&w, &report, exact, Signal::Normal));
    for problem in [
        Match::Discrepancy,
        Match::Numeric,
        Match::Unintelligible,
        Match::Missing,
        Match::Extra,
    ] {
        assert!(!advisory(
            &w,
            &report,
            Transcript::Verdict(problem),
            Signal::Normal
        ));
    }
    assert!(!advisory(&w, &report, exact, Signal::Suspicious));
    assert!(!advisory(&w, &report, exact, Signal::Invalid));
    w.acoustic = false;
    assert!(!advisory(&w, &report, exact, Signal::Normal));
    w.acoustic = true;
    w.transcribe = false;
    assert!(!advisory(&w, &report, exact, Signal::Normal));
    w.transcribe = true;
    report.partial = true;
    report.compared = 1;
    assert!(advisory(&w, &report, exact, Signal::Normal));
    report.issues.push(detection::Mismatch {
        offset: 1,
        heard: "xing2".into(),
        expected: "hang2".into(),
        explicit: true,
    });
    assert!(!advisory(&w, &report, exact, Signal::Normal));
}
pub(super) fn tone_finding(
    report: &ToneReport,
    rules: &str,
    speech: &Speech<'_>,
    text: &str,
) -> Finding {
    let mut finding = clear();
    if !report.aligned || report.compared == 0 {
        finding.fault = if report.partial && !report.issues.is_empty() {
            Fault::Pronunciation
        } else {
            Fault::Uncertain
        };
        finding.confidence = Confidence::Low;
    } else if !report.issues.is_empty() {
        finding.fault = Fault::Pronunciation;
        finding.confidence = Confidence::Medium;
        if let Some(layer) = speech.policy.retake_layer() {
            for issue in report.issues.iter().filter(|i| i.explicit) {
                // Only correct an exact, unique position supported by the
                // frozen dictionary. A phoneme prediction is never a command.
                if let Some(rule) = rules.lines().find_map(|line| {
                    let mut fields = line.split_whitespace();
                    let word = fields.next()?;
                    let start = text[..text.find(word)?].chars().count();
                    let sound = fields.nth(issue.offset.checked_sub(start)?)?;
                    if sound != issue.expected {
                        return None;
                    }
                    detection::correction(text, line, speech.manual, layer)
                }) {
                    finding.correction = Some(rule);
                    break;
                }
            }
        }
    }
    finding
}

impl Clip {
    async fn wav(&self, task: Task<'_>) -> Result<Vec<u8>> {
        let path = if let Some(stage) = &self.combined {
            stage.path.clone()
        } else {
            task.worker
                .files
                .resolve(self.path.as_ref().ok_or(Stop::Changed)?)?
        };
        let mut file = takes::open_recording(&path)?;
        if !verified(&mut file, Some(&self.hash))? {
            return Err(Stop::Changed.into());
        }
        let mut wav = crate::stt::wav(file, 0., self.ms as f64 / 1000. + 0.1)
            .await
            .map_err(|_| Stop::Media)?;
        // FFmpeg writes unknown chunk sizes on pipes. Classic WAV readers
        // need the actual length, including the optional LIST metadata.
        let length = wav.len();
        wav[4..8].copy_from_slice(&((length - 8) as u32).to_le_bytes());
        let mut pos = 12usize;
        while pos + 8 <= length {
            if &wav[pos..pos + 4] == b"data" {
                wav[pos + 4..pos + 8].copy_from_slice(&((length - pos - 8) as u32).to_le_bytes());
                return Ok(wav);
            }
            let n = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into()?) as usize;
            pos += 8 + n + n % 2;
        }
        Err(Stop::Media.into())
    }
}
impl Task<'_> {
    pub(super) async fn local(
        self,
        clip: &Clip,
        p: &Passage<'_>,
        speech: &Speech<'_>,
        attempt: i64,
        w: &Settings,
        paired: bool,
    ) -> Result<Assessment> {
        let signal = if w.acoustic {
            clip.signal
        } else {
            Signal::Normal
        };
        let mut finding = clear();
        let wav = if w.transcribe || w.tones {
            let _timer = self
                .worker
                .pipeline
                .stage(self.id, self.ordinal, attempt, "wav");
            clip.wav(self).await?
        } else {
            Vec::new()
        };
        let expected: Option<String> = if w.tones {
            sqlx::query_scalar("SELECT expected_readings FROM tts_auto_jobs WHERE job_id=?")
                .bind(self.id)
                .fetch_one(&self.worker.pool)
                .await?
        } else {
            None
        };
        let rules = expected.as_deref().unwrap_or(speech.manual);
        let asr = self.call(attempt, "asr", &clip.hash);
        let tone = self.call(attempt, "tone", &clip.hash);
        let transcribe = async |claim: ledger::Claim<Transcript>, audio| -> Result<Transcript> {
            match claim {
                ledger::Claim::Done(value, _) => Ok(value),
                ledger::Claim::Stt(config) => {
                    let _timer = self
                        .worker
                        .pipeline
                        .stage(self.id, self.ordinal, attempt, "asr");
                    let result = detection::transcript(&config, audio).await.map(|text| {
                        let result =
                            Transcript::assess(speech.policy, p.passage, &text, attempt, signal);
                        if w.analyze.is_some() {
                            result.with_counts(p.passage, &text)
                        } else {
                            result
                        }
                    });
                    asr.settle(result).await
                }
                _ => Err(Stop::Revoked.into()),
            }
        };
        let recognize = async |claim: ledger::Claim<ToneReport>, audio| -> Result<ToneReport> {
            match claim {
                ledger::Claim::Done(value, _) => Ok(value),
                ledger::Claim::Send(Some(conn)) => {
                    let _timer = self
                        .worker
                        .pipeline
                        .stage(self.id, self.ordinal, attempt, "tone");
                    let result = detection::recognize(&conn, audio)
                        .await
                        .map(|phones| detection::check_tones(p.passage, &phones, rules));
                    tone.settle(result).await
                }
                _ => Err(Stop::Revoked.into()),
            }
        };
        let check_tones = w.tones && clip.ms <= 60_000;
        let (transcript, report) = if paired && w.transcribe && check_tones {
            let waiting =
                self.worker
                    .pipeline
                    .stage(self.id, self.ordinal, attempt, "detector_queue");
            #[cfg(test)]
            let _ = QUEUED.try_with(|q| q.notify_one());
            let (asr_slot, tone_slot) = DETECTORS.acquire(TRANSCRIPTION | PHONES).await.split();
            drop(waiting);
            let (a, b) = asr.paired().await?;
            // Release each detector as it settles, even if its peer fails.
            let copy = wav.clone();
            let (heard, phones) = tokio::join!(
                async {
                    let _slot = asr_slot;
                    transcribe(a, copy).await
                },
                async {
                    let _slot = tone_slot;
                    recognize(b, wav).await
                }
            );
            (heard?, phones?)
        } else {
            let mut audio = Some(wav);
            let heard = if w.transcribe {
                let _slot = DETECTORS.acquire(TRANSCRIPTION).await;
                let copy = if check_tones {
                    audio.clone()
                } else {
                    audio.take()
                };
                transcribe(asr.claim().await?, copy.ok_or(Stop::Media)?).await?
            } else {
                Transcript::Verdict(Match::Exact)
            };
            let phones = if check_tones {
                let _slot = DETECTORS.acquire(PHONES).await;
                recognize(tone.claim().await?, audio.ok_or(Stop::Media)?).await?
            } else {
                ToneReport::default()
            };
            (heard, phones)
        };
        let mut tones = None;
        let mut tone_note = false;
        if w.tones {
            tone_note = advisory(w, &report, transcript, signal);
            if !tone_note {
                finding = tone_finding(&report, rules, speech, p.passage);
                tones = Some(report);
            }
        }
        let heard = transcript.resolve(&finding);
        if w.analyze.is_some() {
            let evidence = json!({"asr":w.transcribe.then_some(heard),"difference":transcript.counts(),"tones":tones,"signal":w.acoustic.then_some(clip.metrics())});
            let evaluated = self
                .call(attempt, "analysis", &clip.hash)
                .run(|conn| async move {
                    detection::analyze(
                        &conn,
                        p.passage,
                        evidence,
                        speech.manual,
                        speech.policy.retake_layer(),
                    )
                    .await
                })
                .await;
            let verdict: Finding = match evaluated {
                Ok(v) => v,
                Err(e)
                    if matches!(
                        e.downcast_ref::<Stop>(),
                        Some(
                            Stop::Connect
                                | Stop::Offline
                                | Stop::Uncertain
                                | Stop::Model
                                | Stop::RateLimit
                        )
                    ) && self.uses_text().await? =>
                {
                    // A missing evaluator cannot certify a recording.
                    // Keep all detector evidence and use the local fallback
                    // if the final text comparison also fails.
                    if finding.fault == Fault::Clean {
                        finding.fault = Fault::Uncertain;
                        finding.confidence = Confidence::Low;
                    }
                    finding.clone()
                }
                Err(e) => return Err(e),
            };
            // A text model cannot turn an unresolved acoustic mismatch into
            // proof that an audio clip is correct.
            if (verdict.fault != Fault::Clean || finding.fault == Fault::Clean)
                && (verdict.correction.is_some() || finding.correction.is_none())
            {
                finding = verdict;
            }
        }
        let preliminary = Assessment {
            tone_note,
            heard,
            signal,
            finding,
        };
        if w.listen == Listen::Always
            || w.listen == Listen::Suspect && (attempt > 0 || !preliminary.clear())
        {
            return self
                .audible(clip, p, speech, attempt, transcript, signal)
                .await;
        }
        Ok(preliminary)
    }

    pub(super) async fn audible(
        self,
        clip: &Clip,
        p: &Passage<'_>,
        speech: &Speech<'_>,
        attempt: i64,
        heard: Transcript,
        signal: Signal,
    ) -> Result<Assessment> {
        if clip.signal == Signal::Invalid {
            return Ok(Assessment {
                tone_note: false,
                heard: Match::Unintelligible,
                signal: Signal::Invalid,
                finding: Finding {
                    fault: Fault::Noise,
                    ..clear()
                },
            });
        }
        let finding = self
            .call(attempt, "listen", &clip.hash)
            .run(|conn| async move {
                listening::listen(
                    &conn,
                    p,
                    &clip.bytes,
                    speech.manual,
                    speech.policy.retake_layer(),
                    heard.question(p.passage),
                )
                .await
            })
            .await?;
        Ok(Assessment {
            tone_note: false,
            signal,
            heard: heard.resolve(&finding),
            finding,
        })
    }
}
