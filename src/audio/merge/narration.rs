//! 按需为长度受限的普通话朗读片段调整停顿。
//! 模块内的索引都指向解码后的 24 kHz 单声道小端有符号 16 位音频。
//! 不得把估算的字符位置作为逐字时间戳发布。
use std::ops::Range;

const FRAME: usize = 240 * 2; // 10 ms
const FADE: usize = 120; // 5 ms in samples
pub(super) const MAX_BYTES: usize = 60 * 100 * FRAME;

#[derive(Default)]
pub(super) struct Cadence {
    // Minimum combined silence at the next seam, and silence already present.
    previous: Option<(usize, usize)>,
}

fn join_minimum(text: &str) -> usize {
    let last = text.trim_end();
    if last.ends_with(['.', '·', '*', '＊'])
        && last.lines().next_back().is_some_and(|s| {
            s.trim()
                .chars()
                .all(|c| matches!(c, '.' | '·' | '*' | '＊'))
        })
    {
        62
    } else if text[last.len()..].contains(['\n', '\r']) {
        40
    } else if last
        .trim_end_matches(['”', '’', '」', '』', '"'])
        .ends_with(['。', '？', '！', '!', '?'])
    {
        36
    } else if last.ends_with(['，', ',', '；', '：', ';', ':']) {
        24
    } else {
        0
    }
}

// Conservative text model. No assumed syllable count for Latin words,
// digits, symbols or reading instructions. An unknown packet passes through.
fn punctuation(text: &str) -> Option<(usize, Vec<(usize, char)>)> {
    let mut count = 0;
    let mut marks = Vec::new();
    for c in text.trim().chars() {
        if matches!(c,'\u{3400}'..='\u{4dbf}'|'\u{4e00}'..='\u{9fff}'|'\u{20000}'..='\u{323af}') {
            count += 1;
        } else if c.is_whitespace()
            || c.is_ascii_punctuation()
            || matches!(
                c,
                '，' | '。'
                    | '、'
                    | '？'
                    | '！'
                    | '；'
                    | '：'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '…'
                    | '—'
                    | '（'
                    | '）'
                    | '《'
                    | '》'
                    | '「'
                    | '」'
                    | '·'
            )
        {
            if count > 0 {
                marks.push((count, c));
            }
        } else {
            return None;
        }
    }
    marks.retain(|&(i, _)| i < count);
    (12..=95).contains(&count).then_some((count, marks))
}

fn guard(c: char) -> f64 {
    if matches!(
        c,
        '。' | '！' | '？' | '!' | '?' | '\n' | '\r' | '…' | '；' | ';' | '—'
    ) {
        3.5
    } else {
        1.55
    }
}

fn sample(pair: &[u8]) -> i16 {
    i16::from_le_bytes([pair[0], pair[1]])
}

struct Frame {
    energy: u64,
    peak: u16,
}
fn levels(pcm: &[u8]) -> Vec<Frame> {
    pcm.chunks_exact(FRAME)
        .map(|frame| {
            let mut f = Frame { energy: 0, peak: 0 };
            for pair in frame.chunks_exact(2) {
                let a = sample(pair).unsigned_abs();
                f.energy += u64::from(a) * u64::from(a);
                f.peak = f.peak.max(a);
            }
            f
        })
        .collect()
}

fn gaps(frames: &[Frame], threshold: u64) -> Vec<Range<usize>> {
    let mut runs = Vec::<Range<usize>>::new();
    for (i, f) in frames.iter().enumerate() {
        if f.energy >= threshold {
            continue;
        }
        // Bridge isolated noise only for locating the pause. The excision
        // itself must still pass the independent peak and energy tests.
        if let Some(last) = runs.last_mut().filter(|r| i <= r.end + 2) {
            last.end = i + 1
        } else {
            runs.push(i..i + 1)
        }
    }
    runs.retain(|r| r.len() >= 10 || r.start == 0 || r.end == frames.len());
    runs
}

