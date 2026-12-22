//! 在插值前对照一份原文和一条有序识别结果流。只有内部差异两侧都有真实词项锚点。
//! 时间表示识别位置，不能据此推断词尾或静音区间。
#[cfg(test)]
use super::match_window;
use super::{speech_text, Limits, RecToken, Recognition};
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

#[cfg(test)]
mod long_form;
#[cfg(test)]
mod replay;

#[derive(Debug, PartialEq)]
enum Kind {
    Gap,
    Repeat,
}

#[derive(Debug)]
struct Finding {
    kind: Kind,
    utf16: Range<i64>,
    reference: usize,
    recognized: usize,
    left: f64,
    right: f64,
    first_extra: Option<f64>,
}

#[cfg(test)]
impl Finding {
    fn net_gap(&self) -> usize {
        self.reference.saturating_sub(self.recognized)
    }

    // The two passes may have different time bases. A shared finding is
    // still only a candidate: both passes may use the same recognizer.
    fn candidate(&self, other: &[Self]) -> bool {
        other.iter().any(|f| {
            self.kind == f.kind
                && match self.kind {
                    Kind::Gap => {
                        self.net_gap() >= 4
                            && f.net_gap() >= 4
                            && self.utf16.start < f.utf16.end
                            && f.utf16.start < self.utf16.end
                    }
                    Kind::Repeat => self.utf16 == f.utf16 && self.recognized == f.recognized,
                }
        })
    }
}

#[cfg(test)]
struct Scan {
    units: usize,
    recognized: usize,
    anchors: usize,
    findings: Vec<Finding>,
}

// The DP can match either copy. Require an adjacent copy in the recognition
// and a single corresponding copy in the reference at the insertion site.
fn repeats(
    refs: &[speech_text::Unit],
    recs: &[Recognition],
    at: usize,
    extra: Range<usize>,
) -> bool {
    let n = extra.len();
    let part = &recs[extra.clone()];
    let same = |start| {
        recs.get(start..start + n)
            .is_some_and(|seq| seq.iter().zip(part).all(|(a, b)| a.0 == b.0))
    };
    let source = |start| {
        refs.get(start..start + n).is_some_and(|seq| {
            seq.iter()
                .zip(part)
                .all(|(a, b)| a.normalized.nfd().eq(b.0.nfd()))
        })
    };
    let before = at.checked_sub(n).is_some_and(source);
    let after = source(at);
    (before
        && !after
        && !at.checked_sub(2 * n).is_some_and(source)
        && extra.start.checked_sub(n).is_some_and(same))
        || (after && !before && !source(at + n) && same(extra.end))
}

#[cfg(test)]
fn scan(text: &str, tokens: &[RecToken]) -> Scan {
    let refs = speech_text::units(text, None);
    let limits = Limits::default();
    let (recs, pairs) = match_window(&refs, tokens, 0., f64::INFINITY, limits, &|| false);
    Scan {
        units: refs.len(),
        recognized: recs.len(),
        anchors: pairs.len(),
        findings: findings(&refs, &recs, &pairs),
    }
}

fn finding(
    refs: &[speech_text::Unit],
    recs: &[Recognition],
    missing: Range<usize>,
    extra: Range<usize>,
    left: f64,
    right: f64,
) -> Option<Finding> {
    let reference = missing.len();
    let recognized = extra.len();
    let (kind, utf16, first_extra) = if reference.saturating_sub(recognized) >= 3 {
        (
            Kind::Gap,
            refs[missing.start].range.start..refs[missing.end - 1].range.end,
            None,
        )
    } else if reference == 0 && recognized >= 2 && repeats(refs, recs, missing.start, extra.clone())
    {
        let at = refs
            .get(missing.start)
            .map_or_else(|| refs.last().map_or(0, |r| r.range.end), |r| r.range.start);
        (Kind::Repeat, at..at, Some(recs[extra.start].1))
    } else {
        return None;
    };
    Some(Finding {
        kind,
        utf16,
        reference,
        recognized,
        left,
        right,
        first_extra,
    })
}

