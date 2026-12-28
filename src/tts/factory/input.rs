use super::{symbols, uuid4, Error};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

pub(super) const INPUT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(variant_identifier)]
pub enum Model {
    #[serde(rename = "cosyvoice3")]
    CosyVoice3,
    #[serde(rename = "qwen3-tts")]
    Qwen3Tts,
    #[serde(rename = "breeze-tts-2")]
    BreezeTts2,
}

impl Model {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::CosyVoice3 => "cosyvoice3",
            Self::Qwen3Tts => "qwen3-tts",
            Self::BreezeTts2 => "breeze-tts-2",
        }
    }

    fn reading_limit(self) -> usize {
        match self {
            Self::CosyVoice3 => 88,
            Self::Qwen3Tts | Self::BreezeTts2 => 90,
        }
    }
}

impl Serialize for Model {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.key())
    }
}

json_object!(Reading, serialize);
json_object!(Break, serialize);
json_object!(Config, serialize);

#[derive(Clone, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Reading {
    pub start_char: usize,
    pub end_char: usize,
    pub spoken: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phonetic: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Break {
    pub end_char: usize,
    pub pause_ms: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Config {
    pub revision_id: String,
    pub model: Model,
    pub speed: f64,
    pub reference_text: String,
    pub readings: Vec<Reading>,
    pub breaks: Vec<Break>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_failed_char_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
}

// Python isalnum uses letters and numbers. Rust's Alphabetic also includes
// some combining marks, which must not change a release decision.
pub(super) fn counted(c: char) -> bool {
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
    )
}

fn han(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
}

// Match Factory's speedlab/common.py `_latin_char`: ordinary non-Han letters
// and digits form one atomic run, regardless of script. Keep in sync with
// `latin_end` there: common connectors stay inside the run when followed by
// another letter/digit, and trailing sentence punctuation is never consumed.
fn latin_char(c: char) -> bool {
    counted(c) && !han(c)
}

fn digit(c: char) -> bool {
    // Python's str.isdigit covers decimal digits and superscript digits;
    // numeric covers every decimal script used in ordinary text.
    c.is_numeric()
}

fn join_char(c: char) -> bool {
    ".'’-_&@/‐‑‒–—―－".contains(c)
}

