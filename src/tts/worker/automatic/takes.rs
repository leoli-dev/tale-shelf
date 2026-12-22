use super::decision::{signal, Signal};
use super::*;
use crate::tts::adapters::voicestudio::{self, synthesize_packet, Narration};
use crate::tts::planner::script::{Pronunciation, Script};
use crate::{
    audio::merge::{decode_bounded, merge_parts, Cancellation, OperationBudget, Part},
    files::Stage,
};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::unix::fs::OpenOptionsExt,
};

pub(super) struct Clip {
    pub bytes: Vec<u8>,
    pub hash: String,
    pub signal: Signal,
    pub ms: i64,
    pub longest_gap_ms: u64,
    pub chars_per_second: f64,
    pub path: Option<String>,
    pub combined: Option<Stage>,
}
pub(super) fn open_recording(path: &std::path::Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > listening::MAX_BYTES as u64 || meta.len() == 0 {
        return Err(Stop::Media.into());
    }
    Ok(file)
}
impl Clip {
    async fn read(
        path: &std::path::Path,
        source: &str,
        measured: Option<(&str, i64)>,
    ) -> Result<Self> {
        let mut file = open_recording(path)?;
        let mut bytes = vec![];
        (&mut file)
            .take(listening::MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > listening::MAX_BYTES {
            return Err(Stop::Media.into());
        }
        // Original packets and retained copies have already been probed.
        // Reuse the duration only for the exact bytes previously measured.
        let hash = digest(&bytes);
        let ms = match measured {
            Some((expected, ms)) if expected == hash => ms,
            Some(_) => return Err(Stop::Changed.into()),
            None => media::measure(file.try_clone()?)
                .await
                .map_err(|_| Stop::Media)?,
        };
        if !(1..=90_000).contains(&ms) {
            return Err(Stop::Media.into());
        }
        let mut pcm = vec![];
        file.rewind()?;
        decode_bounded(file, &mut pcm, "mp3", 90 * 48000)
            .await
            .map_err(|_| Stop::Media)?;
        let mut pause = 0;
        let mut gap = 0;
        let mut started = false;
        for frame in pcm.chunks_exact(960) {
            if frame
                .chunks_exact(2)
                .any(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 250)
            {
                if started {
                    gap = gap.max(pause);
                }
                started = true;
                pause = 0;
            } else {
                pause += 20;
            }
        }
        let units = source.chars().filter(|c| c.is_alphanumeric()).count();
        Ok(Self {
            longest_gap_ms: gap,
            chars_per_second: (units * 10000) as f64 / ms.max(1) as f64 / 10.,
            signal: signal(&pcm, source),
            ms,
            hash,
            bytes,
            path: None,
            combined: None,
        })
    }
    pub fn metrics(&self) -> Value {
        json!({"duration_ms":self.ms,"characters_per_second":(self.chars_per_second*10.).round()/10.,"longest_gap_ms":self.longest_gap_ms,"suspicious":self.signal!=Signal::Normal})
    }
    pub async fn stored(
        task: Task<'_>,
        path: &str,
        source: &str,
        measured: Option<(&str, i64)>,
    ) -> Result<Self> {
        if !path.starts_with(&format!("audio/tmp-jobs/{}/", task.id)) {
            return Err(Stop::Changed.into());
        }
        let mut clip = Self::read(&task.worker.files.resolve(path)?, source, measured).await?;
        clip.path = Some(path.to_owned());
        Ok(clip)
    }
}

// Stable across a pause or lease change. Two different attempts must not
// resubmit a user-pinned seed or the same generated seed.
pub(super) fn reseed(job: &str, ordinal: i64, original: Option<i64>, attempt: i64) -> i64 {
    let h = Sha256::digest(format!("{job}/{ordinal}"));
    let anchor = i64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]])) & 0x7fff_ffff;
    let mut seed = anchor;
    for _ in 0..attempt {
        seed = (seed + 104729) & 0x7fff_ffff;
        if Some(seed) == original {
            seed = (seed + 1) & 0x7fff_ffff
        }
    }
    seed
}

