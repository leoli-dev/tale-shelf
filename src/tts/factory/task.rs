use super::{response::MAX_ISSUES, uuid4, Error, Section};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;
use std::time::Duration;
use uuid::Uuid;

json_object!(Progress);
json_object!(Summary, serialize);
json_object!(Issue);
json_object!(Failure);
json_object!(Part);
json_object!(Parts);
json_object!(Manifest);
json_object!(WireTask);

/// 首次收到确认响应后，每次操作都携带已保存的摘要。若首次提交中断，可用 `None` 查询以恢复。
#[derive(Clone, Copy)]
pub struct Expected<'a> {
    pub id: Uuid,
    pub request_sha256: Option<&'a str>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(field_identifier, rename_all = "snake_case")]
pub enum Phase {
    Queued,
    WaitingGpu,
    Recovering,
    Loading,
    SynthesisQa,
    Repairing,
    Encoding,
    Ready,
    Failed,
}

impl Phase {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::WaitingGpu => "waiting_gpu",
            Self::Recovering => "recovering",
            Self::Loading => "loading",
            Self::SynthesisQa => "synthesis_qa",
            Self::Repairing => "repairing",
            Self::Encoding => "encoding",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Progress {
    pub percent: u8,
    pub approved: u64,
    pub total: u64,
    pub attempts: u64,
}

#[derive(Clone, Deserialize, serde::Serialize, Debug, PartialEq)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Summary {
    pub total_chars: u64,
    pub failed_chars: u64,
    pub failed_segments: u64,
    pub failed_char_percent: f64,
    pub max_failed_char_percent: f64,
}

impl Summary {
    fn valid(&self, section: &Section) -> bool {
        self.total_chars > 0
            && self.total_chars <= section.chars as u64
            && self.failed_chars <= self.total_chars
            && self.failed_segments <= self.failed_chars
            && (self.failed_chars == 0) == (self.failed_segments == 0)
            && self.failed_char_percent
                == (100 * self.failed_chars) as f64 / self.total_chars as f64
            && (0.0..=100.0).contains(&self.max_failed_char_percent)
            && section
                .config
                .max_failed_char_percent
                .is_none_or(|v| v == self.max_failed_char_percent)
    }

    // The server compares raw counts against Decimal(str(limit)), not the
    // displayed percentage or a rounded binary product. With <=16 Mi source
    // characters, any nonzero failure exceeds limits below 1e-6. Otherwise
    // the shortest decimal has <=23 fractional places, safe in u128.
    fn exceeded(&self) -> bool {
        let limit = self.max_failed_char_percent;
        if limit < 1e-6 {
            return self.failed_chars != 0;
        }
        // Use the same shortest, ties-to-even decimal as the JSON request
        // and Python str(float). Rust Display can round a midpoint upward.
        let decimal = serde_json::to_string(&limit).expect("finite percentage");
        let (digits, exponent) = decimal
            .split_once(['e', 'E'])
            .map_or((decimal.as_str(), 0), |(digits, exp)| {
                (digits, exp.parse::<i32>().expect("serialized f64 exponent"))
            });
        let power = exponent - digits.split_once('.').map_or(0, |(_, s)| s.len() as i32);
        let mantissa = digits
            .bytes()
            .filter(u8::is_ascii_digit)
            .fold(0u128, |v, c| v * 10 + u128::from(c - b'0'));
        let scale = 10u128.pow(power.unsigned_abs());
        let failed = u128::from(self.failed_chars) * 100;
        let allowed = mantissa * u128::from(self.total_chars);
        if power < 0 {
            failed * scale > allowed
        } else {
            failed > allowed * scale
        }
    }
}

#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(field_identifier, rename_all = "snake_case")]
pub enum Reason {
    Signal,
    Pace,
    Length,
    Transcript,
    ToneUnaligned,
    ToneMismatch,
    ActiveEdge,
    NoAudio,
    #[serde(other)]
    Other,
}

impl Reason {
    fn key(&self) -> &'static str {
        match self {
            Self::Signal => "signal",
            Self::Pace => "pace",
            Self::Length => "length",
            Self::Transcript => "transcript",
            Self::ToneUnaligned => "tone_unaligned",
            Self::ToneMismatch => "tone_mismatch",
            Self::ActiveEdge => "active_edge",
            Self::NoAudio => "no_audio",
            Self::Other => "other",
        }
    }
}

