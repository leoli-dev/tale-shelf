//! 按需启用且随任务冻结的 VoiceStudio 策略。持久化的偏移均按正文版本的码点计算。
//! v1 只调整边界，每个片段均为去除首尾空白的连续子串。
mod clock;
pub(crate) mod cosy;
pub(crate) mod script;
use super::{chunker, CountRule};
use script::{Pronunciation, Script};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

pub const QWEN_MAX: usize = 90;
pub const VERSION: &str = "vs-zh-v1";
pub const COSY_NARRATION: &str = "cosy-zh-v2";
pub const NARRATION: &str = "vs-zh-v2";
pub fn narration_version(version: &str) -> bool {
    matches!(version, COSY_NARRATION | NARRATION)
}

/// 从用户授权的朗读窗口获取可选的语义布局。它只影响合法边界的评分，不能改写书稿。
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Phrasing {
    pub(crate) protect: Vec<usize>,
    pub(crate) prefer: Vec<usize>,
}

impl Phrasing {
    pub(in crate::tts) fn valid_window(&self, scalars: usize) -> bool {
        self.protect.len() <= 16 * 11 && self.prefer.len() <= 16 && self.ordered(scalars)
    }
    fn ordered(&self, scalars: usize) -> bool {
        [&self.protect, &self.prefer]
            .into_iter()
            .all(|v| v.windows(2).all(|w| w[0] < w[1]) && v.iter().all(|&x| x > 0 && x < scalars))
    }
}
// One whole-revision index per planner. Hold the permit on the blocking
// thread even if a request or a worker lease is dropped.
pub(super) static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
pub const READING_WINDOW: usize = 12_160;
// Historical successful plans may have used the fewest-packets path.
// Preserve those boundaries for frozen jobs and seed locators only.
fn legacy_compact(size: usize, minimum: usize, preferred: usize) -> bool {
    [(12_160, 128), (48_640, 512)]
        .into_iter()
        .find(|&(len, count)| size <= len && minimum <= count)
        .is_some_and(|(_, count)| preferred > count)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Policy {
    pub version: String,
    pub model: String,
    pub chunk_chars: usize,
    pub max_input_chars: usize,
    pub rule: CountRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cosy_readings: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cosy_seed: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cosy_seed_ranges: Vec<cosy::SeedRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) phrasing: Option<Phrasing>,
    // Freeze the choice. Jobs created before this option keep their input.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) qwen_simplify: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) qwen_clock: bool,
}
impl Policy {
    pub fn cosy_narration(&self) -> bool {
        self.version == COSY_NARRATION && self.model == "cosyvoice"
    }
    pub fn narration(&self) -> bool {
        self.cosy_narration()
            || (self.version == NARRATION && !matches!(self.model.as_str(), "" | "kittentts"))
    }
    fn pronunciation(&self) -> Option<Pronunciation> {
        self.cosy_narration().then_some(Pronunciation::Cosy)
    }
    // Seed capability is independent of pronunciation support.
    pub(crate) fn narration_seed(&self) -> bool {
        self.narration() && matches!(self.model.as_str(), "cosyvoice" | "qwen3-tts")
    }
    pub(crate) fn retake_layer(&self) -> Option<Pronunciation> {
        if self.version == NARRATION && self.model == "qwen3-tts" {
            Some(Pronunciation::QwenRetake)
        } else {
            self.pronunciation()
        }
    }
    pub(crate) fn script(&self, text: &str) -> Option<Script> {
        if !self.narration() {
            return None;
        }
        Script::render(text, self.pronunciation(), self.cosy_readings.as_deref())
    }
    // Apply spoken forms last so that all boundaries, reading rules and
    // the listener's text remain in the book's original character space.
    pub(crate) fn synthesis<'a>(
        &self,
        script: &'a Script,
        start: usize,
        end: usize,
    ) -> Option<std::borrow::Cow<'a, str>> {
        let packet = script.synthesis(start, end)?;
        Some(
            self.spoken_copy(&packet)
                .map_or(packet, std::borrow::Cow::Owned),
        )
    }

    pub(crate) fn spoken_copy(&self, text: &str) -> Option<String> {
        if self.retake_layer() != Some(Pronunciation::QwenRetake) {
            return None;
        }
        let text = text.trim();
        let spelling = self
            .qwen_simplify
            .then(|| script::simplified_copy(text))
            .flatten();
        // A clock can expand into several Han characters. Keep the shorter
        // rendering if the actual packet would exceed either provider limit.
        if self.qwen_clock {
            let input = spelling.as_deref().unwrap_or(text);
            if let Some(spoken) = clock::spoken(input).filter(|value| self.fits(value)) {
                return Some(spoken);
            }
        }
        spelling
    }
    pub(crate) fn can_split(&self, script: &Script, at: usize) -> bool {
        !script.locked(at)
            && self
                .phrasing
                .as_ref()
                .is_none_or(|v| v.protect.binary_search(&at).is_err())
    }
    pub(crate) fn seed_for(&self, start: usize, end: usize) -> Option<i64> {
        self.cosy_seed_ranges
            .iter()
            .find_map(|entry| entry.at(start, end))
            .or(self.cosy_seed)
    }
    fn limits(&self) -> Option<(usize, usize)> {
        if (self.qwen_simplify || self.qwen_clock)
            && self.retake_layer() != Some(Pronunciation::QwenRetake)
        {
            return None;
        }
        if self.version != VERSION && !self.narration() {
            return None;
        }
        if let Some(raw) = &self.cosy_readings {
            if !self.cosy_narration() || !script::valid(raw) {
                return None;
            }
        }
        if let Some(seed) = self.cosy_seed {
            if !self.cosy_narration() || !cosy::valid_seed(seed) {
                return None;
            }
        }
        if !self.cosy_seed_ranges.is_empty()
            && (!self.cosy_narration()
                || self.cosy_seed_ranges.len() > 32
                || !self.cosy_seed_ranges.iter().all(cosy::SeedRange::valid))
        {
            return None;
        }
        match self.model.as_str() {
            "cosyvoice" if self.narration() => Some((60, 88)),
            "cosyvoice" => Some((65, 95)),
            "qwen3-tts" if self.narration() => Some((46, QWEN_MAX)),
            "qwen3-tts" => Some((60, QWEN_MAX)),
            "omnivoice" => Some((60, 85)),
            "moss-tts-nano" => Some((50, 65)),
            _ if self.narration() => Some((50, 75)),
            _ => None,
        }
    }
    pub fn supports(&self, model: &str) -> bool {
        self.model == model
            && self.limits().is_some()
            && self
                .phrasing
                .as_ref()
                .is_none_or(|v| self.narration() && v.ordered(usize::MAX))
            && self.chunk_chars.min(self.max_input_chars) > 0
    }
    pub fn fits(&self, packet: &str) -> bool {
        self.limits().is_some_and(|(_, hard)| {
            packet.chars().count() <= hard
                && chunker::count(packet, &self.rule) <= self.chunk_chars.min(self.max_input_chars)
        })
    }

    // One node per nonblank grapheme. Gaps belong to the preceding source
    // interval but count against both limits only when internal to a packet.
    pub fn plan(&self, text: &str) -> Result<Vec<(usize, usize)>, &'static str> {
        let (target, hard) = self.limits().ok_or("INVALID_REQUEST")?;
        let limit = self.chunk_chars.min(self.max_input_chars);

        if !chunker::readable(text) {
            return Err("NOTHING_TO_READ");
        }
        let (units, pos) = scan(text, self.rule.clone())?;
        if self
            .phrasing
            .as_ref()
            .is_some_and(|v| !self.narration() || !v.ordered(pos))
        {
            return Err("INVALID_REQUEST");
        }
        let script = self.script(text);
        if self.narration() && script.is_none() {
            return Err("INVALID_REQUEST");
        }
        let n = units.len();
        let mut forced = vec![false; n + 1];
        let mut line = 0;
        let mut readable = vec![0; n + 1];
        let mut headings = vec![false; n + 1];
        let mut paragraph = vec![false; n + 1];
        for i in 1..=n {
            readable[i] = readable[i - 1] + usize::from(chunker::readable(units[i - 1].g));
            if i == n || units[i].newline {
                let prefix: String = units[line..i].iter().take(32).map(|u| u.g).collect();
                // A trailing emoji or quote should not hide a paragraph stop.
                if script.is_some() {
                    paragraph[i] = units[line..i]
                        .iter()
                        .rev()
                        .take_while(|unit| !unit.g.chars().any(char::is_alphanumeric))
                        .any(|unit| {
                            matches!(
                                unit.g,
                                "。" | "！" | "？" | "…" | "!" | "?" | "”" | "」" | "』" | "."
                            )
                        });
                }
                if heading(&prefix) {
                    headings[line] = true;
                    // A standalone label (e.g. "作者：") needs the next line
                    // for context. Never strand it as a tiny narration request.
                    if script.is_none() || i - line > 8 || !prefix.ends_with([':', '：']) {
                        headings[i] = true;
                    }
                }
                line = i;
            }
        }
        // A heading never overrides punctuation/quote protection, nor
        // strands an unreadable line between two mandatory cuts.
        let mut last_break = 0;
        for i in 1..n {
            if headings[i]
                && units[i - 1].depth == 0
                && cut(&units, i).is_some()
                && readable[i] > readable[last_break]
                && readable[i] < readable[n]
            {
                forced[i] = true;
                last_break = i;
            }
        }
        // Shortest path on a DAG, at most 95 predecessors per endpoint.
        let mut score = vec![usize::MAX; n + 1];
        let mut prev = vec![0; n + 1];
        score[0] = 0;
        // Track a second path minimizing requests in the same bounded
        // traversal. It is used only if the preferred path exceeds the cap.
        let mut fewest = vec![(usize::MAX, usize::MAX); n + 1];
        let mut compact = vec![0; n + 1];
        let mut parts = vec![0; n + 1];
        fewest[0] = (0, 0);
        for i in 1..=n {
            if i < n && script.as_ref().is_some_and(|s| s.locked(units[i].pos)) {
                continue;
            }
            let Some(penalty) = cut(&units, i) else {
                continue;
            };
            let last = &units[i - 1];
            let penalty = if script.is_some()
                && i < n
                && !units[i].newline
                && matches!(last.g, "，" | ",")
                && matches!(
                    units[i].g,
                    "即" | "却" | "卻" | "且" | "与" | "與" | "而" | "才" | "也" | "或" | "及"
                ) {
                penalty + 1100
            } else {
                penalty
            };
            let penalty = match (&self.phrasing, units.get(i)) {
                (Some(layout), Some(u)) if layout.protect.binary_search(&u.pos).is_ok() => {
                    penalty + 8000
                }
                (Some(layout), Some(u)) if layout.prefer.binary_search(&u.pos).is_ok() => {
                    penalty.saturating_sub(1800)
                }
                _ => penalty,
            };
            let mut crossed = 0;
            for j in (0..i).rev() {
                let len = last.end - units[j].pos;
                // Check both the original text and its expanded form.
                // Counting added scalars is conservative for double-weight Han.
                let extra = script
                    .as_ref()
                    .map_or(0, |s| s.added(units[j].pos, last.end));
                if len + extra > hard || last.after - units[j].weight + extra > limit {
                    break;
                }
                if score[j] != usize::MAX && readable[j] < readable[i] {
                    let aim = target.min(limit);
                    let edge_score = 400
                        + len.abs_diff(aim).pow(2)
                        + crossed
                        + penalty
                        + if len < aim / 4 { 2400 } else { 0 };
                    let candidate = (fewest[j].0 + 1, fewest[j].1 + edge_score);
                    if candidate < fewest[i] {
                        fewest[i] = candidate;
                        compact[i] = j;
                    }
                    let value = score[j] + edge_score;
                    if value <= score[i] {
                        score[i] = value;
                        parts[i] = parts[j] + 1;
                        prev[i] = j
                    }
                }
                if units[j].newline {
                    // Engines may normalize away paragraph breaks. Give each
                    // paragraph an audible seam within the request limit.
                    crossed += match (paragraph[j], self.version.as_str()) {
                        // Two short adjacent dialogue paragraphs can each incur
                        // the penalty for short packets. Still prefer their natural seam.
                        (true, NARRATION) => 11500,
                        (true, _) => 8200,
                        _ => 800,
                    };
                }
                if forced[j] {
                    break;
                }
            }
        }
        if score[n] == usize::MAX {
            return Err("INVALID_REQUEST");
        }
        // Preserve successful compact plans (including their seed anchors).
        let prev = if legacy_compact(pos, fewest[n].0, parts[n]) {
            compact
        } else {
            prev
        };
        let mut spans = Vec::new();
        let mut end = pos;
        let mut i = n;
        while i > 0 {
            i = prev[i];
            let start = if i == 0 { 0 } else { units[i].pos };
            spans.push((start, end));
            end = start;
        }
        spans.reverse();
        // The chosen take must not move any existing packet boundaries.
        // Require a one-to-one match after all compact fallbacks.
        let mut assigned = std::collections::HashSet::new();
        for anchor in &self.cosy_seed_ranges {
            let &(start, _) = spans
                .iter()
                .find(|&&(a, b)| anchor.at(a, b).is_some())
                .ok_or("COSY_SEED_RANGE")?;
            if !assigned.insert(start) {
                return Err("COSY_SEED_RANGE");
            }
        }
        Ok(spans)
    }
}
fn scan(text: &str, rule: CountRule) -> Result<(Vec<Unit<'_>>, usize), &'static str> {
    let mut units = Vec::new();
    let (mut pos, mut weight) = (0, 0);
    let mut stack: Vec<usize> = Vec::new();
    let mut matched = Vec::new();
    let mut newline = false;
    let mut ascii_quote = false;
    for g in text.graphemes(true) {
        let end = pos + g.chars().count();
        let after = weight + chunker::count(g, &rule);
        if g.trim().is_empty() {
            newline |= g.contains(['\n', '\r']);
        } else {
            // trim() must never strip the base of a combining cluster.
            if g.trim() != g {
                return Err("INVALID_REQUEST");
            }
            let open = matches!(
                g,
                "“" | "‘" | "「" | "『" | "（" | "《" | "(" | "【" | "[" | "〈" | "{"
            ) || g == "\"" && !ascii_quote;
            let close = matches!(
                g,
                "”" | "’" | "」" | "』" | "）" | "》" | ")" | "】" | "]" | "〉" | "}"
            ) || g == "\"" && ascii_quote;
            if g == "\"" {
                ascii_quote = !ascii_quote
            }
            // Only paired delimiters create a cross-paragraph penalty.
            // A stray opener still cannot be separated from its next word.
            matched.push(false);
            if open {
                stack.push(units.len());
            } else if close {
                if let Some(start) = stack.pop() {
                    matched[start] = true;
                    matched[units.len()] = true;
                }
            }
            units.push(Unit {
                g,
                pos,
                end,
                weight,
                after,
                open,
                close,
                depth: 0,
                newline,
            });
            newline = false;
        }
        pos = end;
        weight = after;
    }

    let mut depth = 0;
    for (unit, paired) in units.iter_mut().zip(matched) {
        if paired {
            if unit.open {
                depth += 1
            } else {
                depth -= 1
            }
        }
        unit.depth = depth;
    }
    Ok((units, pos))
}

/// 在内部选择一个合法切分点，优先选择中间附近的标点。即使行首有缩进，
/// 偏移也相对于未去除空白的原文。
pub fn budget_cut(text: &str) -> Option<usize> {
    budget_cut_if(text, |_| true)
}

pub(crate) fn budget_cut_if(text: &str, allow: impl Fn(usize) -> bool) -> Option<usize> {
    let (units, _) = scan(text, CountRule::Chars).ok()?;
    let first = units.iter().position(|u| chunker::readable(u.g))?;
    let last = units.iter().rposition(|u| chunker::readable(u.g))?;
    (first + 1..=last)
        .filter(|&i| allow(units[i].pos))
        .filter_map(|i| {
            let distance = (2 * i).abs_diff(first + last + 1);
            Some((cut(&units, i)? + distance * distance * 4, units[i].pos))
        })
        .min()
        .map(|(_, pos)| pos)
}

// Recovery may subdivide a parent only at legal v1 boundaries. Coalesce
// unsafe Unicode sentence breaks without introducing any new cuts.
pub fn protect_repair(text: &str, offset: i64, ranges: &mut Vec<(i64, i64)>) {
    let end = offset + text.chars().count() as i64;
    let mut start = offset;
    let mut safe = Vec::new();
    if let Ok((units, _)) = scan(text, CountRule::Chars) {
        for &(_, to) in ranges.iter() {
            let i = units.partition_point(|u| offset + (u.pos as i64) < to);
            if i > 0
                && i < units.len()
                && offset + units[i - 1].end as i64 <= to
                && offset + units[i].pos as i64 > start
                && cut(&units, i).is_some()
            {
                // A Unicode sentence break may precede indentation.
                // Assign the entire whitespace gap to the previous leaf.
                let boundary = offset + units[i].pos as i64;
                safe.push((start, boundary));
                start = boundary;
            }
        }
    }
    safe.push((start, end));
    *ranges = safe;
}
pub fn packet_mapper(text: &str) -> impl Fn(&mut serde_json::Value) + '_ {
    let chars: Vec<_> = text.chars().collect();
    let mut offsets = vec![0];
    for c in &chars {
        offsets.push(offsets.last().unwrap() + c.len_utf16());
    }
    let scan = scan(text, CountRule::Chars).ok();
    move |row| {
        let (a, b) = spoken(
            &chars,
            row["start_char"].as_u64().unwrap() as usize,
            row["end_char"].as_u64().unwrap() as usize,
        );
        if let Some((units, _)) = &scan {
            let i = units.partition_point(|u| u.pos < b);
            if i > 0 && i < units.len() && cut(units, i).is_some_and(|p| p >= 3400) {
                row["grapheme_fallback"] = true.into();
            }
        }
        row["spoken_start_char"] = a.into();
        row["spoken_end_char"] = b.into();
        row["spoken_start_utf16"] = offsets[a].into();
        row["spoken_end_utf16"] = offsets[b].into();
    }
}
struct Unit<'a> {
    g: &'a str,
    pos: usize,
    end: usize,
    weight: usize,
    after: usize,
    open: bool,
    close: bool,
    depth: usize,
    newline: bool,
}
fn heading(s: &str) -> bool {
    [
        "标签：",
        "标签:",
        "標籤：",
        "標籤:",
        "作者：",
        "作者:",
        "书名:",
        "書名:",
        "简介:",
        "簡介:",
        "书名：",
        "書名：",
        "简介：",
        "簡介：",
    ]
    .iter()
    .any(|p| s.starts_with(p))
        || s.strip_prefix('第').is_some_and(|rest| {
            let suffix = rest.trim_start_matches(|c: char| {
                c.is_numeric() || "零〇一二三四五六七八九十百千万萬两兩".contains(c)
            });
            suffix.len() < rest.len() && suffix.starts_with(['章', '节', '節', '卷', '回'])
        })
}
fn digit(g: &str) -> bool {
    g.starts_with(char::is_numeric)
}
fn separator(g: &str) -> bool {
    matches!(g, "." | "," | "．" | ":" | "：" | "/" | "-")
}
fn cut(u: &[Unit], i: usize) -> Option<usize> {
    if i == u.len() {
        return Some(0);
    }
    let (a, b) = (&u[i - 1], &u[i]);
    if a.open
        || b.close
        || matches!(
            b.g,
            "。" | "！"
                | "？"
                | "!"
                | "?"
                | "、"
                | "；"
                | "，"
                | ","
                | ";"
                | ":"
                | "："
                | "."
                | "．"
        )
    {
        return None;
    }
    if a.end == b.pos
        && ((digit(a.g) && digit(b.g))
            || (a.g == b.g && matches!(a.g, "…" | "." | "。"))
            || (digit(a.g)
                && separator(b.g)
                && u.get(i + 1).is_some_and(|v| b.end == v.pos && digit(v.g)))
            || (digit(b.g)
                && separator(a.g)
                && i > 1
                && u[i - 2].end == a.pos
                && digit(u[i - 2].g)))
    {
        return None;
    }
    let base = if b.newline {
        0
    } else if a.close {
        100
    } else {
        match a.g {
            "。" | "！" | "？" | "!" | "?" | "…" | "." => 180,
            "；" | ";" => 550,
            "，" | "," | "、" | "：" | ":" => 950,
            _ => 3400,
        }
    };
    Some(base + if a.depth > 0 { 1700 } else { 0 })
}