#[cfg(test)]
fn findings(
    refs: &[speech_text::Unit],
    recs: &[Recognition],
    pairs: &[super::Anchor],
) -> Vec<Finding> {
    pairs
        .windows(2)
        .filter_map(|w| {
            let [(i, j), (k, l)] = [w[0], w[1]];
            finding(refs, recs, i + 1..k, j + 1..l, recs[j].1, recs[l].1)
        })
        .collect()
}

#[cfg(test)]
fn points(s: &str) -> Vec<RecToken> {
    s.chars()
        .enumerate()
        .map(|(i, c)| RecToken {
            text: c.to_string(),
            start: i as f64,
            end: i as f64,
        })
        .collect()
}

#[test]
fn interior_loss_uses_original_utf16_and_needs_agreement() {
    let text = "🌙风，穿过竹林。来云轻轻飘去北";
    let a = scan(text, &points("风来云轻轻飘去北"));
    let b = scan(text, &points("风穿过竹林来云轻轻飘去北"));
    let [gap] = &a.findings[..] else { panic!() };
    assert_eq!(gap.utf16, 4..8);
    assert_eq!((gap.left, gap.right, gap.net_gap()), (0., 1., 4));
    assert!(!gap.candidate(&b.findings));
    let elsewhere = scan(text, &points("风穿过竹林来北"));
    assert_eq!(elsewhere.findings.len(), 1);
    assert!(!gap.candidate(&elsewhere.findings));
    let mut shifted = points("风来云轻轻飘去北");
    for t in &mut shifted {
        t.start += 18.;
        t.end += 18.;
    }
    assert!(gap.candidate(&scan(text, &shifted).findings));
}

#[test]
fn substitutions_reduce_net_gap_and_three_is_review_only() {
    let a = scan("雨洗净青石路面了", &points("雨 啊，了"));
    let [gap] = &a.findings[..] else { panic!() };
    assert_eq!(
        (a.anchors, gap.reference, gap.recognized, gap.net_gap()),
        (2, 6, 1, 5)
    );
    let b = scan("门慢慢打开发亮", &points("门呀发亮"));
    let [short] = &b.findings[..] else { panic!() };
    assert_eq!(short.net_gap(), 3);
    assert!(!short.candidate(&b.findings));
    let c = scan("灯忽然熄灭", &points("灯灭"));
    assert_eq!(c.findings[0].net_gap(), 3);
}

#[test]
fn whitespace_is_not_a_unit_but_a_stray_letter_counts() {
    let text = "沿清澈溪流走到小桥旁";
    let a = scan(text, &points("沿 x 旁"));
    let b = scan(text, &points("沿 旁"));
    assert_eq!(a.findings[0].net_gap(), 7);
    assert_eq!(b.findings[0].net_gap(), 8);
    assert!(a.findings[0].candidate(&b.findings));
}

#[test]
fn extra_phrase_has_a_point_and_no_reference_width() {
    let a = scan("请坐下吧", &points("请坐下坐下吧"));
    let [f] = &a.findings[..] else { panic!() };
    assert_eq!(f.kind, Kind::Repeat);
    assert_eq!(
        (f.utf16.clone(), f.recognized, f.first_extra),
        (1..1, 2, Some(1.))
    );
    assert!(f.candidate(&a.findings));
    assert!(!f.candidate(&[]));
}

#[test]
fn pause_punctuation_normal_repetition_and_unrelated_insertions() {
    for (text, spoken) in [
        ("快走，快走！", "快走快走"),
        ("请快走，快走吧", "请快走快走快走吧"),
        ("请快走吧", "请快快走吧"),
        ("看那边", "看那那个边"),
        ("看那边", "看向远那边"),
        ("门，……开！", "门开"),
        ("甲乙丙丁戊己", "甲天地玄黄己"),
        ("前后没有锚点", ""),
    ] {
        let mut tokens = points(spoken);
        if let Some(t) = tokens.last_mut() {
            t.start = 30.;
            t.end = 30.;
        }
        assert!(scan(text, &tokens).findings.is_empty());
    }
}

/// 仅用上一段边界上连续的真实锚点判断重复。未匹配项只保留数量，不保存识别文本。
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Progress {
    pub cursor: usize,
    pub last: f64,
    pub last_end: f64,
    pub run: usize,
    pub trailing: usize,
}
pub(crate) enum Outcome {
    Match(Progress),
    Review(serde_json::Value),
}