// Do not trust a sequence length hint or allocate an unbounded Vec even
// from a compact, syntactically valid array.
fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    struct List<T, const N: usize>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> serde::de::Visitor<'de> for List<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {N} entries")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                if items.len() == N {
                    return Err(serde::de::Error::invalid_length(N + 1, &self));
                }
                items.push(item);
            }
            Ok(items)
        }
    }
    d.deserialize_seq(List::<T, N>(std::marker::PhantomData))
}

#[derive(Deserialize, Debug)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Issue {
    pub start_char: usize,
    pub end_char: usize,
    #[serde(deserialize_with = "bounded::<_,Reason,16>")]
    pub reasons: Vec<Reason>,
}

#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(field_identifier, rename_all = "snake_case")]
pub enum FailureCode {
    QualityBlocked,
    AudioUnavailable,
    StorageLow,
    EngineError,
    EngineChanged,
    BreezeContextTooLong,
    ProcessingError,
    #[serde(other)]
    Other,
}

impl FailureCode {
    fn key(&self) -> &'static str {
        match self {
            Self::QualityBlocked => "quality_blocked",
            Self::AudioUnavailable => "audio_unavailable",
            Self::StorageLow => "storage_low",
            Self::EngineError => "engine_error",
            Self::EngineChanged => "engine_changed",
            Self::BreezeContextTooLong => "breeze_context_too_long",
            Self::ProcessingError => "processing_error",
            Self::Other => "other",
        }
    }
}

#[derive(Deserialize, Debug)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Failure {
    pub code: FailureCode,
    pub quality: Option<Summary>,
    #[serde(deserialize_with = "bounded::<_,Issue,MAX_ISSUES>")]
    pub issues: Vec<Issue>,
    pub reuse_until_ms: Option<i64>,
    /// 语音工厂 0.6 的引擎和处理错误可能附有诊断对象。允许解析大小受限的对象，
    /// 以识别终态失败。听书架不会持久化或展示该对象。
    #[serde(default)]
    pub diagnostic: Option<serde_json::Value>,
}

#[derive(Default)]
struct Approved {
    letters: u64,
    symbols: u64,
    letter_tokens: u64,
    letter_spans: u64,
    symbol_only_spans: u64,
    // Length -> frequency. Distinct lengths sum to at most the number of
    // symbols, so even a long alternating input needs only O(sqrt(n)) keys.
    gaps: BTreeMap<u64, u64>,
}

impl Approved {
    fn possible(self, chars: u64, segments: u64) -> bool {
        // Each letter counts once regardless of grouping. Every extra
        // character must be a segment consisting entirely of symbols.
        let Some(symbol_segments) = chars.checked_sub(self.letters) else {
            return false;
        };
        let Some(letter_segments) = segments.checked_sub(symbol_segments) else {
            return false;
        };
        if symbol_segments < self.symbol_only_spans
            || !(self.letter_spans..=self.letter_tokens).contains(&letter_segments)
        {
            return false;
        }
        // Edge symbols are always available. Each extra letter segment can
        // separate one pair of consecutive letter tokens, freeing the symbols
        // between them. Choose the longest runs first. Any smaller count down
        // to the minimum is possible by merging symbols together or into a
        // neighboring letter segment without changing the letter cuts.
        let mut cuts = letter_segments - self.letter_spans;
        let mut available = self.symbols;
        for (length, count) in self.gaps.into_iter().rev() {
            let used = cuts.min(count);
            cuts -= used;
            available -= length * (count - used);
        }
        symbol_segments <= available
    }
}

impl Failure {
    /// 仅保存计数和少量预览，不保存服务端任意文本。
    pub(crate) fn preview(&self) -> String {
        use serde_json::json;
        // `valid` accepts ranges in any wire order; the persisted preview is
        // promised to contain only the first eight sorted ranges.
        let mut sorted: Vec<_> = self.issues.iter().collect();
        sorted.sort_unstable_by_key(|i| (i.start_char, i.end_char));
        let issues: Vec<_> = sorted
            .into_iter()
            .take(8)
            .map(|i| {
                json!({
                    "start_char":i.start_char, "end_char":i.end_char,
                    "reasons":i.reasons.iter().map(Reason::key).collect::<Vec<_>>()
                })
            })
            .collect();
        json!({"code":self.code.key(),"quality":self.quality,"issue_count":self.issues.len(),"issues":issues}).to_string()
    }