// Published offsets always refer to the unexpanded original revision.
// Phoneme tokens sent to the synthesizer are not revision characters.
pub fn spoken(chars: &[char], start: usize, end: usize) -> (usize, usize) {
    let mut a = start;
    let mut b = end;
    while a < b && chars[a].is_whitespace() {
        a += 1
    }
    while b > a && chars[b - 1].is_whitespace() {
        b -= 1
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy(model: &str) -> Policy {
        Policy {
            version: VERSION.into(),
            model: model.into(),
            chunk_chars: 240,
            max_input_chars: 4000,
            rule: CountRule::Chars,
            cosy_readings: None,
            cosy_seed: None,
            cosy_seed_ranges: vec![],
            phrasing: None,
            qwen_simplify: false,
            qwen_clock: false,
        }
    }

    #[test]
    fn qwen_spelling_is_frozen_and_never_moves_book_offsets() {
        let source = "她推開窗戶，望著遠方的山與海。";
        let mut p = policy("qwen3-tts");
        p.version = NARRATION.into();
        let old = serde_json::to_string(&p).unwrap();
        assert!(!old.contains("qwen_simplify"));
        let frozen: Policy = serde_json::from_str(&old).unwrap();
        let n = source.chars().count();
        let s = frozen.script(source).unwrap();
        assert_eq!(frozen.synthesis(&s, 0, n).unwrap(), source);
        p.qwen_simplify = true;
        assert!(p.supports("qwen3-tts"));
        assert_eq!(p.plan(source).unwrap(), frozen.plan(source).unwrap());
        let copy = p.synthesis(&s, 0, n).unwrap();
        assert_eq!(copy, "她推开窗户，望着远方的山与海。");
        assert_eq!(copy.len(), source.len());
        assert_eq!(copy.chars().count(), n);
        assert_eq!(s.packet(0, n), Some(source));
        p.version = VERSION.into();
        assert!(!p.supports("qwen3-tts"));
        p.version = NARRATION.into();
        p.model = "omnivoice".into();
        assert!(!p.supports("omnivoice"));
        assert_eq!(p.synthesis(&s, 0, n).unwrap(), source);
    }

    #[test]
    fn qwen_clock_respects_old_jobs_source_offsets_and_packet_limits() {
        let source = "他將於19:30發車。";
        let n = source.chars().count();
        let mut p = policy("qwen3-tts");
        p.version = NARRATION.into();
        p.qwen_simplify = true;
        let raw = serde_json::to_string(&p).unwrap();
        assert!(!raw.contains("qwen_clock"));
        let frozen: Policy = serde_json::from_str(&raw).unwrap();
        let s = frozen.script(source).unwrap();
        assert_eq!(frozen.synthesis(&s, 0, n).unwrap(), "他将于19:30发车。");
        p.qwen_clock = true;
        assert_eq!(p.plan(source).unwrap(), frozen.plan(source).unwrap());
        assert_eq!(p.synthesis(&s, 0, n).unwrap(), "他将于十九点三十分发车。");
        assert_eq!(s.packet(0, n), Some(source));
        p.chunk_chars = n;
        assert_eq!(p.synthesis(&s, 0, n).unwrap(), "他将于19:30发车。");
        p.qwen_simplify = false;
        p.model = "omnivoice".into();
        assert!(!p.supports("omnivoice"));
        assert_eq!(p.synthesis(&s, 0, n).unwrap(), source);
    }

    #[test]
    fn qwen_spelling_skips_isolated_variants_and_preserves_phrases() {
        for text in [
            "hello",
            "春雨落在屋檐上。",
            "只有一個字。",
            "請讓我看圖\u{fe00}。",
        ] {
            assert!(script::simplified_copy(text).is_none());
        }
        assert_eq!(
            script::simplified_copy("乾隆年間的著作，記著 12 條規矩。").as_deref(),
            Some("乾隆年间的著作，记着 12 条规矩。")
        );
    }

    #[test]
    fn shared_narration_preserves_text_and_rejects_native_controls() {
        let source = "夜色渐深，守将已有降齐之心。\n\n屋檐下的灯笼在风中晃动。";
        for model in [
            "qwen3-tts",
            "omnivoice",
            "moss-tts-nano",
            "indextts2",
            "voxcpm2",
            "new-engine",
        ] {
            let mut p = policy(model);
            p.version = NARRATION.into();
            assert!(p.narration() && p.supports(model));
            let spans = p.plan(source).unwrap();
            assert_eq!(spans.len(), 2, "{model}");
            let s = p.script(source).unwrap();
            let text = spans
                .iter()
                .map(|&(a, b)| s.synthesis(a, b).unwrap())
                .collect::<String>();
            assert_eq!(text, source.replace('\n', ""));
            assert!(spans
                .iter()
                .all(|&(a, b)| p.fits(&s.synthesis(a, b).unwrap())));
            p.cosy_readings = Some("降齐 xiang2 -".into());
            assert!(!p.supports(model));
            assert!(p.script(source).is_none());
            p.cosy_readings = None;
            p.cosy_seed = Some(0);
            assert!(!p.supports(model));
        }
        let mut english = policy("kittentts");
        english.version = NARRATION.into();
        assert!(!english.supports("kittentts"));
    }

    #[test]
    fn soft_hints_move_a_real_packet_boundary_without_rewriting_the_source() {
        let text = "他把钥匙放在窗台上。我没说话。院子里的灯已经熄灭。";
        for model in ["qwen3-tts", "omnivoice", "indextts2", "cosyvoice"] {
            let mut p = policy(model);
            p.version = if model == "cosyvoice" {
                COSY_NARRATION
            } else {
                NARRATION
            }
            .into();
            p.chunk_chars = 16;
            for at in [10, 15] {
                p.phrasing = Some(Phrasing {
                    protect: vec![],
                    prefer: vec![at],
                });
                let spans = p.plan(text).unwrap();
                assert_eq!(spans, vec![(0, at), (at, 25)]);
                let script = p.script(text).unwrap();
                let joined = spans
                    .into_iter()
                    .map(|(a, b)| script.packet(a, b).unwrap())
                    .collect::<String>();
                assert_eq!(joined, text);
            }
        }
    }

    #[test]
    fn generic_semantic_boundaries_cannot_create_unsafe_cuts() {
        let mut p = policy("qwen3-tts");
        p.version = NARRATION.into();
        p.chunk_chars = 9;
        let source = "总金额是123.45元，已经结清。";
        p.phrasing = Some(Phrasing {
            protect: vec![3],
            prefer: vec![5, 6, 7, 8],
        });
        let s = p.script(source).unwrap();
        assert!(!p.can_split(&s, 3));
        assert!(p
            .plan(source)
            .unwrap()
            .iter()
            .all(|&(_, b)| !(5..10).contains(&b)));
        assert_eq!(s.packet(4, 10), Some("123.45"));
        p.phrasing.as_mut().unwrap().prefer.push(0);
        assert!(!p.supports("qwen3-tts"));
    }

    #[test]
    fn long_cosy_seed_uses_revision_coordinates_after_the_reading_window() {
        let mut p = policy("cosyvoice");
        p.version = COSY_NARRATION.into();
        let text = format!("{}远山", "春".repeat(12396));
        let plain = p.plan(&text).unwrap();
        p.cosy_seed_ranges = cosy::seed_ranges(&text, "27 远山").unwrap();
        let spans = p.plan(&text).unwrap();
        assert_eq!(spans, plain);
        let &(start, end) = spans.last().unwrap();
        assert!(start > READING_WINDOW);
        assert_eq!(p.seed_for(start, end), Some(27));
        assert_eq!(p.seed_for(0, spans[0].1), None);
    }

    #[test]
    fn chosen_takes_use_unique_revision_ranges_without_changing_boundaries() {
        let text = "🌙清晨的河面笼罩着一层薄雾。\r\n\r\n远处还有几只小船，正在慢慢靠岸。";
        let mut p = policy("cosyvoice");
        p.version = COSY_NARRATION.into();
        p.cosy_seed = Some(7);
        let spans = p.plan(text).unwrap();
        assert_eq!(spans.len(), 2);
        let (a, b) = spans[0];
        let (c, d) = spans[1];
        p.cosy_seed_ranges = cosy::seed_ranges(text, "0   几只小船").unwrap();
        assert_eq!(p.plan(text).unwrap(), spans);
        assert_eq!(p.seed_for(a, b), Some(7));
        assert_eq!(p.seed_for(c, d), Some(0));
        let encoded = serde_json::to_string(&p).unwrap();
        assert!(!encoded.contains("小船"));
        let mut thawed: Policy = serde_json::from_str(&encoded).unwrap();
        assert_eq!(thawed.seed_for(c, d), Some(0));
        thawed.version = VERSION.into();
        thawed.cosy_seed = None;
        assert!(!thawed.supports("cosyvoice"));
        p.cosy_seed_ranges = cosy::seed_ranges(text, "42 清晨\n0 薄雾").unwrap();
        assert_eq!(p.plan(text).unwrap_err(), "COSY_SEED_RANGE");
        let mut narrow = policy("cosyvoice");
        narrow.version = COSY_NARRATION.into();
        narrow.chunk_chars = 8;
        let line = "山中落雨，湖面涨水，远处不见小船。";
        narrow.cosy_seed_ranges = cosy::seed_ranges(line, "7 中落雨，湖面涨水，远处").unwrap();
        assert_eq!(narrow.plan(line).unwrap_err(), "COSY_SEED_RANGE");
    }

    #[test]
    fn seed_locators_reject_ambiguous_and_malformed_text() {
        for bad in [
            "",
            "42",
            "2 哈哈",
            "7 未提到",
            "-1 笑",
            "1.2 笑",
            "0 枝",
            "7 ，",
            "2147483648 笑",
            "7 树\t枝",
        ] {
            assert!(
                cosy::seed_ranges("哈哈哈，笑弯了树枝\u{fe00}。", bad).is_none(),
                "{bad}"
            );
        }
        let text = "🌙看树枝\u{fe00}，又看树。";
        let ranges = cosy::seed_ranges(text, " 2147483647 树枝\u{fe00}\n\n 0 又看树 ").unwrap();
        assert_eq!(ranges[0].at(2, 5), Some(2147483647));
        assert_eq!(ranges[1].at(6, 9), Some(0));
        assert!(cosy::seed_ranges("一", &"42 一\n".repeat(33)).is_none());
    }

    #[test]
    fn mixed_structures_and_original_mapping() {
        let text = format!(
            " \r\n標籤：霜 海  星\r\n\r\n第12章 微光\n{}  ",
            "她说：「听『雾笛……』再看窗，灯亮了！」👩‍🚀e\u{301}船号12,345.67。".repeat(31)
        );
        let chars: Vec<_> = text.chars().collect();
        let utf: Vec<_> = text.encode_utf16().collect();
        for (model, limits) in [
            ("cosyvoice", (65, 95)),
            ("qwen3-tts", (60, 90)),
            ("omnivoice", (60, 85)),
            ("moss-tts-nano", (50, 65)),
        ] {
            let p = policy(model);
            assert_eq!(p.limits(), Some(limits));
            let spans = p.plan(&text).unwrap();
            let mut map: Vec<_> = spans
                .iter()
                .map(|(a, b)| serde_json::json!({"start_char":a,"end_char":b}))
                .collect();
            map.iter_mut().for_each(packet_mapper(&text));
            let mut restored = String::new();
            for (i, (a, b)) in spans.into_iter().enumerate() {
                assert_eq!(a, restored.chars().count());
                let raw: String = chars[a..b].iter().collect();
                restored.push_str(&raw);
                let packet = raw.trim();
                assert!(p.fits(packet));
                if i == 0 {
                    assert_eq!(packet, "標籤：霜 海  星")
                }
                if i == 1 {
                    assert_eq!(packet, "第12章 微光")
                }
                assert!(!packet.starts_with(['」', '』', '\u{301}', '\u{200d}']));
                assert!(!packet.ends_with(['「', '『', '\u{200d}']));
                let from = map[i]["spoken_start_utf16"].as_u64().unwrap() as usize;
                let to = map[i]["spoken_end_utf16"].as_u64().unwrap() as usize;
                assert_eq!(String::from_utf16(&utf[from..to]).unwrap(), packet);
            }
            assert_eq!(restored, text);
        }
    }
    #[test]
    fn tag_punctuation_experiment_is_separate_from_v1() {
        let text = "标签：微光  海岸";
        let p = policy("cosyvoice");
        let spans = p.plan(text).unwrap();
        let chars: Vec<_> = text.chars().collect();
        let (a, b) = spoken(&chars, spans[0].0, spans[0].1);
        assert_eq!(chars[a..b].iter().collect::<String>(), text);
        // Offline single-variable comparison only. A replacement separator
        // projects to the entire run of spaces, never an adjacent label.
        let mut trial = String::new();
        let mut origins = Vec::new();
        let mut i = 0;
        while i < b {
            let start = i;
            if chars[i] == ' ' {
                while i < b && chars[i] == ' ' {
                    i += 1
                }
                trial.push('、');
            } else {
                trial.push(chars[i]);
                i += 1
            }
            origins.push((start, i));
        }
        assert_eq!(trial, "标签：微光、海岸");
        assert_eq!(origins[5], (5, 7));
    }
    #[test]
    fn capacity_fallback_keeps_every_feasible_model_and_source_limit() {
        for model in ["cosyvoice", "qwen3-tts", "omnivoice", "moss-tts-nano"] {
            let mut p = policy(model);
            let (aim, hard) = p.limits().unwrap();
            for len in [
                aim * 128,
                (hard + aim) * 64,
                hard * 128 - 1,
                hard * 128,
                hard * 128 + 1,
                11500,
            ] {
                let result = p.plan(&"松".repeat(len));
                assert!(result.is_ok(), "{model} {len}");
                if let Ok(spans) = result {
                    assert_eq!(spans.len() <= 128, len <= hard * 128);
                    assert_eq!(spans.last().unwrap().1, len);
                    assert!(spans.iter().all(|(a, b)| b - a <= hard));
                }
            }
            p.rule = CountRule::CjkDouble;
            p.chunk_chars = 2 * aim + 1;
            assert_eq!(p.plan(&"岩".repeat(aim * 128)).unwrap().len(), 128);
            assert!(p.plan(&"岩".repeat(aim * 128 + 1)).unwrap().len() > 128);
            assert!(p.plan(&"岩".repeat(aim * 512 + 1)).unwrap().len() > 512);
        }
    }

    #[test]
    fn headings_yield_to_protected_cuts_and_packets_are_readable() {
        let mut p = policy("cosyvoice");
        for label in ["书名:", "書名:", "简介:", "簡介:", "書名：", "简介："] {
            assert_eq!(p.plan(&format!("风\n{label}北桥\n霜")).unwrap().len(), 3);
        }
        for text in [
            "第1章「\n雪」",
            "晚风（\n第2章 海）",
            "第3章 月\n】天亮",
            "第4章\n：晨光",
            "“未完\n第5章【\n风】\n。”",
            "。\n第6章\n！",
            "第7章\n。\n第8章",
        ] {
            let chars: Vec<_> = text.chars().collect();
            for (a, b) in p.plan(text).unwrap() {
                let raw: String = chars[a..b].iter().collect();
                let packet = raw.trim();
                assert!(chunker::readable(packet));
                assert!(!packet.ends_with(['「', '（', '【']));
                assert!(!packet.starts_with(['】', '：']));
            }
        }
        assert_eq!(p.plan("“河口\n第九章 夜航\n风”").unwrap().len(), 1);
        assert_eq!(p.plan("“未合\n第九章 夜航\n风").unwrap().len(), 3);
        p.chunk_chars = 3;
        assert_eq!(p.plan("12，34，56").unwrap().len(), 3);
        assert!(p.plan("１２３４").is_err());
        assert!(p.plan("12.3").is_err());
        assert_eq!(p.plan("12，\n34").unwrap().len(), 2);
        assert!(p.plan("1，2，3，4，5，6，7").is_ok());
        let mut ranges = vec![(10, 14), (14, 20)];
        protect_repair("松。\r\n　　树。  ", 10, &mut ranges);
        assert_eq!(ranges, [(10, 16), (16, 20)]);
    }

    #[test]
    fn cosy_budget_counts_pronunciation_expansion_and_protects_a_whole_phrase() {
        let mut p = policy("cosyvoice");
        p.cosy_readings = Some("长安 chang2 -".into());
        assert!(!p.supports("cosyvoice"));
        p.version = COSY_NARRATION.into();
        let text = "🪷初春来到了长安，长安街上又飘着细雨。".repeat(20);
        for rule in [CountRule::Chars, CountRule::CjkDouble] {
            p.rule = rule;
            p.chunk_chars = 28;
            let script = p.script(&text).unwrap();
            let spans = p.plan(&text).unwrap();
            let mut cursor = 0;
            let mut rebuilt = String::new();
            for (a, b) in spans {
                assert_eq!(cursor, a);
                assert!(!script.locked(b));
                let packet = script.packet(a, b).unwrap();
                assert!(p.fits(packet.trim()));
                rebuilt.push_str(packet);
                cursor = b;
            }
            assert_eq!(cursor, text.chars().count());
            assert_eq!(rebuilt, text.replace("长安", "[ch][áng]安"));
        }
        p.chunk_chars = 4;
        assert!(p.plan("长安").is_err());
        p.model = "qwen3-tts".into();
        assert!(!p.supports("qwen3-tts"));
        assert!(p.plan("柳树").is_err());
    }

    #[test]
    fn cosy_labels_parallel_lines_and_fallback_keep_the_revision() {
        let mut p = policy("cosyvoice");
        p.version = COSY_NARRATION.into();
        let a = "简介：\n遥远的海边有一座安静的小城。\n\n";
        let b = "一位旅人背着背包沿着小路走来。";
        let size = a.chars().count();
        let text = format!("{a}{b}");
        assert_eq!(
            p.plan(&text).unwrap(),
            [(0, size), (size, text.chars().count())]
        );
        let long = "每年冬至都能看见一群白鸟飞向远方。\n".repeat(180);
        let spans = p.plan(&long).unwrap();
        assert!(!spans.is_empty());
        assert_eq!(spans.last().unwrap().1, long.chars().count());
        let v1 = policy("cosyvoice");
        let snapshot = serde_json::to_value(&v1).unwrap();
        assert!(snapshot.get("cosy_readings").is_none());
        assert!(snapshot.get("cosy_seed").is_none());
        assert!(snapshot.get("cosy_seed_ranges").is_none());
        let thawed: Policy = serde_json::from_value(snapshot).unwrap();
        assert_eq!(v1.plan(&text), thawed.plan(&text));
        assert!(thawed.script(&text).is_none());
    }

    #[test]
    fn full_library_revision_reconstructs_without_an_audio_ceiling() {
        let mut p = policy("cosyvoice");
        p.version = COSY_NARRATION.into();
        for n in [45_057, 48_641, 60_000, 60_801, 500_000] {
            let source = "海".repeat(n);
            let spans = p.plan(&source).unwrap();
            assert!(spans.len() > 512);
            let mut cursor = 0;
            for (a, b) in spans {
                assert_eq!(cursor, a);
                assert!((1..=88).contains(&(b - a)));
                cursor = b;
            }
            assert_eq!(cursor, n);
        }
    }
    #[test]
    fn limits_and_repair_cuts() {
        let mut p = policy("omnivoice");
        assert!(p.plan(&"星".repeat(6000)).unwrap().len() <= 128);
        assert!(p.plan(&"星".repeat(48_641)).is_ok());
        assert!(p.plan(&"航".repeat(11000)).unwrap().len() > 128);
        assert!(p.plan("\n\r\n ").is_err());
        p.rule = CountRule::CjkDouble;
        p.max_input_chars = 11;
        for (a, b) in p.plan(&"霜".repeat(120)).unwrap() {
            assert!(b - a <= 5)
        }
        p.chunk_chars = 4;
        for s in [
            "12345",
            "12.34",
            "👩‍🚀👨‍🌾12345",
            "3,456",
            "……………",
            "e\u{301}\u{301}\u{301}\u{301}",
        ] {
            assert!(p.plan(s).is_err())
        }
        assert!(policy("omnivoice-extra").plan("甲").is_err());
        let mut ranges = (0..11).map(|i| (i, i + 1)).collect();
        protect_repair("「花。」12.34……", 0, &mut ranges);
        assert!(ranges.contains(&(4, 9)));
        assert!(ranges.contains(&(9, 11)));
    }
}