// Only a simple opening statement followed directly by narration on the
// same line. Require a matching quote and four Han characters on each
// side. Keep questions, nested dialogue and scene changes untouched.
fn dialogue_end(text: &str, count: usize, marks: &[(usize, char)]) -> Option<usize> {
    let close = match text.trim_start().chars().next()? {
        '“' => '”',
        '「' => '」',
        _ => return None,
    };
    let mut comma = 0;
    for (n, &(at, mark)) in marks.iter().enumerate() {
        if matches!(mark, '，' | ',' | '、') {
            comma = at;
            continue;
        }
        return (mark == '。'
            && at >= 4
            && at >= comma + 2
            && count >= at + 4
            && marks.get(n + 1) == Some(&(at, close))
            && marks.get(n + 2).is_none_or(|&(next, _)| next >= at + 4))
        .then_some(at);
    }
    None
}

// A sequence of unusually long comma pauses can make one clause sound
// like several paragraphs. Keep variation in the remaining pause. Protect
// ambiguous punctuation, dialogue, ellipses and intentional scene breaks.
fn excess_pause(
    len: usize,
    at: f64,
    count: usize,
    marks: &[(usize, char)],
    repeated: bool,
) -> usize {
    if marks.is_empty() || !(47..=120).contains(&len) {
        return 0;
    }
    let mut nearest = f64::INFINITY;
    let mut kind = None;
    for &(i, c) in marks {
        let distance = (i as f64 - at).abs();
        nearest = nearest.min(distance);
        if distance <= 3.5 {
            let mark = match c {
                '，' | ',' | '、' => '，',
                '。' => '。',
                _ => return 0,
            };
            if kind.replace(mark).is_some_and(|previous| previous != mark) {
                return 0;
            }
        }
    }
    let keep = match kind {
        Some('，') if nearest <= 1.8 && repeated && len >= 58 => 44 + (len - 58) / 5,
        Some('，') if nearest <= 1.8 && len >= 62 => 51 + (len - 62) / 5,
        Some('。') if nearest <= 2.2 && len >= 80 => 63 + (len - 80) / 5,
        None if nearest > 4.0 && at >= 4.0 && count as f64 - at >= 4.0 && len <= 70 => {
            27 + (len - 47) / 3
        }
        _ => return 0,
    };
    (len - keep).min(48)
}

// Search the quiet core, preserving at least 80 ms on both sides. A
// transient can divide an apparent gap. Never cut across it or its fade.
fn quiet_core(frames: &[Frame], threshold: u64, excess: usize) -> Option<Range<usize>> {
    if excess < 5 || frames.len() < 22 {
        return None;
    }
    let mut best = 0..0;
    let mut energy = 0;
    let mut minimum = u64::MAX;
    let mut start = 8;
    for end in 8..frames.len() - 8 {
        let f = &frames[end];
        if f.energy >= threshold.min(100 * 100 * 240) || f.peak > 660 {
            start = end + 1;
            energy = 0;
            continue;
        }
        energy += f.energy;
        if end - start > excess {
            energy -= frames[start].energy;
            start += 1;
        }
        // The last frame is reserved for blending.
        let size = end - start;
        if size > best.len() || (size == best.len() && energy < minimum) {
            best = start..end;
            minimum = energy;
        }
    }
    (best.len() >= 5).then_some(best)
}

