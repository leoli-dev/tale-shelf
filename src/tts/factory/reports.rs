use super::{
    input::{Break, Reading, Source},
    task::Manifest,
    Error, Model, Section, Summary, Task,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

json_object!(Chunk, serialize);
json_object!(Timeline);
json_object!(Quality);
json_object!(Detail);
json_object!(Warning);
json_object!(Restored);
json_object!(Round);
json_object!(Unit);

#[derive(Deserialize, Serialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Chunk {
    start_char: usize,
    end_char: usize,
    start_ms: u64,
    end_ms: u64,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Timeline {
    version: u8,
    task_id: String,
    revision_id: String,
    request_sha256: String,
    text_sha256: String,
    audio_sha256: String,
    granularity: String,
    offset_unit: String,
    time_unit: String,
    sample_rate: u32,
    samples: u64,
    duration_ms: u64,
    chunks: Vec<Chunk>,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Quality {
    version: u8,
    task_id: String,
    revision_id: String,
    request_sha256: String,
    text_sha256: String,
    audio_sha256: String,
    policy: String,
    verdict: String,
    summary: Summary,
    model: Model,
    speed: f64,
    asr: String,
    phones: String,
    scope: String,
    segments: u64,
    attempts: u64,
    retakes: u64,
    #[serde(default)]
    earlier_rounds: Vec<Round>,
    #[serde(default)]
    reused: u64,
    explicit_marks: u64,
    unaligned_unmarked: u64,
    speech_samples: u64,
    details: Vec<Detail>,
    units: Option<Vec<Unit>>,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Detail {
    chunk: usize,
    attempt: u8,
    aligned: bool,
    marks: u32,
    #[serde(default)]
    alternate: bool,
    #[serde(default)]
    from_prior: bool,
    homophones: u32,
    #[serde(default)]
    particles: u32,
    pause_ms: u32,
    warning: Option<Warning>,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Warning {
    start_char: usize,
    end_char: usize,
    start_ms: u64,
    end_ms: u64,
    reasons: Vec<WarningReason>,
    chars: u64,
    repair_round: usize,
    restored: Option<Restored>,
}

#[derive(Clone, Debug)]
pub(crate) struct WarningInfo {
    pub chunk: usize,
    pub attempt: u8,
    pub aligned: bool,
    pub marks: u32,
    pub start_char: usize,
    pub end_char: usize,
    pub start_utf16: u64,
    pub end_utf16: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub chars: u64,
    pub reasons: Vec<String>,
    pub repair_round: usize,
    pub restored: Option<(u64, u64)>,
}

// The raw document retains the reasons. Only keep the evidence needed by
// the verifier, so a long list of short strings cannot amplify allocations.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct WarningReason {
    tone_unaligned: bool,
    key: String,
}

impl TryFrom<String> for WarningReason {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() || value == "no_audio" {
            return Err("invalid warning");
        }
        let key = match value.as_str() {
            "transcript" => "transcript",
            "length" => "length",
            "tone_unaligned" => "tone_unaligned",
            "tone_mismatch" => "tone_mismatch",
            "pace" => "pace",
            "signal" => "signal",
            "active_edge" => "active_edge",
            _ => "other",
        };
        Ok(Self {
            tone_unaligned: value == "tone_unaligned",
            key: key.to_owned(),
        })
    }
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Restored {
    segments: u64,
    reused: u64,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Round {
    segments: u64,
    approved: u64,
    attempts: u64,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct Unit {
    segments: u64,
    attempts: u64,
    #[serde(default)]
    earlier_rounds: Vec<Round>,
    #[serde(default)]
    reused: u64,
}

fn require(ok: bool) -> Result<(), Error> {
    ok.then_some(()).ok_or(Error::Integrity)
}

impl Unit {
    fn check(&self, details: &[Detail]) -> Result<(), Error> {
        require(
            self.segments > 0
                && self.segments == details.len() as u64
                && self.earlier_rounds.len() <= 2
                && self.reused == details.iter().filter(|d| d.from_prior).count() as u64,
        )?;
        let (mut rendered, mut carried) = (self.segments, self.reused);
        for warning in details.iter().filter_map(|d| d.warning.as_ref()) {
            require(warning.repair_round <= self.earlier_rounds.len())?;
            if let Some(r) = &warning.restored {
                // A complete earlier recording replaced missing children.
                require(
                    warning.repair_round < self.earlier_rounds.len()
                        && (2..=warning.chars).contains(&r.segments)
                        && r.reused < r.segments,
                )?;
                rendered = rendered
                    .checked_add(r.segments - 1)
                    .ok_or(Error::Integrity)?;
                carried = carried.checked_add(r.reused).ok_or(Error::Integrity)?;
            }
        }
        let (mut approved, mut segments, mut active) = (0, 0, self.attempts);
        for r in &self.earlier_rounds {
            require(
                approved <= r.approved
                    && r.approved < r.segments
                    && segments <= r.segments
                    && r.segments <= rendered
                    && r.segments <= r.attempts
                    && r.attempts <= r.segments.checked_mul(5).ok_or(Error::Integrity)?,
            )?;
            active = active
                .checked_sub(r.attempts - r.approved)
                .ok_or(Error::Integrity)?;
            approved = r.approved;
            segments = r.segments;
        }
        require(
            (self.earlier_rounds.is_empty() || carried == approved)
                && rendered <= active
                && active <= rendered.checked_mul(5).ok_or(Error::Integrity)?
                && details.iter().map(|d| u64::from(d.attempt)).sum::<u64>() <= active,
        )
    }
}

impl Quality {
    fn batches(&mut self) -> Result<(), Error> {
        let Some(units) = &self.units else {
            return Unit {
                segments: self.segments,
                attempts: self.attempts,
                reused: self.reused,
                earlier_rounds: std::mem::take(&mut self.earlier_rounds),
            }
            .check(&self.details);
        };
        require(units.len() >= 2 && self.earlier_rounds.is_empty())?;
        let (mut attempts, mut reused) = (self.attempts, self.reused);
        let mut rest = self.details.as_slice();
        for unit in units {
            let n = usize::try_from(unit.segments).map_err(|_| Error::Integrity)?;
            let (batch, remaining) = rest.split_at_checked(n).ok_or(Error::Integrity)?;
            unit.check(batch)?;
            attempts = attempts
                .checked_sub(unit.attempts)
                .ok_or(Error::Integrity)?;
            reused = reused.checked_sub(unit.reused).ok_or(Error::Integrity)?;
            rest = remaining;
        }
        require(rest.is_empty() && attempts == 0 && reused == 0)
    }

    fn coverage(
        &self,
        input: &VerifyInput,
        timeline: &Timeline,
        warnings: &mut Vec<WarningInfo>,
    ) -> Result<(), Error> {
        let mut source = input.source();
        let mut details = self.details.iter();
        // A repair can insert a cut only inside its own batch. Its last
        // piece inherits the original pause, even after multiple rounds.
        let mut repair_cuts = self.units.iter().flatten().flat_map(|unit| {
            (1..=unit.segments).map(|n| n < unit.segments && !unit.earlier_rounds.is_empty())
        });
        let mut ms = 0;
        let mut utf16 = 0u64;
        // Chunks cover the section in order. Walk the text once instead of
        // rescanning from the start for every chunk, including zero-duration
        // whitespace-only chunks that still contribute UTF-16 code units.
        let mut chars = input.text.chars();
        let mut consumed = 0usize;
        let (mut total, mut failed, mut warned) = (0, 0, 0);
        let (mut pauses, mut marks, mut unaligned) = (0u64, 0u64, 0u64);
        for (i, c) in timeline.chunks.iter().enumerate() {
            require(
                c.start_char == source.end
                    && c.start_char == consumed
                    && c.end_char > source.end
                    && c.end_char <= input.chars
                    && c.start_ms == ms
                    && c.end_ms >= ms,
            )?;
            ms = c.end_ms;
            let mut chunk_utf16 = 0u64;
            for _ in c.start_char..c.end_char {
                let ch = chars.next().ok_or(Error::Integrity)?;
                chunk_utf16 = chunk_utf16
                    .checked_add(ch.len_utf16() as u64)
                    .ok_or(Error::Integrity)?;
            }
            consumed = c.end_char;
            let start_utf16 = utf16;
            utf16 = utf16.checked_add(chunk_utf16).ok_or(Error::Integrity)?;
            let end_utf16 = utf16;
            if c.end_ms == c.start_ms {
                while source.end < c.end_char {
                    let span = source.take_until(c.end_char).ok_or(Error::Integrity)?;
                    require(!span.speech() && span.pause.is_none())?;
                }
                continue;
            }
            let span = source.take_until(c.end_char).ok_or(Error::Integrity)?;
            let d = details.next().ok_or(Error::Integrity)?;
            let can_repair = repair_cuts
                .next()
                .unwrap_or(!self.earlier_rounds.is_empty() && details.len() > 0);
            let chars = span.letters.max(1);
            require(
                source.end == c.end_char
                    && span.speech()
                    && d.marks == span.marks
                    && (!span.non_han || !d.aligned)
                    && span.matches_pause(d.pause_ms, can_repair)
                    && d.chunk == i
                    && (1..=5).contains(&d.attempt)
                    && u64::from(d.pause_ms) < c.end_ms - c.start_ms
                    && (!d.alternate || d.marks > 0)
                    && (d.particles == 0 || d.aligned && d.particles <= d.homophones)
                    && (d.marks == 0
                        || d.aligned
                        || d.warning
                            .as_ref()
                            .is_some_and(|w| w.reasons.iter().any(|r| r.tone_unaligned))),
            )?;
            // All accumulators are bounded by the number of source code points
            // (at most 16 Mi) times a u32 per detail.
            total += chars;
            pauses += u64::from(d.pause_ms);
            marks += u64::from(d.marks);
            unaligned += u64::from(!d.aligned && d.marks == 0);
            if let Some(w) = &d.warning {
                require(
                    !d.from_prior
                        && w.chars == chars
                        && w.restored
                            .as_ref()
                            .is_none_or(|r| r.segments <= span.tokens)
                        && !w.reasons.is_empty()
                        && (w.start_char, w.end_char, w.start_ms, w.end_ms)
                            == (c.start_char, c.end_char, c.start_ms, c.end_ms),
                )?;
                warned += 1;
                failed += chars;
                warnings.push(WarningInfo {
                    chunk: i,
                    attempt: d.attempt,
                    aligned: d.aligned,
                    marks: d.marks,
                    start_char: c.start_char,
                    end_char: c.end_char,
                    start_utf16,
                    end_utf16,
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                    chars: w.chars,
                    reasons: w.reasons.iter().map(|r| r.key.clone()).collect(),
                    repair_round: w.repair_round,
                    restored: w.restored.as_ref().map(|r| (r.segments, r.reused)),
                });
            }
        }
        require(
            source.end == input.chars
                && consumed == input.chars
                && chars.next().is_none()
                && ms == timeline.duration_ms
                && details.next().is_none()
                && self.speech_samples > 0
                && self.speech_samples.checked_add(24 * pauses) == Some(timeline.samples)
                && self.explicit_marks == marks
                && self.unaligned_unmarked == unaligned
                && self.summary.total_chars == total
                && self.summary.failed_chars == failed
                && self.summary.failed_segments == warned
                && self.verdict
                    == if warned == 0 {
                        "passed"
                    } else {
                        "passed_with_warnings"
                    },
        )
    }
}

pub(super) struct Checked {
    pub map: String,
    pub samples: u64,
    pub summary: Summary,
    pub verdict: String,
    pub warnings: Vec<WarningInfo>,
}

pub(super) struct VerifyInput {
    text: String,
    chars: usize,
    revision_id: String,
    model: Model,
    speed: f64,
    max_failed_char_percent: Option<f64>,
    readings: Vec<Reading>,
    breaks: Vec<Break>,
    task_id: String,
    request_sha256: String,
    progress_total: u64,
    progress_attempts: u64,
    duration_ms: u64,
    quality: Summary,
    audio_sha256: String,
}

impl VerifyInput {
    pub(super) fn new(section: &Section, task: &Task, manifest: &Manifest) -> Self {
        let progress = task.progress();
        Self {
            text: section.text.clone(),
            chars: section.chars,
            revision_id: section.config.revision_id.clone(),
            model: section.config.model,
            speed: section.config.speed,
            max_failed_char_percent: section.config.max_failed_char_percent,
            readings: section.config.readings.clone(),
            breaks: section.config.breaks.clone(),
            task_id: task.id.to_string(),
            request_sha256: task.request_sha256().to_owned(),
            progress_total: progress.total,
            progress_attempts: progress.attempts,
            duration_ms: manifest.duration_ms,
            quality: manifest.quality.clone(),
            audio_sha256: manifest.parts.audio.sha256.clone(),
        }
    }

    fn source(&self) -> Source<'_> {
        Source::new(&self.text, &self.readings, &self.breaks)
    }

    pub(super) fn verify(self, timeline: &str, quality: &str) -> Result<Checked, Error> {
        verify_input(self, timeline, quality)
    }
}

#[cfg(test)]
pub(super) fn verify(
    section: &Section,
    task: &Task,
    manifest: &Manifest,
    timeline: &str,
    quality: &str,
) -> Result<Checked, Error> {
    VerifyInput::new(section, task, manifest).verify(timeline, quality)
}

fn verify_input(section: VerifyInput, timeline: &str, quality: &str) -> Result<Checked, Error> {
    let tl: Timeline = serde_json::from_str(timeline).map_err(|_| Error::Protocol)?;
    let mut qa: Quality = serde_json::from_str(quality).map_err(|_| Error::Protocol)?;
    let verdict = qa.verdict.clone();
    let text_hash = format!("{:x}", Sha256::digest(section.text.as_bytes()));
    for (version, tid, revision, request, text, audio) in [
        (
            tl.version,
            &tl.task_id,
            &tl.revision_id,
            &tl.request_sha256,
            &tl.text_sha256,
            &tl.audio_sha256,
        ),
        (
            qa.version,
            &qa.task_id,
            &qa.revision_id,
            &qa.request_sha256,
            &qa.text_sha256,
            &qa.audio_sha256,
        ),
    ] {
        require(
            version == 1
                && tid == &section.task_id
                && revision == &section.revision_id
                && request == &section.request_sha256
                && text == &text_hash
                && audio == &section.audio_sha256,
        )?;
    }
    require(
        tl.granularity == "chunk"
            && tl.offset_unit == "unicode_codepoint"
            && tl.time_unit == "millisecond"
            && tl.sample_rate == 24000
            && tl.samples / 24 == tl.duration_ms
            && tl.duration_ms == section.duration_ms,
    )?;
    require(
        qa.policy == "section-zh-v4"
            && qa.asr == "SenseVoice"
            && qa.phones == "HanziFlow"
            && qa.scope == "post_speed_pcm"
            && qa.model == section.model
            && qa.speed == section.speed
            && qa.summary == section.quality
            && section
                .max_failed_char_percent
                .is_none_or(|v| v == qa.summary.max_failed_char_percent)
            && qa.segments == qa.details.len() as u64
            && qa.segments == section.progress_total
            && qa.attempts == section.progress_attempts
            && qa.segments.checked_add(qa.retakes) == Some(qa.attempts),
    )?;
    let mut warnings = Vec::new();
    qa.coverage(&section, &tl, &mut warnings)?;
    qa.batches()?;
    let map = serde_json::to_string(&tl.chunks).map_err(|_| Error::Protocol)?;
    Ok(Checked {
        map,
        samples: tl.samples,
        summary: qa.summary,
        verdict,
        warnings,
    })
}