    fn valid(&self, section: &Section, progress: Progress) -> bool {
        if self
            .diagnostic
            .as_ref()
            .is_some_and(|diagnostic| !diagnostic.is_object())
            || self.reuse_until_ms.is_some_and(|t| t <= 0)
            || self.issues.iter().any(|i| {
                i.start_char >= i.end_char || i.end_char > section.chars || i.reasons.is_empty()
            })
        {
            return false;
        }
        let mut issues: Vec<_> = self.issues.iter().collect();
        issues.sort_unstable_by_key(|i| i.start_char);
        if issues
            .windows(2)
            .any(|pair| pair[0].end_char > pair[1].start_char)
        {
            return false;
        }
        let Some(q) = &self.quality else {
            // With no picks the scheduler can stop mid-batch, before settle
            // or decide. Earlier issues need not include a no_audio reason.
            return self.reuse_until_ms.is_none()
                && match self.code {
                    FailureCode::QualityBlocked => false,
                    FailureCode::AudioUnavailable => {
                        issues.is_empty() || Self::ranges_match(section, &issues, None)
                    }
                    _ => self.issues.is_empty(),
                };
        };
        if !q.valid(section)
            || q.failed_segments != self.issues.len() as u64
            || progress.total - progress.approved != q.failed_segments
            || progress.attempts < progress.total
            || u64::from(progress.percent) < 95 * progress.approved / progress.total
            || progress.percent > 98
            || (progress.approved == 0 && self.reuse_until_ms.is_some())
        {
            return false;
        }
        let missing = self
            .issues
            .iter()
            .any(|i| i.reasons.contains(&Reason::NoAudio));
        let decided = match self.code {
            FailureCode::AudioUnavailable => missing,
            FailureCode::QualityBlocked => !missing && q.exceeded(),
            _ => false,
        };
        decided
            && Self::ranges_match(
                section,
                &issues,
                Some((q, progress.approved, progress.attempts)),
            )
    }