/// 从 `s` 起点查找连续非汉字字母或数字的终点，返回字符数和字节数 `(chars, bytes)`。
/// 与语音工厂的 `latin_end` 一致。
pub(super) fn latin_end(s: &str) -> Option<(usize, usize)> {
    let first = s.chars().next()?;
    if !latin_char(first) {
        return None;
    }
    let mut chars = 1usize;
    let mut end = first.len_utf8();
    while end < s.len() {
        let c = s[end..].chars().next().expect("boundary inside str");
        if latin_char(c) {
            end += c.len_utf8();
            chars += 1;
            continue;
        }
        let after = end + c.len_utf8();
        let nxt = s[after..].chars().next();
        let prev = s[..end].chars().next_back().expect("non-empty prefix");
        if join_char(c) && nxt.is_some_and(latin_char) {
            end = after + nxt.expect("checked").len_utf8();
            chars += 2;
            continue;
        }
        if matches!(c, ',' | ':') && digit(prev) && nxt.is_some_and(digit) {
            end = after + nxt.expect("checked").len_utf8();
            chars += 2;
            continue;
        }
        if matches!(c, '+' | '#') && (counted(prev) || matches!(prev, '+' | '#')) {
            end += c.len_utf8();
            chars += 1;
            continue;
        }
        if c == '%' && digit(prev) {
            end += c.len_utf8();
            chars += 1;
            continue;
        }
        break;
    }
    Some((chars, end))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Diagnostic {
    pub kind: &'static str,
    pub field: &'static str,
    pub start_char: Option<usize>,
    pub end_char: Option<usize>,
    pub reading_index: Option<usize>,
    pub break_index: Option<usize>,
}

impl Diagnostic {
    fn new(kind: &'static str, field: &'static str) -> Self {
        Self {
            kind,
            field,
            start_char: None,
            end_char: None,
            reading_index: None,
            break_index: None,
        }
    }

    fn range(mut self, start: usize, end: usize) -> Self {
        self.start_char = Some(start);
        self.end_char = Some(end);
        self
    }

    fn point(mut self, position: usize) -> Self {
        self.start_char = Some(position);
        self.end_char = Some(position);
        self
    }

    fn reading(mut self, index: usize) -> Self {
        self.reading_index = Some(index);
        self
    }

    fn break_at(mut self, index: usize) -> Self {
        self.break_index = Some(index);
        self
    }

    /// 只含坐标的安全诊断，不得包含原文、读法、逐字稿、凭据或上游响应体。
    pub(crate) fn json(
        &self,
        section_id: Option<&str>,
        revision_id: Option<&str>,
    ) -> serde_json::Value {
        let mut value = serde_json::Map::new();
        value.insert("kind".into(), self.kind.into());
        value.insert("field".into(), self.field.into());
        for (key, number) in [
            ("start_char", self.start_char),
            ("end_char", self.end_char),
            ("reading_index", self.reading_index),
            ("break_index", self.break_index),
        ] {
            if let Some(number) = number {
                value.insert(key.into(), number.into());
            }
        }
        if let Some(id) = section_id {
            value.insert("section_id".into(), id.into());
        }
        if let Some(id) = revision_id {
            value.insert("revision_id".into(), id.into());
        }
        serde_json::Value::Object(value)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InputError {
    TooLarge,
    Invalid(Diagnostic),
}

impl From<InputError> for Error {
    fn from(error: InputError) -> Self {
        match error {
            InputError::TooLarge => Error::TooLarge,
            InputError::Invalid(_) => Error::InvalidInput,
        }
    }
}

enum TextIssue {
    Empty,
    Control(usize, usize),
    Reserved(usize, usize),
}

fn scan_text(s: &str) -> Result<(), TextIssue> {
    if s.trim().is_empty() {
        return Err(TextIssue::Empty);
    }
    let mut chars = s.chars().enumerate().peekable();
    while let Some((index, c)) = chars.next() {
        if symbols::control(c) {
            return Err(TextIssue::Control(index, index + 1));
        }
        if chars
            .peek()
            .is_some_and(|(_, next)| symbols::marker(c, *next))
        {
            return Err(TextIssue::Reserved(index, index + 2));
        }
    }
    Ok(())
}

fn text_diagnostic(issue: TextIssue, prefix: &'static str, field: &'static str) -> Diagnostic {
    match issue {
        TextIssue::Empty => Diagnostic::new(
            match prefix {
                "text" => "text_empty",
                _ => "reference_empty",
            },
            field,
        ),
        TextIssue::Control(start, end) => Diagnostic::new(
            match prefix {
                "text" => "text_control_character",
                _ => "reference_control_character",
            },
            field,
        )
        .range(start, end),
        TextIssue::Reserved(start, end) => Diagnostic::new(
            match prefix {
                "text" => "text_reserved_marker",
                _ => "reference_reserved_marker",
            },
            field,
        )
        .range(start, end),
    }
}

// Breeze reserves square brackets and <[A-Za-z0-9_]+> in natural speech.
// Track the opening position across reading substitutions, without copying
// the section or treating phonetic annotations as spoken text.
#[derive(Clone, Copy, Default)]
enum BreezeMarker {
    #[default]
    Clear,
    Open(usize),
    Name(usize),
}

impl BreezeMarker {
    fn push(&mut self, index: usize, c: char) -> Option<usize> {
        *self = match (*self, c) {
            (_, '[' | ']') => return Some(index),
            (_, '<') => Self::Open(index),
            (Self::Open(start) | Self::Name(start), 'a'..='z' | 'A'..='Z' | '0'..='9' | '_') => {
                Self::Name(start)
            }
            (Self::Name(start), '>') => return Some(start),
            _ => Self::Clear,
        };
        None
    }
}

impl Model {
    pub(crate) fn transcript_error(self, s: &str) -> Option<Diagnostic> {
        if s.chars().count() > 2000 {
            return Some(Diagnostic::new("reference_too_long", "reference_text"));
        }
        if let Err(issue) = scan_text(s) {
            return Some(text_diagnostic(issue, "reference", "reference_text"));
        }
        if self == Self::BreezeTts2 {
            let mut marker = BreezeMarker::default();
            for (i, c) in s.chars().enumerate() {
                if let Some(start) = marker.push(i, c) {
                    return Some(
                        Diagnostic::new("reference_reserved_marker", "reference_text")
                            .range(start, i + 1),
                    );
                }
            }
        }
        None
    }
}

fn initial(s: &str) -> bool {
    matches!(s, "zh" | "ch" | "sh") || (s.len() == 1 && "bpmfdtnlgkhjqxrzcsyw".contains(s))
}

fn valid_final(syllable: &str) -> bool {
    if syllable.is_empty() || initial(syllable) {
        return false;
    }
    let mut prev = None;
    syllable.nfd().all(|letter| {
        let ok = letter.is_ascii_lowercase()
            || matches!(letter, '\u{304}' | '\u{301}' | '\u{30c}' | '\u{300}')
            || (letter == '\u{308}' && prev == Some('u'));
        prev = Some(letter);
        ok
    })
}

// A bracketed pinyin group replaces exactly one Han character of `spoken`.
// Every other character in `prompt` must match `spoken` unchanged, so manual
// readings may contain ordinary English/digits while phonetic marks only
// replace Han characters.
fn spelling(spoken: &str, mut prompt: &str) -> bool {
    for c in spoken.chars() {
        if let Some(rest) = prompt.strip_prefix(c) {
            prompt = rest;
            continue;
        }
        if !han(c) || !prompt.starts_with('[') {
            return false;
        }
        let Some((first, rest)) = prompt[1..].split_once(']') else {
            return false;
        };
        let rest = if initial(first) {
            let Some((final_syllable, rest)) =
                rest.strip_prefix('[').and_then(|s| s.split_once(']'))
            else {
                return false;
            };
            if !valid_final(final_syllable) {
                return false;
            }
            rest
        } else {
            if !valid_final(first) {
                return false;
            }
            rest
        };
        prompt = rest;
    }
    prompt.is_empty()
}

impl Reading {
    // spelling() has already checked the prompt. An optional bracketed
    // initial and its final together mark one spoken character.
    fn marks(&self) -> u32 {
        self.phonetic
            .as_deref()
            .unwrap_or_default()
            .split('[')
            .skip(1)
            .filter(|s| !initial(s.split(']').next().unwrap()))
            .count() as u32
    }

    fn diagnostic(
        &self,
        hard: usize,
        index: usize,
        start_char: usize,
        end_char: usize,
    ) -> Option<Diagnostic> {
        let prompt = self.phonetic.as_deref().unwrap_or(&self.spoken);
        match scan_text(&self.spoken) {
            Err(TextIssue::Empty) => {
                return Some(
                    Diagnostic::new("reading_spoken_empty", "readings")
                        .reading(index)
                        .range(start_char, end_char),
                )
            }
            Err(TextIssue::Control(..)) => {
                return Some(
                    Diagnostic::new("reading_spoken_control", "readings")
                        .reading(index)
                        .range(start_char, end_char),
                )
            }
            Err(TextIssue::Reserved(..)) => {
                return Some(
                    Diagnostic::new("reading_spoken_reserved", "readings")
                        .reading(index)
                        .range(start_char, end_char),
                )
            }
            Ok(()) => {}
        }
        if self.phonetic.is_some() {
            match scan_text(prompt) {
                Err(TextIssue::Empty) => {
                    return Some(
                        Diagnostic::new("reading_phonetic_empty", "readings")
                            .reading(index)
                            .range(start_char, end_char),
                    )
                }
                Err(TextIssue::Control(..)) => {
                    return Some(
                        Diagnostic::new("reading_phonetic_control", "readings")
                            .reading(index)
                            .range(start_char, end_char),
                    )
                }
                Err(TextIssue::Reserved(..)) => {
                    return Some(
                        Diagnostic::new("reading_phonetic_reserved", "readings")
                            .reading(index)
                            .range(start_char, end_char),
                    )
                }
                Ok(()) => {}
            }
        }
        if self
            .spoken
            .chars()
            .any(|c| matches!(c, '\r' | '\n' | '[' | ']'))
        {
            return Some(
                Diagnostic::new("reading_spoken_forbidden", "readings")
                    .reading(index)
                    .range(start_char, end_char),
            );
        }
        if !self.spoken.chars().any(counted) {
            return Some(
                Diagnostic::new("reading_spoken_no_speech", "readings")
                    .reading(index)
                    .range(start_char, end_char),
            );
        }
        if prompt.contains(['\r', '\n']) {
            return Some(
                Diagnostic::new("reading_phonetic_format", "readings")
                    .reading(index)
                    .range(start_char, end_char),
            );
        }
        if self.spoken.chars().count().max(prompt.chars().count()) > hard {
            return Some(
                Diagnostic::new("reading_too_long", "readings")
                    .reading(index)
                    .range(start_char, end_char),
            );
        }
        if !spelling(&self.spoken, prompt) {
            return Some(
                Diagnostic::new("reading_phonetic_format", "readings")
                    .reading(index)
                    .range(start_char, end_char),
            );
        }
        None
    }
}

/// 不可变的私有输入快照。同时保留原始 WAV 的容器字节和元数据，供重新提交。
pub struct Section {
    pub(super) config: Config,
    pub(super) text: String,
    pub(super) chars: usize,
    serialized: Vec<u8>,
}

impl Section {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn source_chars(&self) -> usize {
        self.chars
    }

    fn serialize_config(config: &Config) -> Result<Vec<u8>, Error> {
        if config
            .retry_of
            .as_deref()
            .is_some_and(|s| uuid4(s).is_none())
        {
            return Err(Error::InvalidInput);
        }
        let serialized = serde_json::to_vec(config).map_err(|_| Error::InvalidInput)?;
        if serialized.len() > INPUT_LIMIT {
            return Err(Error::TooLarge);
        }
        Ok(serialized)
    }

    pub(crate) fn config_hash(&self) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(&self.serialized))
    }

    pub(crate) fn with_retry(mut self, parent: Option<String>) -> Result<Self, Error> {
        if parent.is_none() {
            return Ok(self);
        }
        self.config.retry_of = parent;
        // Only the parent changed. Check its UUID and regenerate the exact
        // multipart bytes without walking the validated text ranges again.
        self.serialized = Self::serialize_config(&self.config)?;
        Ok(self)
    }

    pub(super) fn source(&self) -> Source<'_> {
        Source::new(&self.text, &self.config.readings, &self.config.breaks)
    }

    pub fn new(config: Config, text: String) -> Result<Self, Error> {
        Self::new_detailed(config, text).map_err(Error::from)
    }

    pub(crate) fn new_detailed(config: Config, text: String) -> Result<Self, InputError> {
        let id = &config.revision_id;
        if !(1..=128).contains(&id.len())
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        {
            return Err(InputError::Invalid(Diagnostic::new(
                "config_revision_invalid",
                "config",
            )));
        }
        if !(0.8..=1.3).contains(&config.speed) {
            return Err(InputError::Invalid(Diagnostic::new(
                "config_speed_invalid",
                "config",
            )));
        }
        if config
            .max_failed_char_percent
            .is_some_and(|n| !(0.0..=100.0).contains(&n))
        {
            return Err(InputError::Invalid(Diagnostic::new(
                "config_limit_invalid",
                "config",
            )));
        }
        if let Some(diagnostic) = config.model.transcript_error(&config.reference_text) {
            return Err(InputError::Invalid(diagnostic));
        }
        if text.len() > INPUT_LIMIT - bom(&text).len() {
            return Err(InputError::Invalid(Diagnostic::new(
                "text_too_large",
                "text",
            )));
        }
        if let Err(issue) = scan_text(&text) {
            return Err(InputError::Invalid(text_diagnostic(issue, "text", "text")));
        }
        // Preserve the distinct configuration-size outcome for the API layer.
        let serialized = Self::serialize_config(&config).map_err(|error| match error {
            Error::TooLarge => InputError::TooLarge,
            _ => InputError::Invalid(Diagnostic::new("config_invalid", "config")),
        })?;
        let chars = text.chars().count();
        valid_ranges(&config, &text, chars).map_err(InputError::Invalid)?;
        Ok(Self {
            config,
            text,
            chars,
            serialized,
        })
    }

    pub(super) fn form(&self, wav: &[u8]) -> Result<Form, Error> {
        if !valid_wav(wav) {
            return Err(Error::InvalidInput);
        }
        let text = [bom(&self.text), self.text.as_bytes()].concat();
        let file = |bytes, name, mime| {
            Part::bytes(bytes)
                .file_name(name)
                .mime_str(mime)
                .map_err(|_| Error::InvalidInput)
        };
        Ok(Form::new()
            .part(
                "config",
                file(self.serialized.clone(), "config.json", "application/json")?,
            )
            .part("text", file(text, "section.txt", "text/plain")?)
            .part("reference", file(wav.to_vec(), "voice.wav", "audio/wav")?))
    }
}