fn number(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_numeric() || "零〇一二两三四五六七八九十百千万亿点".contains(c))
}
fn diagnostic(f: &Finding) -> Outcome {
    Outcome::Review(
        serde_json::json!({"kind":match f.kind{Kind::Gap=>"gap",Kind::Repeat=>"repeat"},
        "start_utf16":f.utf16.start,"end_utf16":f.utf16.end,"left":f.left,"right":f.right,
        "first_extra":f.first_extra,"reference":f.reference,"recognized":f.recognized}),
    )
}

#[cfg(test)]
fn inspect(
    refs: &[speech_text::Unit],
    progress: Progress,
    tokens: &[RecToken],
    final_window: bool,
    duration: f64,
    cancelled: impl Fn() -> bool,
) -> Option<Outcome> {
    inspect_window(
        refs,
        progress,
        tokens,
        final_window,
        duration,
        false,
        cancelled,
    )
}

// A short, equal-length substitution often comes from an ASR spelling
// (e.g. a surname). Compare primary dictionary readings, including tone.
// Never give phonetic pairs anchor status or suppress a length discrepancy.
fn syllable(s: &str) -> Option<&'static str> {
    use pinyin::ToPinyin;
    let mut chars = s.chars();
    let c = chars.next()?;
    if chars.next().is_some() || number(s) {
        return None;
    }
    Some(c.to_pinyin()?.with_tone_num_end())
}
fn same_sounds(refs: &[speech_text::Unit], recs: &[Recognition]) -> bool {
    (3..=4).contains(&refs.len())
        && refs.len() == recs.len()
        && refs.iter().zip(recs).all(|(src, dst)| {
            syllable(&src.normalized).is_some_and(|p| Some(p) == syllable(&dst.0))
        })
}