fn cuts(text: &str, frames: &[Frame], runs: &[Range<usize>], threshold: u64) -> Vec<Range<usize>> {
    let Some((count, marks)) = punctuation(text) else {
        return vec![];
    };
    let active = frames.len() - runs.iter().map(Range::len).sum::<usize>();
    // Reject dubious alignments, including silence, music and truncated output.
    if !(count * 11..=count * 32).contains(&active) {
        return vec![];
    }
    let mut quiet = 0;
    let positions: Vec<_> = runs
        .iter()
        .map(|gap| {
            let pos = gap.start - quiet;
            quiet += gap.len();
            pos
        })
        .collect();
    let predicted = |i: usize| positions[i] as f64 * count as f64 / active as f64;
    let island = |i: usize| runs[i].start - if i == 0 { 0 } else { runs[i - 1].end };
    let dialogue_pause = dialogue_end(text, count, &marks).and_then(|at| {
        let mut possible = (0..runs.len())
            .filter(|&i| runs[i].len() >= 35 && (predicted(i) - at as f64).abs() <= 1.25);
        let i = possible.next()?;
        possible.next().is_none().then_some(i)
    });
    let mut protected = vec![false; runs.len()];
    // Keep the most plausible pause for each mark even if the local tempo
    // drifts. Longer silences are likelier at a punctuation boundary.
    for &(at, c) in &marks {
        let width = guard(c);
        let mut best = (f64::INFINITY, 0);
        for (i, gap) in runs.iter().enumerate() {
            if positions[i] == 0 || positions[i] == active {
                continue;
            }
            let distance = (predicted(i) - at as f64).abs();
            if distance <= width
                || (island(i) > 30 && distance <= if gap.len() >= 30 { 3.25 } else { 2.1 })
            {
                protected[i] = true;
            }
            let score = distance - gap.len().min(50) as f64 / 20.;
            if distance <= 3.5 && score < best.0 {
                best = (score, i);
            }
        }
        if best.0.is_finite() {
            protected[best.1] = true;
        }
    }
    let mut candidates = Vec::new();
    let mut edits = Vec::new();
    let repeated = runs
        .iter()
        .filter(|r| r.start > 0 && r.end < frames.len() && r.len() >= 58)
        .count()
        >= 3;
    for (i, gap) in runs.iter().enumerate() {
        let spoken = positions[i];
        if gap.len() > 46 && spoken >= 35 && active - spoken >= 35 {
            let excess = if dialogue_pause == Some(i) && (80..=105).contains(&gap.len()) {
                // Keep at least 580 ms at a speaker change. Shorten only
                // the quiet core, by no more than 260 ms.
                (gap.len() - 58).min(26)
            } else {
                excess_pause(gap.len(), predicted(i), count, &marks, repeated)
            };
            if let Some(core) = quiet_core(&frames[gap.clone()], threshold, excess) {
                edits.push((gap.start + core.start) * FRAME..(gap.start + core.end) * FRAME);
            }
            continue;
        }
        if protected[i]
            || !(16..=46).contains(&gap.len())
            || spoken < 12
            || active - spoken < 12
            || count as f64 - predicted(i) < 1.4
        {
            continue;
        }
        candidates.push(i);
    }
    // A sparse break between two stretches of continuous speech is often
    // prosodic. Do not treat it like a cluster of model hesitations.
    let sparse = candidates.len() <= 2;
    for i in candidates {
        let gap = &runs[i];
        let after = runs.get(i + 1).map_or(frames.len(), |r| r.start) - gap.end;
        let shortest = island(i).min(after);
        let keep = if sparse && shortest >= 70 {
            gap.len().min(24)
        } else if shortest <= 30 {
            7
        } else {
            5 + gap.len() * 21 / 100
        };
        if keep == gap.len() {
            continue;
        }
        let a = gap.start + keep / 2;
        let b = gap.end - (keep - keep / 2);
        if frames[a - 1..=b]
            .iter()
            .all(|f| f.peak <= 950 && f.energy < threshold)
        {
            edits.push(a * FRAME..b * FRAME)
        }
    }
    edits.sort_unstable_by_key(|e| e.start);
    edits
}

fn blend(pcm: &mut [u8], start: usize, end: usize) {
    for n in 0..FADE {
        let a = start + n * 2;
        let b = end + n * 2;
        let x = i32::from(sample(&pcm[a..]));
        let y = i32::from(sample(&pcm[b..]));
        let t = n as i32;
        let mixed = ((x * (FADE as i32 - 1 - t) + y * t) / (FADE as i32 - 1)) as i16;
        pcm[a..a + 2].copy_from_slice(&mixed.to_le_bytes());
    }
}