// Walk original code points once, without expanding readings into a second
// copy of the section. Caller-supplied endpoints may subdivide a sentence
// (including a repair), but never a reading or expanded ordinal.
pub(super) struct Source<'a> {
    pub end: usize,
    chars: std::str::Chars<'a>,
    readings: &'a [Reading],
    stops: std::vec::IntoIter<&'a Break>,
    prev: Option<char>,
}

#[derive(Default)]
pub(super) struct Span<'a> {
    pub letters: u64,
    pub symbols: u64,
    pub tokens: u64,
    pub marks: u32,
    pub pause: Option<u32>,
    pub non_han: bool,
    raw: &'a str,
    last_spoken: Option<char>,
    next: Option<char>,
}

impl Span<'_> {
    pub fn speech(&self) -> bool {
        self.tokens > 0
    }

    pub fn matches_pause(&self, ms: u32, can_repair: bool) -> bool {
        if let Some(pause) = self.pause {
            return ms == pause;
        }
        let Some(next) = self.next else {
            return ms == 0;
        };
        if self.raw.ends_with(['\r', '\n']) {
            return ms == 220;
        }

        // Ordinary cuts use the trimmed spoken text. Repair cuts instead
        // follow original punctuation and consume any trailing closers.
        const END: &str = "。？！；!?;…";
        const CLOSE: &str = "」』】）》”’）\"";
        const SOFT: &str = "，：、,:";
        let closing = |c| END.contains(c) || CLOSE.contains(c);
        let default = if self.last_spoken.is_some_and(closing) {
            100
        } else {
            0
        };
        if ms == default {
            return true;
        }
        if !can_repair || closing(next) {
            return false;
        }
        let before = self.raw.trim_end_matches(closing);
        if before.ends_with(|c| SOFT.contains(c)) {
            ms == 100
        } else {
            ms == 165 && self.raw[before.len()..].contains(|c| END.contains(c))
        }
    }
}