// Keep the actual correction out of the persisted report.
#[derive(Clone, Copy)]
pub(super) enum Trial<'a> {
    Correct(Pronunciation, &'a str),
    WithoutSuggestions,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Method {
    CosyWithoutHints,
    #[serde(untagged)]
    Correction(Pronunciation),
}

#[derive(Default)]
pub(super) struct Retake {
    pub seed: Option<i64>,
    pub split: bool,
    pub reading_method: Option<Method>,
}
struct Packets {
    parts: Vec<(String, String)>,
    reading_method: Option<Method>,
}

fn packets(
    s: &Speech<'_>,
    p: &Passage<'_>,
    start: usize,
    end: usize,
    trial: Option<Trial<'_>>,
    split: bool,
) -> Result<Packets> {
    let original = s.script;
    let candidate = match trial {
        None => None,
        Some(Trial::WithoutSuggestions) => {
            // Re-render from the submitted dictionary. Never strip tags
            // from a string: that could remove manual or built-in rules.
            let manual = (!s.manual.is_empty()).then_some(s.manual);
            Script::build(s.source, manual)
        }
        Some(Trial::Correct(layer, rule)) => {
            // The correction has already passed dictionary and manual-rule checks.
            // Limit it to this regenerated packet only.
            corrected(s.policy, s.source, layer, rule)
        }
    };
    let script = candidate.filter(|q| {
        // A proposed rule can repeat a first-pass annotation or be
        // shadowed by a longer one. Only report a real change.
        q.packet(start, end) != original.packet(start, end)
            && !q.locked(start)
            && !q.locked(end)
            && s.policy
                .synthesis(q, start, end)
                .is_some_and(|r| s.policy.fits(&r))
    });
    let reading_method = trial.filter(|_| script.is_some()).map(|t| match t {
        Trial::WithoutSuggestions => Method::CosyWithoutHints,
        Trial::Correct(layer, _) => Method::Correction(layer),
    });
    let script = script.as_ref().unwrap_or(original);
    let packet = |a, b| -> Option<(String, String)> {
        let v = s.policy.synthesis(script, a, b)?;
        if !s.policy.fits(&v) || !chunker::readable(&v) {
            return None;
        }
        let original: String = s.source.get(s.offsets[a]..s.offsets[b])?.to_owned();
        Some((v.into_owned(), original))
    };
    if split {
        let natural = |k: usize| {
            let cut = start + k;
            if cut <= start + 3 || cut + 3 >= end || !s.policy.can_split(script, cut) {
                return false;
            }
            let left: String = p.passage.chars().take(k).collect();
            left.trim_end()
                .trim_end_matches(['”', '’', '」', '』', '》', '）', '"'])
                .ends_with([
                    '，', '。', '？', '！', '：', '；', '、', ',', '?', '!', '…', '—', ';',
                ])
        };
        if let Some(k) = planner::budget_cut_if(p.passage, natural) {
            let cut = start + k;
            if let (Some(first), Some(second)) = (packet(start, cut), packet(cut, end)) {
                return Ok(Packets {
                    parts: vec![first, second],
                    reading_method,
                });
            }
        }
    }
    Ok(Packets {
        parts: vec![packet(start, end).ok_or(Stop::Changed)?],
        reading_method,
    })
}

impl Speech<'_> {
    // A concrete length rejection is a settled request, distinct from an
    // unknown outcome. It counts against the limit even without a recording.
    async fn piece(
        &self,
        task: Task<'_>,
        kind: &'static str,
        attempt: i64,
        packet: &str,
        seed: Option<i64>,
    ) -> Result<Option<String>> {
        const LENGTH_REJECTION: &str = "qwen_length_limit";
        let voice = self.binding.map_or(self.voice, |b| b.remote.as_str());
        let model = self.policy.model.as_str();
        let mut options = self.options.clone();
        let omni = voicestudio::native("voicestudio", model);
        if omni {
            if let Some(n) = seed {
                options.insert("seed".into(), json!(n));
            }
        }
        let mode = (!omni && seed.is_some()).then_some(Narration { seed });
        // Preserve the fingerprint of an already paid Cosy take across upgrades.
        let fp = if self.policy.cosy_narration() {
            digest(serde_json::to_vec(&(packet, seed, voice, &options))?)
        } else {
            digest(serde_json::to_vec(&(model, packet, seed, voice, &options))?)
        };
        let call = task.call(attempt, kind, &fp);
        match call.claim::<String>().await? {
            ledger::Claim::Done(hash, Some(path)) => {
                let mut file = open_recording(&task.worker.files.resolve(&path)?)?;
                if !verified(&mut file, Some(&hash))? {
                    return Err(Stop::Changed.into());
                }
                Ok(Some(path))
            }
            ledger::Claim::Done(reason, None)
                if reason == "unconfirmed_synthesis"
                    || model == "qwen3-tts" && reason == LENGTH_REJECTION =>
            {
                Ok(None)
            }
            ledger::Claim::Done(_, None) => Err(Stop::Changed.into()),
            ledger::Claim::Stt(_) => Err(Stop::Revoked.into()),
            ledger::Claim::Send(_) => {
                let _retry = task
                    .worker
                    .pipeline
                    .stage(task.id, task.ordinal, attempt, "retake");
                let req = SynthRequest {
                    model_key: model,
                    voice_key: voice,
                    text: packet,
                    options: &options,
                };
                let result = match tokio::time::timeout(
                    self.timeout,
                    synthesize_packet(self.ctx, req, self.legacy, mode),
                )
                .await
                .map_err(|_| Stop::Uncertain)?
                {
                    Ok(result) => result,
                    Err(AdapterError::QwenBudget) if model == "qwen3-tts" => {
                        call.save(&LENGTH_REJECTION, None).await?;
                        return Ok(None);
                    }
                    Err(_) => return Err(Stop::Synthesis.into()),
                };
                if result.mp3.is_empty() || result.mp3.len() > listening::MAX_BYTES {
                    return Err(Stop::Media.into());
                }
                let (stage, mut file) = task.worker.files.stage_file()?;
                file.write_all(&result.mp3)?;
                file.sync_all()?;
                if media::measure(file).await.map_err(|_| Stop::Media)? > 90_000 {
                    return Err(Stop::Media.into());
                }
                call.save(&digest(&result.mp3), Some(&stage)).await
            }
        }
    }

    pub(super) async fn alternative(
        &self,
        task: Task<'_>,
        span: &Span<'_>,
        attempt: i64,
        trial: Option<Trial<'_>>,
        remaining: i64,
        require_split: bool,
    ) -> Result<Option<(Clip, Retake)>> {
        let omni = voicestudio::native("voicestudio", &self.policy.model);
        let prior = if omni {
            self.options.get("seed").and_then(Value::as_i64)
        } else {
            self.policy.seed_for(span.start, span.end)
        };
        let seed = (self.policy.narration_seed() || omni)
            .then(|| reseed(task.id, task.ordinal, prior, attempt));
        // Without a seed control, try the natural break while two sends are still
        // available. A later whole-packet resample requires just one send.
        let split_attempt = if seed.is_none() && trial.is_none() {
            1
        } else {
            2
        };
        // Preserve surrounding context when testing an alternative spelling.
        // A settled length rejection still requires a real subdivision.
        let adjust_qwen = matches!(
            trial,
            Some(Trial::Correct(
                Pronunciation::QwenRetake
                    | Pronunciation::QwenHomophone
                    | Pronunciation::QwenParticle,
                _
            ))
        );
        let Packets {
            parts,
            reading_method,
        } = packets(
            self,
            &span.p,
            span.start,
            span.end,
            trial,
            remaining >= 2 && (require_split || (!adjust_qwen && attempt == split_attempt)),
        )?;
        if require_split && parts.len() < 2 {
            return Ok(None);
        }
        let detail = Retake {
            seed,
            split: parts.len() > 1,
            reading_method,
        };
        let mut inputs = vec![];
        for (i, (packet, text)) in parts.iter().enumerate() {
            let kind = if i == 0 { "synthesis" } else { "second" };
            let Some(path) = self.piece(task, kind, attempt, packet, seed).await? else {
                return Ok(None);
            };
            if parts.len() == 1 {
                return Ok(Some((
                    Clip::stored(task, &path, span.p.passage, None).await?,
                    detail,
                )));
            }
            inputs.push(Part::Narration(
                open_recording(&task.worker.files.resolve(&path)?)?,
                text.to_string(),
            ));
        }
        let (stage, file) = task.worker.files.stage_file()?;
        let mut out = tokio::fs::File::from_std(file);
        let bounds =
            OperationBudget::from_plan(2, 2 * listening::MAX_BYTES as u64, 2 * 90 * 48000)?;
        merge_parts(inputs, &mut out, bounds, Cancellation::new())
            .await
            .map_err(|_| Stop::Media)?;
        out.sync_all().await?;
        drop(out);
        let mut combined = Clip::read(&stage.path, span.p.passage, None).await?;
        combined.combined = Some(stage);
        Ok(Some((combined, detail)))
    }
}