    fn ranges_match(
        section: &Section,
        issues: &[&Issue],
        settled: Option<(&Summary, u64, u64)>,
    ) -> bool {
        let mut source = section.source();
        let mut approved = Approved::default();
        let mut failed = 0;
        let mut tokens = 0u64;
        // Breaks and failed ranges delimit independent approved spans.
        for issue in issues.iter().map(Some).chain([None]) {
            let start = issue.map_or(section.chars, |i| i.start_char);
            while source.end < start {
                let Some(span) = source.take_with_gaps(start, |length| {
                    *approved.gaps.entry(length).or_default() += 1;
                }) else {
                    return false;
                };
                let Some(total) = tokens.checked_add(span.tokens) else {
                    return false;
                };
                tokens = total;
                if span.letters > 0 {
                    approved.letter_spans += 1;
                } else if span.speech() {
                    approved.symbol_only_spans += 1;
                }
                approved.letters += span.letters;
                approved.symbols += span.symbols;
                approved.letter_tokens += span.tokens - span.symbols;
            }
            if let Some(i) = issue {
                let Some(span) = source.take_until(i.end_char) else {
                    return false;
                };
                if source.end != i.end_char || !span.speech() {
                    return false;
                }
                let Some(total) = tokens.checked_add(span.tokens) else {
                    return false;
                };
                tokens = total;
                failed += span.letters.max(1);
            }
        }
        let Some((q, segments, attempts)) = settled else {
            return true;
        };
        // Three rounds of at most five candidates bound each independent
        // spoken token: a reading or automatic chapter number is indivisible
        // and counts once. Restoring an earlier parent can merge segments, so
        // use the whole-section token count rather than the final partition.
        let Some(max_attempts) = tokens.checked_mul(3 * 5) else {
            return false;
        };
        attempts <= max_attempts
            && failed == q.failed_chars
            && approved.possible(q.total_chars - q.failed_chars, segments)
    }
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub(super) struct Part {
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub(super) struct Parts {
    pub audio: Part,
    pub timeline: Part,
    pub quality: Part,
}

impl Parts {
    /// 此处只校验结构。服务合规完成的成品也可能超出本站接收上限。本地独立判断容量，
    /// 不能因此否定远端终态。
    fn checked_total(&self) -> Result<u64, Error> {
        let mut total = 0u64;
        for part in [&self.audio, &self.timeline, &self.quality] {
            total = total.checked_add(part.bytes).ok_or(Error::Protocol)?;
            if !hash(&part.sha256) || part.bytes == 0 {
                return Err(Error::Protocol);
            }
        }
        Ok(total)
    }

    /// 暂存卷的峰值空间。发布方创建并校验私有副本时，已下载的 MP3 仍占用磁盘。
    /// 两份 JSON 分别受接收上限约束。禁止按远端声明的大小直接分配内存。
    pub fn required_space(&self) -> Result<u64, Error> {
        let total = self.checked_total()?;
        let peak = total.checked_add(self.audio.bytes).ok_or(Error::Protocol)?;
        if self.exceeds_local_limit() {
            return Err(Error::TooLarge);
        }
        Ok(peak)
    }

    fn exceeds_local_limit(&self) -> bool {
        self.audio.bytes > 32 << 30
            || self.timeline.bytes > 32 << 20
            || self.quality.bytes > 64 << 20
    }
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub(super) struct Manifest {
    pub quality: Summary,
    pub duration_ms: u64,
    pub parts: Parts,
}

#[derive(Deserialize, PartialEq)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Status {
    Queued,
    Running,
    Succeeded,
    Failed,
}

// Required keys whose values may be JSON null.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

#[derive(Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub(super) struct WireTask {
    task_id: String,
    request_sha256: String,
    status: Status,
    phase: Phase,
    progress: Progress,
    #[serde(deserialize_with = "nullable")]
    error: Option<Failure>,
    #[serde(deserialize_with = "nullable")]
    resource_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    result: Option<Manifest>,
}

impl WireTask {
    // Neither half of a malformed identity proves ownership or conflict.
    // Use the same decision for uploads, polls and the deletion outbox.
    pub(super) fn conflicts(&self, expected: Expected<'_>) -> Result<bool, Error> {
        let task = uuid4(&self.task_id).ok_or(Error::Protocol)?;
        if !hash(&self.request_sha256) || expected.request_sha256.is_some_and(|h| !hash(h)) {
            return Err(Error::Protocol);
        }
        Ok(task != expected.id
            || expected
                .request_sha256
                .is_some_and(|h| h != self.request_sha256))
    }