impl<'a> Source<'a> {
    pub(super) fn new(text: &'a str, readings: &'a [Reading], breaks: &'a [Break]) -> Self {
        // Unlike readings, breaks need not be submitted in text order.
        let mut stops: Vec<_> = breaks.iter().collect();
        stops.sort_unstable_by_key(|b| b.end_char);
        Source {
            end: 0,
            chars: text.chars(),
            readings,
            stops: stops.into_iter(),
            prev: None,
        }
    }

    // Stop early at mandatory boundaries. Several silent spans can be
    // coalesced by the work planner, but speech never crosses a boundary.
    pub fn take_until(&mut self, limit: usize) -> Option<Span<'a>> {
        self.take_with_gaps(limit, |_| {})
    }

    // Report runs of symbol-only speech tokens between two letter-bearing
    // tokens. Silence neither contributes a token nor interrupts a run.
    pub fn take_with_gaps(&mut self, limit: usize, mut gap: impl FnMut(u64)) -> Option<Span<'a>> {
        let stop = self.stops.as_slice().first().map(|b| b.end_char);
        let end = stop.map_or(limit, |b| limit.min(b));
        let start = self.chars.as_str();
        let mut span = Span::default();
        let mut pending = 0;
        let mut token = |span: &mut Span<'_>, letters: u64| {
            span.tokens += 1;
            if letters == 0 {
                span.symbols += 1;
                pending += 1;
            } else {
                if span.letters > 0 && pending > 0 {
                    gap(pending);
                }
                pending = 0;
                span.letters += letters;
            }
        };
        while self.end < end {
            if let Some(r) = self.readings.first().filter(|r| r.start_char == self.end) {
                if r.end_char > end {
                    return None;
                }
                let mut letters = 0u64;
                for _ in 0..r.end_char - self.end {
                    let ch = self.chars.next()?;
                    self.prev = Some(ch);
                    if counted(ch) {
                        letters += 1;
                    }
                }
                token(&mut span, letters);
                span.last_spoken = r.spoken.trim_end().chars().next_back();
                span.marks += r.marks();
                span.non_han |= r.spoken.chars().any(latin_char);
                self.end = r.end_char;
                self.readings = &self.readings[1..];
                continue;
            }
            let remaining = self.chars.as_str();
            let c = remaining.chars().next()?;
            let previous = self.prev;
            if c.is_ascii_digit() {
                if let Some(run) = chapter_ordinal(previous, &remaining[c.len_utf8()..]) {
                    let next_reading = self.readings.first().map(|r| r.start_char);
                    if next_reading.is_none_or(|start| start >= self.end + run) {
                        if self.end + run > end {
                            return None;
                        }
                        let mut last = None;
                        for _ in 0..run {
                            last = Some(self.chars.next()?);
                        }
                        self.prev = last;
                        self.end += run;
                        span.last_spoken = last.filter(|c| !c.is_whitespace());
                        token(&mut span, run as u64);
                        continue;
                    }
                }
            }
            if latin_char(c) {
                let (run, _) = latin_end(remaining)?;
                let next_reading = self.readings.first().map(|r| r.start_char);
                let take = next_reading
                    .filter(|&start| start > self.end && start - self.end < run)
                    .map_or(run, |start| start - self.end);
                if self.end + take > end {
                    return None;
                }
                let mut letters = 0u64;
                let mut last = None;
                for _ in 0..take {
                    let ch = self.chars.next()?;
                    if counted(ch) {
                        letters += 1;
                    }
                    self.prev = Some(ch);
                    last = Some(ch);
                }
                self.end += take;
                token(&mut span, letters);
                span.last_spoken = last.filter(|c| !c.is_whitespace());
                span.non_han = true;
                continue;
            }
            let c = self.chars.next()?;
            self.end += 1;
            self.prev = Some(c);
            if matches!(c, '\r' | '\n') {
                break;
            }
            if !c.is_whitespace() {
                span.last_spoken = Some(c);
            }
            if han(c) {
                // The provider's Han range also includes hexagram symbols.
                token(&mut span, u64::from(counted(c)));
            }
        }
        span.raw = &start[..start.len() - self.chars.as_str().len()];
        span.next = self.chars.clone().next();
        if stop == Some(self.end) {
            span.pause = self.stops.next().map(|b| b.pause_ms);
        }
        Some(span)
    }
}