fn corrected(
    policy: &planner::Policy,
    source: &str,
    layer: Pronunciation,
    rule: &str,
) -> Option<Script> {
    let word = rule.split_whitespace().next()?;
    let raw = policy.cosy_readings.as_deref().unwrap_or("");
    let mut rules = raw
        .lines()
        .filter(|l| l.split_whitespace().next() != Some(word))
        .collect::<Vec<_>>();
    rules.push(rule);
    let updates = rules.join("\n");
    match layer {
        Pronunciation::Cosy => {
            let mut adjusted = policy.clone();
            adjusted.cosy_readings = Some(updates);
            adjusted.script(source)
        }
        Pronunciation::QwenRetake | Pronunciation::QwenHomophone | Pronunciation::QwenParticle => {
            Script::render(source, Some(layer), Some(&updates))
        }
    }
}
pub(in crate::tts) fn valid_manual(
    policy: &planner::Policy,
    source: &str,
    start: usize,
    end: usize,
    rule: &str,
) -> bool {
    let Some(layer) = policy.retake_layer() else {
        return false;
    };
    let Some(word) = rule.split_whitespace().next() else {
        return false;
    };
    if !crate::tts::planner::script::valid(rule)
        || rule.lines().count() != 1
        || start >= end
        || end > source.chars().count()
    {
        return false;
    }
    let passage: String = source.chars().skip(start).take(end - start).collect();
    if passage.matches(word).count() != 1 {
        return false;
    }
    let Some(original) = policy.script(source) else {
        return false;
    };
    corrected(policy, source, layer.preferred(rule), rule).is_some_and(|q| {
        q.packet(start, end) != original.packet(start, end)
            && !q.locked(start)
            && !q.locked(end)
            && policy
                .synthesis(&q, start, end)
                .is_some_and(|r| policy.fits(&r) && chunker::readable(&r))
    })
}