    pub(super) fn deletion(&self, id: Uuid, expected: &str) -> Result<super::DeleteCheck, Error> {
        use super::DeleteCheck;
        if self.conflicts(Expected {
            id,
            request_sha256: Some(expected),
        })? {
            return Ok(DeleteCheck::Conflict);
        }
        if self.progress.total == 0
            || self.progress.approved > self.progress.total
            || (self.status != Status::Succeeded && self.progress.percent >= 100)
        {
            return Err(Error::Protocol);
        }
        match (
            &self.status,
            self.phase,
            &self.error,
            &self.resource_id,
            &self.result,
        ) {
            (Status::Succeeded, Phase::Ready, None, Some(resource), Some(manifest))
                if uuid4(resource).is_some()
                    && self.progress.percent == 100
                    && self.progress.attempts >= self.progress.total
                    && self.progress.total - self.progress.approved
                        == manifest.quality.failed_segments
                    && (1..=9_007_199_254_740_991).contains(&manifest.duration_ms) =>
            {
                manifest.parts.checked_total()?;
                Ok(DeleteCheck::Terminal)
            }
            (Status::Failed, Phase::Failed, Some(_), None, None) => Ok(DeleteCheck::Terminal),
            (
                Status::Queued,
                Phase::Queued | Phase::WaitingGpu | Phase::Recovering,
                None,
                None,
                None,
            )
            | (
                Status::Running,
                Phase::Loading | Phase::SynthesisQa | Phase::Repairing | Phase::Encoding,
                None,
                None,
                None,
            ) => Ok(DeleteCheck::NeedsFence),
            _ => Err(Error::Protocol),
        }
    }
}

pub enum State {
    Queued,
    Running,
    Failed(Failure),
    Succeeded(Box<Success>),
}

pub struct Success {
    pub(super) resource: Uuid,
    pub(super) manifest: Manifest,
}

impl Success {
    pub fn resource_id(&self) -> Uuid {
        self.resource
    }
    pub fn duration_ms(&self) -> u64 {
        self.manifest.duration_ms
    }
    pub fn summary(&self) -> &Summary {
        &self.manifest.quality
    }
    pub fn audio_sha256(&self) -> &str {
        &self.manifest.parts.audio.sha256
    }
    /// 已校验的结果超出本站接收上限时返回真。远端资源仍有效，`receive` 在下载前拒绝。
    /// 应报告为本地容量问题。
    pub fn exceeds_local_limit(&self) -> bool {
        self.manifest.parts.exceeds_local_limit()
    }
}

pub struct Task {
    pub(super) id: Uuid,
    pub(super) request_sha256: String,
    pub(super) progress: Progress,
    pub(super) state: State,
    pub phase: Phase,
    pub retry_after: Duration,
    /// 只有 POST 返回 202 时为真。重复提交和所有查询均返回 200。
    pub newly_accepted: bool,
}

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Task {
    pub fn request_sha256(&self) -> &str {
        &self.request_sha256
    }
    pub fn state(&self) -> &State {
        &self.state
    }
    pub fn progress(&self) -> Progress {
        self.progress
    }

    #[cfg(test)]
    pub(super) fn parse(
        bytes: &[u8],
        expected: Expected<'_>,
        section: &Section,
        retry_after: Duration,
        newly_accepted: bool,
    ) -> Result<Self, Error> {
        let t: WireTask = serde_json::from_slice(bytes).map_err(|_| Error::Protocol)?;
        Self::validate(t, expected, section, retry_after, newly_accepted)
    }

    pub(super) fn validate(
        t: WireTask,
        expected: Expected<'_>,
        section: &Section,
        retry_after: Duration,
        newly_accepted: bool,
    ) -> Result<Self, Error> {
        let p = t.progress;
        let phase = t.phase;
        if t.conflicts(expected)?
            || p.total == 0
            || p.total > section.chars as u64
            // Restoring an earlier parent can reduce the final total. Bound
            // three rounds of five candidates by the original code points.
            || p.attempts > 3 * 5 * section.chars as u64
            || p.approved > p.total
            || (t.status != Status::Succeeded && p.percent >= 100)
            || (newly_accepted && phase != Phase::Queued)
        {
            return Err(Error::Protocol);
        }
        let state = match (t.status, phase, t.error, t.resource_id, t.result) {
            (
                Status::Queued,
                Phase::Queued | Phase::WaitingGpu | Phase::Recovering,
                None,
                None,
                None,
            ) => State::Queued,
            (
                Status::Running,
                Phase::Loading | Phase::SynthesisQa | Phase::Repairing | Phase::Encoding,
                None,
                None,
                None,
            ) => State::Running,
            (Status::Failed, Phase::Failed, Some(failure), None, None)
                if failure.valid(section, p) =>
            {
                State::Failed(failure)
            }
            (Status::Succeeded, Phase::Ready, None, Some(id), Some(manifest)) => {
                let resource = uuid4(&id).ok_or(Error::Protocol)?;
                let q = &manifest.quality;
                if p.percent != 100
                    || p.attempts < p.total
                    || !(1..=9_007_199_254_740_991).contains(&manifest.duration_ms)
                    || !q.valid(section)
                    || q.exceeded()
                    || p.total - p.approved != q.failed_segments
                {
                    return Err(Error::Protocol);
                }
                manifest.parts.checked_total()?;
                State::Succeeded(Box::new(Success { resource, manifest }))
            }
            _ => return Err(Error::Protocol),
        };
        Ok(Self {
            id: expected.id,
            request_sha256: t.request_sha256,
            progress: p,
            state,
            phase,
            retry_after,
            newly_accepted,
        })
    }
}