// The file decoder strips one leading BOM. Protect an actual U+FEFF in the revision.
fn bom(text: &str) -> &'static [u8] {
    if text.starts_with('\u{feff}') {
        "\u{feff}".as_bytes()
    } else {
        b""
    }
}

// A complete 1–4 digit chapter ordinal keeps its historical automatic
// expansion. `rest` starts immediately after the first digit.
fn chapter_ordinal(previous: Option<char>, rest: &str) -> Option<usize> {
    if previous != Some('第') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut digits = 0;
    while digits < 4 && bytes.get(digits).is_some_and(u8::is_ascii_digit) {
        digits += 1;
    }
    let total = 1 + digits;
    if total > 4 {
        return None;
    }
    let suffix = rest[digits..].chars().next()?;
    "章节回卷部篇".contains(suffix).then_some(total)
}

fn valid_ranges(config: &Config, text: &str, chars: usize) -> Result<(), Diagnostic> {
    let hard = config.model.reading_limit();
    let mut stops = BTreeMap::new();
    for (index, b) in config.breaks.iter().enumerate() {
        if !(1..=chars).contains(&b.end_char) {
            return Err(Diagnostic::new("break_out_of_range", "breaks")
                .break_at(index)
                .point(b.end_char));
        }
        if b.pause_ms > 3000 {
            return Err(Diagnostic::new("break_pause_invalid", "breaks")
                .break_at(index)
                .point(b.end_char));
        }
        if stops.insert(b.end_char, index).is_some() {
            return Err(Diagnostic::new("break_duplicate", "breaks")
                .break_at(index)
                .point(b.end_char));
        }
    }
    let mut previous_end = 0usize;
    for (index, r) in config.readings.iter().enumerate() {
        if r.end_char <= r.start_char || r.start_char >= chars || r.end_char > chars {
            return Err(Diagnostic::new("reading_out_of_range", "readings")
                .reading(index)
                .range(r.start_char, r.end_char));
        }
        if r.start_char < previous_end {
            return Err(Diagnostic::new("reading_overlap", "readings")
                .reading(index)
                .range(r.start_char, r.end_char));
        }
        previous_end = r.end_char;
    }
    let mut readings = config.readings.iter().enumerate().peekable();
    let mut i = 0usize;
    let mut offset = 0usize;
    let mut prev = None;
    let mut speech = false;
    let mut breeze = (config.model == Model::BreezeTts2).then(BreezeMarker::default);
    while i < chars {
        let rest = &text[offset..];
        let c = rest.chars().next().expect("index inside text");
        if matches!(breeze, Some(BreezeMarker::Open(_) | BreezeMarker::Name(_)))
            && stops.contains_key(&i)
        {
            breeze = Some(BreezeMarker::Clear);
        }
        if let Some((index, r)) = readings.next_if(|(_, r)| r.start_char == i) {
            if let Some((_, break_index)) = stops.range(i + 1..r.end_char).next() {
                return Err(Diagnostic::new("break_inside_reading", "breaks")
                    .reading(index)
                    .break_at(*break_index)
                    .range(i, r.end_char));
            }
            let mut blank = true;
            let mut multiline = false;
            let mut last = None;
            let mut used = 0usize;
            for ch in rest.chars().take(r.end_char - i) {
                multiline |= matches!(ch, '\r' | '\n');
                blank &= ch.is_whitespace();
                last = Some(ch);
                used += ch.len_utf8();
            }
            if multiline {
                return Err(Diagnostic::new("reading_multiline", "readings")
                    .reading(index)
                    .range(i, r.end_char));
            }
            if blank {
                return Err(Diagnostic::new("reading_blank", "readings")
                    .reading(index)
                    .range(i, r.end_char));
            }
            if let Some(diagnostic) = r.diagnostic(hard, index, i, r.end_char) {
                return Err(diagnostic);
            }
            if let Some(marker) = &mut breeze {
                if r.spoken.chars().any(|ch| marker.push(i, ch).is_some()) {
                    return Err(Diagnostic::new("reading_spoken_reserved", "readings")
                        .reading(index)
                        .range(i, r.end_char));
                }
            }
            speech = true;
            prev = last;
            offset += used;
            i = r.end_char;
            continue;
        }
        if c.is_ascii_digit() {
            // Only an unmarked 第 + 1-4 digits + chapter suffix expands as an
            // indivisible automatic ordinal unless a reading cuts its digits.
            if let Some(total) = chapter_ordinal(prev, &rest[c.len_utf8()..]) {
                let inside_reading = readings
                    .peek()
                    .is_some_and(|(_, r)| r.start_char > i && r.start_char < i + total);
                if !inside_reading {
                    if let Some((_, break_index)) = stops.range(i + 1..i + total).next() {
                        return Err(Diagnostic::new("break_inside_ordinal", "breaks")
                            .break_at(*break_index)
                            .range(i, i + total));
                    }
                    let mut last = None;
                    let mut used = 0usize;
                    for ch in rest.chars().take(total) {
                        last = Some(ch);
                        used += ch.len_utf8();
                    }
                    prev = last;
                    offset += used;
                    i += total;
                    speech = true;
                    continue;
                }
            }
        }
        if latin_char(c) {
            let (run, _) = latin_end(rest).expect("latin_char starts a run");
            let token_chars = readings
                .peek()
                .map_or(run, |(_, r)| run.min(r.start_char.saturating_sub(i)));
            let token_chars = token_chars.max(1);
            let j = i + token_chars;
            if let Some((_, break_index)) = stops.range(i + 1..j).next() {
                return Err(Diagnostic::new("break_inside_word", "breaks")
                    .break_at(*break_index)
                    .range(i, j));
            }
            if token_chars > hard {
                return Err(Diagnostic::new("reading_too_long", "text").range(i, j));
            }
            let mut last = None;
            let mut used = 0usize;
            for ch in rest.chars().take(token_chars) {
                // A single Latin token can also contain punctuation or
                // non-ASCII letters, neither of which can be part of a tag.
                if let Some(marker) = &mut breeze {
                    marker.push(i, ch);
                }
                last = Some(ch);
                used += ch.len_utf8();
            }
            prev = last;
            offset += used;
            i = j;
            speech = true;
            continue;
        }
        if let Some(marker) = &mut breeze {
            if let Some(start) = marker.push(i, c) {
                return Err(Diagnostic::new("text_reserved_marker", "text").range(start, i + 1));
            }
        }
        if symbols::bracket(c).is_some() {
            return Err(Diagnostic::new("text_reserved_marker", "text").range(i, i + 1));
        }
        speech |= counted(c);
        prev = Some(c);
        offset += c.len_utf8();
        i += 1;
    }
    if !speech {
        let diagnostic = Diagnostic::new("text_no_speech", "text");
        return Err(if chars > 0 {
            diagnostic.range(0, chars)
        } else {
            diagnostic
        });
    }
    if readings.next().is_some() {
        return Err(Diagnostic::new("reading_overlap", "readings"));
    }
    Ok(())
}