// Opt-in Mandarin narration only. Two consecutive anchors on EACH side
// prevent a stray ASR substitution or window edge becoming an omission.
// The transcript can suggest a review, never prove how a name was spoken.
fn brief_difference(
    refs: &[speech_text::Unit],
    recs: &[Recognition],
    missing: Range<usize>,
    extra: Range<usize>,
    recurring: impl Fn(usize) -> bool,
) -> bool {
    let han = |u: &speech_text::Unit| {
        u.normalized.chars().count() == 1
            && matches!(
                u.normalized.chars().next(),
                Some('\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
            )
    };
    if missing.start < 2
        || missing.end + 2 > refs.len()
        || !refs[missing.start - 2..missing.end + 2].iter().all(han)
        // Only the adjacent anchors can belong to the same number as
        // the difference. More distant exact matches can be ordinary
        // words such as 点 in 点头 or 一 in 一起.
        || refs[missing.start - 1..missing.end + 1]
            .iter()
            .any(|u| number(&u.normalized))
    {
        return false;
    }
    match (missing.len(), extra.len()) {
        // Literal omissions take precedence over spelling differences.
        (1 | 2, 0) => true,
        // A different spelling or tone alone is weak evidence. A change
        // to the first sound of a recurring phrase merits a listen.
        (1, 1) => {
            let left = refs[missing.start].normalized.as_str();
            let right = recs[extra.start].0.as_str();
            let base = |s| syllable(s).map(|p| p.trim_end_matches(|c: char| c.is_ascii_digit()));
            let (Some(a), Some(b)) = (base(left), base(right)) else {
                return false;
            };
            if matches!(left, "地" | "得" | "的") {
                return !matches!(b, "di" | "de" | "dei");
            }
            let particle = |s: &str| {
                matches!(
                    s,
                    "不" | "没"
                        | "未"
                        | "无"
                        | "别"
                        | "有"
                        | "是"
                        | "也"
                        | "都"
                        | "又"
                        | "才"
                        | "只"
                        | "还"
                        | "已"
                        | "却"
                        | "就"
                        | "将"
                        | "能"
                        | "要"
                )
            };
            (particle(left) && particle(right) && syllable(left) != syllable(right))
                || (a != b && recurring(missing.start))
        }
        // A recognizer may hear "+", a numeral or a proper noun as several
        // words. Only flag short voiced fillers or an immediate duplicate.
        (0, 1) => {
            let word = recs[extra.start].0.as_str();
            matches!(word, "嗯" | "呃" | "唔" | "啊")
                || word == refs[missing.start - 1].normalized
                || word == refs[missing.start].normalized
        }
        _ => false,
    }
}

pub(crate) fn inspect_window(
    refs: &[speech_text::Unit],
    progress: Progress,
    tokens: &[RecToken],
    final_window: bool,
    duration: f64,
    narration: bool,
    cancelled: impl Fn() -> bool,
) -> Option<Outcome> {
    let Progress {
        cursor,
        last,
        last_end,
        run,
        trailing,
    } = progress;
    if cursor > refs.len() || run > cursor || trailing > 2 || cancelled() {
        return None;
    }
    let end = refs.last()?.range.end;
    let difference = |from: usize, to: usize, left: f64, right: f64| {
        let start = refs.get(from).map_or(end, |r| r.range.start);
        let stop = if to > from {
            refs[to - 1].range.end
        } else {
            start
        };
        Outcome::Review(
            serde_json::json!({"kind":"difference","start_utf16":start,"end_utf16":stop,"left":left,"right":right}),
        )
    };
    let mut recs = Vec::new();
    for token in tokens {
        if cancelled() {
            return None;
        }
        for (word, start, stop) in
            super::recognition(std::slice::from_ref(token), 0., f64::INFINITY)
        {
            if word.is_empty() {
                continue;
            }
            if recs.len() >= 8192 {
                return Some(difference(cursor, refs.len(), last, duration));
            }
            let t = start
                .max(recs.last().map_or(last, |r: &Recognition| r.1))
                .min(duration);
            recs.push((word.nfd().collect(), t, stop.max(t)));
        }
    }
    // Jitter can place a word in both cores. Only deduplicate real
    // overlapping anchors, never a later repetition with distinct timing.
    if trailing == 0 && last_end > last {
        let overlap = recs.partition_point(|r| r.1 < last_end).min(run);
        if let Some(n) = (1..=overlap).rev().find(|&n| {
            refs[cursor - n..cursor]
                .iter()
                .zip(&recs[..n])
                .all(|(a, b)| a.normalized.nfd().eq(b.0.chars()))
        }) {
            recs.drain(..n);
        }
    }
    if recs.is_empty() {
        if final_window && cursor == 0 {
            return None;
        }
        if !final_window {
            return Some(Outcome::Match(progress));
        }
    }

    let remaining = &refs[cursor..];
    // Never treat the search horizon as the end of the text. Very large
    // windows use the aligner's bounded greedy fallback. An unresolved tail
    // must still be accounted for against the complete original reference.
    let n = remaining.len().min(recs.len() + 4096);
    let keys: Vec<String> = remaining[..n]
        .iter()
        .map(|r| r.normalized.nfd().collect())
        .collect();
    let a: Vec<_> = keys.iter().map(String::as_str).collect();
    let b: Vec<_> = recs.iter().map(|r| r.0.as_str()).collect();
    let mut pairs = super::match_prefix(
        &a,
        &b,
        Limits::default().max_cells,
        &cancelled,
        !final_window || n < remaining.len(),
    );
    if cancelled() {
        return None;
    }
    let matched = pairs.len();
    if matched == 0 && !recs.is_empty() && cursor == 0 {
        return Some(difference(cursor, refs.len(), last, duration));
    }
    // Pin the checkpoint. Re-aligning an old prefix could turn normal
    // repetition into a gap or silently move an anchor across a restart.
    let history = run.min(128);
    let offset = history + trailing;
    for (i, j) in &mut pairs {
        *i += cursor;
        *j += offset;
    }
    recs.splice(
        ..0,
        refs[cursor - history..cursor]
            .iter()
            .map(|u| (u.normalized.nfd().collect(), last, last))
            .chain(std::iter::repeat_n((String::new(), last, last), trailing)),
    );

    let mut next = cursor;
    let mut consumed = history;
    let mut time = last;
    let mut anchor_end = last_end;
    let mut streak = history;
    let mut numeric_units = 0;
    let mut numeric_refs = 0;
    // Build the index at most once per narration window, only if a
    // substitution with two exact anchors on both sides needs it.
    let frequencies = std::cell::OnceCell::new();
    let phrase = |i: usize| [i, i + 1, i + 2].map(|j| refs[j].normalized.as_str());
    let recurring = |i| {
        frequencies
            .get_or_init(|| {
                let mut count = std::collections::HashMap::new();
                for start in 0..refs.len().saturating_sub(2) {
                    *count.entry(phrase(start)).or_insert(0usize) += 1;
                }
                count
            })
            .get(&phrase(i))
            .is_some_and(|&n| n >= 3)
    };
    // Include both outer edges. At an open seam defer a short unmatched
    // suffix until the next real anchor supplies the missing right bound.
    for (index, &(i, j)) in pairs
        .iter()
        .chain(std::iter::once(&(refs.len(), recs.len())))
        .enumerate()
    {
        if cancelled() {
            return None;
        }
        let edge = j == recs.len();
        let recognized = j - consumed;
        let reference = if edge && !final_window { 0 } else { i - next };
        let right = if edge { duration } else { recs[j].1 };
        let numeric = reference > 0
            && recognized > 0
            && reference.max(recognized) <= 20
            && refs[next..next + reference]
                .iter()
                .all(|r| number(&r.normalized))
            && recs[consumed..j].iter().all(|r| number(&r.0));
        if numeric {
            numeric_units += recognized;
            numeric_refs += reference;
        }
        if narration
            && !edge
            && streak >= 2
            && (reference > 0 || recognized > 0)
            && pairs.get(index + 1) == Some(&(i + 1, j + 1))
            && brief_difference(refs, &recs, next..i, consumed..j, recurring)
        {
            return Some(difference(next, i, time, right));
        }
        if !numeric {
            if let Some(f) = finding(
                refs,
                &recs,
                next..next + reference,
                consumed..j,
                time,
                right,
            ) {
                return Some(diagnostic(&f));
            }
        }
        let homophones =
            narration && !edge && streak > 0 && same_sounds(&refs[next..i], &recs[consumed..j]);
        if !numeric
            && !homophones
            && (reference.max(recognized) > 2
                || (trailing > 0 && consumed == history && recognized >= 2 && reference == 0))
        {
            return Some(difference(next, next + reference, time, right));
        }
        if edge {
            break;
        }
        streak = if reference + recognized == 0 {
            streak + 1
        } else {
            1
        };
        next = i + 1;
        consumed = j + 1;
        time = recs[j].1;
        anchor_end = recs[j].2;
    }
    // A scatter of isolated matches in otherwise unrelated streams is
    // insufficient, even when every individual gap is small.
    let covered = if final_window { refs.len() } else { next };
    if (recs.len() - offset)
        .saturating_sub(numeric_units)
        .max((covered - cursor).saturating_sub(numeric_refs))
        > 2 * matched + 1
    {
        return Some(difference(cursor, refs.len(), last, duration));
    }
    Some(Outcome::Match(Progress {
        cursor: next,
        last: time,
        last_end: anchor_end,
        run: streak.min(128),
        trailing: recs.len() - consumed,
    }))
}

#[test]
fn durable_cursor_catches_cross_window_loss_and_repetition() {
    let refs = speech_text::units("🌙风，穿过竹林。来云", None);
    let Some(Outcome::Match(p)) = inspect(
        &refs,
        Progress::default(),
        &points("风"),
        false,
        10.,
        || false,
    ) else {
        panic!()
    };
    let Some(Outcome::Review(gap)) = inspect(&refs, p, &points("来云"), true, 10., || false)
    else {
        panic!()
    };
    assert_eq!(gap["kind"], "gap");
    assert_eq!(gap["start_utf16"], 4);
    assert_eq!(gap["end_utf16"], 8);
    let refs = speech_text::units("请坐下吧", None);
    let Some(Outcome::Review(repeat)) = inspect(
        &refs,
        Progress {
            cursor: 3,
            run: 3,
            ..Default::default()
        },
        &points("坐下吧"),
        true,
        10.,
        || false,
    ) else {
        panic!()
    };
    assert_eq!(repeat["kind"], "repeat");
    assert!(inspect(
        &refs,
        Progress::default(),
        &points("..."),
        true,
        10.,
        || false
    )
    .is_none());
    assert!(inspect(
        &refs,
        Progress::default(),
        &points("请坐下吧"),
        true,
        10.,
        || true
    )
    .is_none());
}

#[test]
fn streaming_accepts_local_variation_and_real_repetition() {
    for (text, spoken) in [
        ("今天去那里玩", "今天去哪里玩"),
        ("快走，快走！", "快走快走"),
        ("门忽然开了", "门忽开了"),
        ("请快走吧", "请快快走吧"),
        ("看那边", "看向远那边"),
        ("今年2025年", "今年二零二五年"),
        ("今年二零二五年", "今年2025年"),
        ("ガラス", "カ\u{3099}ラス"),
    ] {
        let refs = speech_text::units(text, None);
        assert!(
            matches!(
                inspect(
                    &refs,
                    Progress::default(),
                    &points(spoken),
                    true,
                    30.,
                    || false
                ),
                Some(Outcome::Match(_))
            ),
            "{text}"
        );
    }
}

#[test]
fn streaming_edges_and_unreliable_alignment() {
    for (text, spoken, kind, range) in [
        ("🌙清风明月来了", "来了", "gap", 2..6),
        ("🌙来了清风明月", "来了", "gap", 4..8),
        ("来了", "来了来了", "repeat", 0..0),
        ("请坐下", "请坐下坐下", "repeat", 1..1),
        ("完全无关", "天地玄黄", "difference", 0..4),
    ] {
        let refs = speech_text::units(text, None);
        let Some(Outcome::Review(d)) = inspect(
            &refs,
            Progress::default(),
            &points(spoken),
            true,
            30.,
            || false,
        ) else {
            panic!("{text}")
        };
        assert_eq!(d["kind"], kind);
        assert_eq!(d["start_utf16"], range.start);
        assert_eq!(d["end_utf16"], range.end);
        if range.end == 8 {
            assert_eq!(d["right"], 30.);
        }
    }
    let refs = speech_text::units(&format!("🌙风{}来云", "竹".repeat(501)), None);
    let Some(Outcome::Review(d)) = inspect(
        &refs,
        Progress::default(),
        &points("风来云"),
        true,
        10.,
        || false,
    ) else {
        panic!()
    };
    assert_eq!(d["kind"], "gap");
    assert_eq!(d["start_utf16"], 3);
    assert_eq!(d["end_utf16"], 504);
}

#[test]
fn streaming_silence_and_unmatched_boundary() {
    let refs = speech_text::units("风穿过竹林来云", None);
    let Some(Outcome::Match(empty)) =
        inspect(&refs, Progress::default(), &[], false, 10., || false)
    else {
        panic!()
    };
    assert!(inspect(&refs, empty, &[], true, 20., || false).is_none());
    let Some(Outcome::Match(p)) = inspect(&refs, empty, &points("风川"), false, 15., || false)
    else {
        panic!()
    };
    assert_eq!(p.trailing, 1);
    let Some(Outcome::Match(q)) =
        inspect(&refs, p, &points("过竹林来云"), false, 20., || false)
    else {
        panic!()
    };
    assert!(q.last >= p.last);
    assert!(matches!(
        inspect(&refs, q, &[], true, 30., || false),
        Some(Outcome::Match(_))
    ));
    assert!(matches!(
        inspect(&refs, p, &points("来云"), true, 30., || false),
        Some(Outcome::Review(_))
    ));
}

#[test]
fn jitter_at_seam_needs_temporal_and_lexical_overlap() {
    let refs = speech_text::units("请坐下吧", None);
    let progress = Progress {
        cursor: 3,
        last: 9.55,
        last_end: 9.78,
        run: 3,
        trailing: 0,
    };
    for (start, overlaps) in [(9.6, true), (10., false)] {
        let tokens = [
            RecToken {
                text: "坐下".into(),
                start,
                end: start + 0.2,
            },
            RecToken {
                text: "吧".into(),
                start: 11.,
                end: 11.2,
            },
        ];
        let result = inspect(&refs, progress, &tokens, true, 12., || false);
        if overlaps {
            assert!(matches!(result, Some(Outcome::Match(_))));
        } else {
            assert!(matches!(result, Some(Outcome::Review(_))));
        }
    }
}

#[test]
fn narration_only_checks_anchored_short_omissions_and_extra_syllables() {
    for (source, transcript, flag) in [
        ("风穿过竹林来云", "风穿竹林来云", true),
        ("风穿过竹林来云", "风穿林来云", true),
        ("风穿过。竹林来云", "风穿过嗯竹林来云", true),
        ("风穿过竹林来云", "风穿过竹竹林来云", true),
        ("风穿过竹林来云", "风穿过朱林来云", false),
        ("他说是晴天", "他说也晴天", true),
        ("他却没看见", "他却有看见", true),
        ("悄悄地离开", "悄悄的离开", false),
        ("飞快地跑开", "飞快刀跑开", true),
        ("这片地真好", "这片帝真好", false),
        ("书里的插图", "书里得插图", false),
        ("他跑得很快", "他跑的很快", false),
        ("忽然林月白来了", "忽然金月白来了", false),
        (
            "他先点头，林月白进门。林月白落座。林月白开口。",
            "他先点头金月白进门林月白落座林月白开口",
            true,
        ),
        ("屋里三点钟开会", "屋里三点嗯钟开会", false),
        (
            "先请林月白来，又见林月白，次日林月白到了",
            "先请林月白来又见林月白次日金月白到了",
            true,
        ),
        (
            "先请林月白来，又见林月白，次日林月白到了",
            "先请林月白来又见林月白次日临月白到了",
            false,
        ),
        ("风穿过竹林来云", "风过竹林来云", false),
        ("风穿过竹林来云", "风穿过竹林云", false),
        ("风穿过竹林来云", "风穿过竹林来", false),
        ("风穿过三座竹林", "风穿过座竹林", false),
        ("前言+附录", "前言加附录", false),
        ("西岸竹林", "西岸春竹林", false),
        ("清风徐徐向东流", "清风徐徐向东流", false),
    ] {
        let refs = speech_text::units(source, None);
        let tokens = points(transcript);
        for enabled in [false, true] {
            let out = inspect_window(
                &refs,
                Progress::default(),
                &tokens,
                true,
                20.,
                enabled,
                || false,
            )
            .unwrap();
            assert_eq!(
                matches!(out, Outcome::Review(_)),
                enabled && flag,
                "{source} / {transcript}"
            );
        }
    }
    let refs = speech_text::units("🌙风穿过。竹林来云", None);
    let Some(Outcome::Review(d)) = inspect_window(
        &refs,
        Progress::default(),
        &points("风穿过嗯竹林来云"),
        true,
        9.,
        true,
        || false,
    ) else {
        panic!()
    };
    assert_eq!(d["kind"], "difference");
    assert_eq!(d["start_utf16"], 6);
    assert_eq!(d["end_utf16"], 6);
    assert!(!d.to_string().contains('嗯'));
}

#[test]
fn narration_prompts_for_gaps_even_after_short_homophonous_spellings() {
    let refs = speech_text::units("清晨青风河上浮云掠过竹林", None);
    for (spoken, expected) in [
        ("清晨轻封合上浮云掠过竹林", None),
        ("清晨轻封合上浮云过竹林", Some(8)),
        ("清晨轻封鹤上浮云掠过竹林", Some(2)),
        ("清晨轻封上浮云掠过竹林", Some(2)),
        ("清晨上浮云掠过竹林", Some(2)),
    ] {
        let Some(result) = inspect_window(
            &refs,
            Progress::default(),
            &points(spoken),
            true,
            20.,
            true,
            || false,
        ) else {
            panic!()
        };
        let got = match result {
            Outcome::Match(_) => None,
            Outcome::Review(d) => d["start_utf16"].as_i64(),
        };
        assert_eq!(got, expected, "{spoken}");
    }
    assert!(matches!(
        inspect(
            &refs,
            Progress::default(),
            &points("清晨轻封合上浮云掠过竹林"),
            true,
            20.,
            || false
        ),
        Some(Outcome::Review(_))
    ));
}