// A brief click or a breath can divide the preroll in two. Count the whole
// interval when deciding whether a seam needs padding, but never cross that
// sound when removing samples. Sustained speech ends a run in gaps().
fn preroll(frames: &[Frame], runs: &[Range<usize>], threshold: u64) -> usize {
    let leading = frames.iter().take_while(|f| f.energy < threshold).count();
    let Some(run) = runs.first().filter(|g| g.start == 0 && g.end <= 150) else {
        return leading;
    };
    let mut noise = frames[run.clone()].iter().filter(|f| f.energy >= threshold);
    if noise.clone().take(5).count() < 5 && noise.all(|f| f.peak <= 3600) {
        run.end
    } else {
        leading
    }
}

// Leave at least 40 ms after a transient and 80 ms before the next one.
// Only one continuous low-energy interval can be shortened at a seam.
fn quiet_prefix_edit(
    frames: &[Frame],
    safe: impl Fn(&Frame) -> bool,
    trimmed: usize,
    excess: usize,
) -> Option<Range<usize>> {
    if excess == 0 || frames.len() < trimmed + 13 {
        return None;
    }
    let mut start = trimmed;
    let mut best = trimmed..trimmed;
    for i in (trimmed..frames.len())
        .filter(|&i| !safe(&frames[i]))
        .chain(std::iter::once(frames.len()))
    {
        if i - start > best.len() {
            best = start..i;
        }
        start = i + 1;
    }
    let remove = excess.min(best.len().saturating_sub(12));
    let from = best.start + 4;
    (remove > 0).then_some(from * FRAME..(from + remove) * FRAME)
}