pub(super) fn valid_wav(data: &[u8]) -> bool {
    fn word(bytes: &[u8]) -> u32 {
        u32::from_le_bytes(bytes[..4].try_into().unwrap())
    }
    if data.len() < 12
        || data.len() > INPUT_LIMIT
        || &data[..4] != b"RIFF"
        || &data[8..12] != b"WAVE"
        || word(&data[4..]) as usize != data.len() - 8
    {
        return false;
    }
    let mut rest = &data[12..];
    let mut rate = None;
    let mut samples = false;
    while rest.len() >= 8 {
        let size = word(&rest[4..]) as usize;
        let body = &rest[8..];
        if size > body.len() || size + size % 2 > body.len() {
            return false;
        }
        match &rest[..4] {
            b"fmt " => {
                if rate.is_some()
                    || size < 16
                    || body[..4] != [1, 0, 1, 0]
                    || body[12..16] != [2, 0, 16, 0]
                {
                    return false;
                }
                let hz = word(&body[4..]);
                if !matches!(hz, 16000 | 22050 | 24000 | 44100 | 48000)
                    || word(&body[8..]) != hz * 2
                {
                    return false;
                }
                rate = Some(hz as usize);
            }
            b"data" => {
                let Some(hz) = rate else { return false };
                if samples
                    || size % 2 != 0
                    || !(6 * hz..=60 * hz).contains(&size)
                    || body[..size].iter().all(|&b| b == 0)
                {
                    return false;
                }
                samples = true;
            }
            _ => {}
        }
        rest = &body[size + size % 2..];
    }
    samples && rest.is_empty()
}