impl Cadence {
    pub(super) fn shape(&mut self, text: &str, pcm: &mut Vec<u8>) {
        let previous = self.previous.take();
        if pcm.len() < 20 * FRAME || pcm.len() > MAX_BYTES || !pcm.len().is_multiple_of(2) {
            return;
        }
        let frames = levels(pcm);
        let mut energies: Vec<_> = frames.iter().map(|f| f.energy).collect();
        let index = energies.len() * 9 / 10;
        let reference = *energies.select_nth_unstable(index).1;
        // -30 dB relative to this packet, with an absolute ceiling near
        // -43 dBFS. Never remove a frame solely because its neighbours are loud.
        let threshold = (reference * 32 * 32 / 1_000_000).min(225 * 225 * 240);
        if threshold < 20 * 20 * 240 {
            return;
        }
        let runs = gaps(&frames, threshold);
        let leading = preroll(&frames, &runs, threshold);
        let trailing = frames
            .iter()
            .rev()
            .take_while(|f| f.energy < threshold)
            .count();
        self.previous = Some((join_minimum(text), trailing));
        let (extra, trim, prefix) = previous.map_or((0, 0, None), |(minimum, tail)| {
            let existing = tail + leading;
            let maximum = match minimum {
                62 => 90,
                40 | 36 => 51,
                24 => 47,
                _ => 24,
            };
            // Long synthesis preroll can stack on top of a natural ending.
            // Only shorten a contiguous quiet prefix, leaving an 80 ms guard.
            let safe = |f: &Frame| f.energy < threshold.min(125 * 125 * 240) && f.peak <= 880;
            let first = frames.iter().take_while(|f| safe(f)).count();
            let excess = existing.saturating_sub(maximum);
            let trim = excess.min(first.saturating_sub(8));
            (
                minimum.saturating_sub(existing),
                trim,
                quiet_prefix_edit(&frames[..leading], safe, trim, excess - trim),
            )
        });
        let mut edits = cuts(text, &frames, &runs, threshold);
        if let Some(edit) = prefix {
            edits.insert(0, edit);
        }
        if extra == 0 && trim == 0 && edits.is_empty() {
            return;
        }
        let mut from = trim * FRAME;
        let mut to = 0;
        for e in edits {
            blend(pcm, e.start, e.end);
            let through = e.start + 2 * FADE;
            pcm.copy_within(from..through, to);
            to += through - from;
            from = e.end + 2 * FADE;
        }
        let n = pcm.len() - from;
        pcm.copy_within(from.., to);
        pcm.truncate(to + n);
        if extra > 0 {
            let len = pcm.len();
            pcm.resize(len + extra * FRAME, 0);
            pcm.copy_within(..len, extra * FRAME);
            pcm[..extra * FRAME].fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TEXT: &str = "北方一座安静小城里住着一群热爱音乐的人。";
    fn signal(parts: &[(usize, i16)]) -> Vec<u8> {
        let mut out = Vec::new();
        for &(frames, level) in parts {
            for _ in 0..frames * FRAME / 2 {
                out.extend_from_slice(&level.to_le_bytes())
            }
        }
        out
    }

    #[test]
    fn only_quiet_interiors_are_removed_and_adjacent_pcm_is_exact() {
        let mut data = signal(&[(18, 4000), (36, 0), (150, -4200), (24, 1), (190, 3000)]);
        let mut state = Cadence::default();
        state.shape(TEXT, &mut data);
        let expected = signal(&[(18, 4000), (7, 0), (150, -4200), (24, 1), (190, 3000)]);
        assert_eq!(data.len(), expected.len());
        assert!(data == expected);
    }

    #[test]
    fn an_isolated_phrase_break_is_preserved_but_a_cluster_is_shortened() {
        let mut single = signal(&[(175, 3500), (23, 2), (172, 3500)]);
        let copy = single.clone();
        Cadence::default().shape(TEXT, &mut single);
        assert!(single == copy);
        let mut long = signal(&[(172, 3500), (40, 0), (175, 3500)]);
        Cadence::default().shape(TEXT, &mut long);
        assert_eq!(long.len() / FRAME, 172 + 24 + 175);
        let mut cluster = signal(&[
            (95, 3500),
            (26, 0),
            (98, 3500),
            (27, 0),
            (73, 3500),
            (33, 0),
            (90, 3500),
        ]);
        Cadence::default().shape(TEXT, &mut cluster);
        assert_eq!(cluster.len() / FRAME, 95 + 10 + 98 + 10 + 73 + 11 + 90);
    }

    #[test]
    fn pause_at_a_comma_or_sentence_break_is_preserved_even_when_tempo_drifts() {
        for punctuation in ["，", "。", "？", "——", "…", "、", "\n"] {
            let source = format!("湖面有一层清晨的薄雾{punctuation}远处隐约能看见帆船");
            let mut data = signal(&[(212, 4200), (35, 2), (152, 4600)]);
            let original = data.clone();
            Cadence::default().shape(&source, &mut data);
            assert!(data == original);
        }
    }

    #[test]
    fn only_clear_outliers_are_shortened_at_ordinary_punctuation() {
        for (punctuation, duration, keep) in [
            ("，", 55, 55),
            ("，", 97, 58),
            ("。", 74, 74),
            ("。", 111, 69),
            ("。", 151, 151),
            ("！”", 90, 90),
            ("——", 90, 90),
            ("……", 90, 90),
            ("。\n", 90, 90),
            ("？”", 90, 90),
            ("：“", 90, 90),
            ("。”", 90, 90),
        ] {
            let source = format!("湖面有一层清晨的薄雾{punctuation}远处隐约能看见帆船");
            let mut data = signal(&[(180, 4200), (duration, 1), (180, -4300)]);
            Cadence::default().shape(&source, &mut data);
            let expected = signal(&[(180, 4200), (keep, 1), (180, -4300)]);
            assert!(data == expected, "failed {punctuation}, {duration} frames");
        }
    }

    #[test]
    fn only_long_unambiguous_pauses_after_quoted_statements_are_shortened() {
        for (duration, keep) in [(79, 79), (80, 58), (85, 59), (105, 79), (106, 106)] {
            for source in [
                "“走吧，车到了。”门外有人敲响了铃铛。",
                "「请在这等我。」门外有人敲响了铃铛。",
            ] {
                let mut pcm = signal(&[(100, 4200), (duration, 2), (180, -4300)]);
                Cadence::default().shape(source, &mut pcm);
                assert!(pcm == signal(&[(100, 4200), (keep, 2), (180, -4300)]));
            }
        }
    }

    #[test]
    fn quoted_dialogue_preserves_ambiguity_scene_changes_and_breaths() {
        for text in [
            "“请在这等我！”门外有人敲响了铃铛。",
            "“请在这等我？”门外有人敲响了铃铛。",
            "“请在这等我……”门外有人敲响了铃铛。",
            "“请在这等我。”\n门外有人敲响了铃铛。",
            "“请在这等我。” “我去找他借一把伞。”",
            "“请在这等我。」门外有人敲响了铃铛。",
            "“他说‘等我’。”门外有人敲响了铃铛。",
            "“请在这等我。”门外，有人敲响了铃铛。",
        ] {
            let mut pcm = signal(&[(100, 4200), (85, 2), (180, -4300)]);
            let original = pcm.clone();
            Cadence::default().shape(text, &mut pcm);
            assert!(pcm == original, "{text}");
        }
        let text = "“请在这等我。”门外有人敲响了铃铛。";
        for mut pcm in [
            signal(&[(100, 4200), (85, 110), (180, -4300)]),
            signal(&[(100, 4200), (85, 1), (14, 4300), (36, 1), (166, -4300)]),
            signal(&[(144, 4200), (85, 1), (136, -4300)]),
        ] {
            let original = pcm.clone();
            Cadence::default().shape(text, &mut pcm);
            assert!(pcm == original);
        }
    }

    #[test]
    fn quiet_core_keeps_breaths_edges_and_consonants() {
        let source = "湖面有一层清晨的薄雾，远处隐约能看见帆船";
        let before = [(180, 4400), (29, 1), (2, 1250)];
        let mut pcm = signal(&before);
        pcm.extend(signal(&[(66, 2), (180, -4400)]));
        Cadence::default().shape(source, &mut pcm);
        let mut expected = signal(&before);
        expected.extend(signal(&[(27, 2), (180, -4400)]));
        assert!(pcm == expected);

        // A breath below the speech threshold can still be too loud to cut.
        let mut hiss = signal(&[(180, 5200), (85, 121), (180, -5100)]);
        let original = hiss.clone();
        Cadence::default().shape(source, &mut hiss);
        assert!(hiss == original);
    }

    #[test]
    fn repeated_long_commas_and_short_stumbles_are_edited_in_order() {
        let part = "清晨的湖面上飘着一层薄雾";
        let text = [part; 4].join("，");
        let mut pcm = signal(&[(240, 4100), (75, 0), (120, -4000), (28, 1), (120, 4200)]);
        pcm.extend(signal(&[(75, 0), (240, -4000), (75, 0), (240, 4000)]));
        Cadence::default().shape(&text, &mut pcm);
        let mut expected = signal(&[(240, 4100), (47, 0), (120, -4000), (24, 1), (120, 4200)]);
        expected.extend(signal(&[(47, 0), (240, -4000), (47, 0), (240, 4000)]));
        assert!(pcm == expected);
    }

    #[test]
    fn long_hesitation_requires_distance_from_real_punctuation() {
        let mut pcm = signal(&[(100, 4100), (30, 0), (120, -4100), (56, 0), (140, 4200)]);
        Cadence::default().shape("大雨过后，正门旁边的大树下有人在等车。", &mut pcm);
        assert!(pcm == signal(&[(100, 4100), (30, 0), (120, -4100), (30, 0), (140, 4200)]));
    }

    #[test]
    fn isolated_peak_silence_breaths_foreign_scripts_and_long_pauses_are_safe() {
        let mut spike = signal(&[(140, 4100), (27, 0), (180, 4200)]);
        let i = FRAME * 153;
        spike[i..i + 2].copy_from_slice(&1100i16.to_le_bytes());
        for (text, mut data) in [
            (TEXT, spike),
            (TEXT, signal(&[(140, 3800), (10, 0), (180, 4100)])),
            (TEXT, signal(&[(140, 3800), (63, 0), (180, 4100)])),
            (
                TEXT,
                signal(&[(140, 3800), (11, 0), (2, 1100), (12, 0), (180, 4100)]),
            ),
            (TEXT, signal(&[(12, 4800), (25, 0), (20, 4800)])),
            (TEXT, signal(&[(350, 1)])),
            (
                "公元1900年，北风呼啸着席卷了村落。",
                signal(&[(140, 4300), (25, 0), (168, 4100)]),
            ),
            (
                "English, a 书 and a pen",
                signal(&[(122, 4000), (35, 1), (178, 4600)]),
            ),
            (TEXT, vec![0; MAX_BYTES + 2]),
            (TEXT, vec![1; 1001]),
        ] {
            let original = data.clone();
            Cadence::default().shape(text, &mut data);
            assert!(data == original);
        }
    }

    #[test]
    fn a_short_preroll_transient_survives_without_counting_it_as_the_first_word() {
        let mut state = Cadence::default();
        state.shape("秋雨。\n", &mut signal(&[(80, 5100), (18, 0)]));
        let mut next = signal(&[(22, 0), (1, 1100), (71, 0), (105, -4800)]);
        state.shape("小舟", &mut next);
        // 18 trailing + 33 leading frames. The transient is still present.
        assert!(next == signal(&[(8, 0), (1, 1100), (24, 0), (105, -4800)]));
        // Onsets with more evidence are left intact, including the silence
        // following the first short word.
        for (count, level) in [(3, 1100), (1, 4600)] {
            let mut state = Cadence::default();
            state.shape("秋雨。\n", &mut signal(&[(80, 5100), (18, 0)]));
            let mut next = signal(&[(22, 0), (count, level), (71, 0), (105, -4800)]);
            let original = next.clone();
            state.shape("小舟", &mut next);
            assert!(next == original);
        }
    }

    #[test]
    fn a_noisy_prefix_and_multiple_internal_edits_keep_the_samples_in_order() {
        let mut state = Cadence::default();
        state.shape("出发，", &mut signal(&[(80, 4200), (15, 0)]));
        let speech = [(18, 4000), (36, 0), (150, -4200), (24, 1), (190, 3000)];
        let mut next = signal(&[(22, 0), (1, 800), (74, 0)]);
        next.extend(signal(&speech));
        state.shape(TEXT, &mut next);
        let mut expected = signal(&[(8, 0), (1, 800), (23, 0)]);
        expected.extend(signal(&[
            (18, 4000),
            (7, 0),
            (150, -4200),
            (24, 1),
            (190, 3000),
        ]));
        assert!(next == expected);
    }

    #[test]
    fn seam_adds_only_the_missing_gap_and_never_retimes_speech() {
        for (prev, want) in [
            ("山", 0),
            ("山，", 14),
            ("雨。", 26),
            ("湖。”\r\n", 30),
            ("星。\n.\n", 52),
        ] {
            let mut cadence = Cadence::default();
            let mut a = signal(&[(80, 4400), (7, 0)]);
            let mut b = signal(&[(3, 0), (110, -5100)]);
            cadence.shape(prev, &mut a);
            cadence.shape("小舟", &mut b);
            assert_eq!(a.len(), 87 * FRAME);
            assert!(b == signal(&[(want + 3, 0), (110, -5100)]));
        }
        let mut state = Cadence::default();
        state.shape("桥。\n", &mut signal(&[(80, 4400), (21, 0)]));
        let mut next = signal(&[(24, 0), (91, 4000)]);
        state.shape("小舟", &mut next);
        assert_eq!(next.len(), 115 * FRAME);
        let mut state = Cadence::default();
        state.shape("桥。\n", &mut signal(&[(80, 4400), (21, 0)]));
        let mut late = signal(&[(64, 0), (105, 4800)]);
        state.shape("小舟", &mut late);
        assert!(late == signal(&[(30, 0), (105, 4800)]));
    }
}
