//! 用合成数据校准单一识别器。
//! 运行 `cargo test --locked --offline long_form -- --nocapture --test-threads=1`。
//! 不做最终判定，也不发起修复请求。`inspect` 在首个待复核位置停止。
//! 离线检查使用含两端边界的全部原始词项配对，不对时间戳插值。
use super::super::{lexical_pairs, recognition, Anchor};
use super::{
    finding, inspect, number, points, repeats, speech_text, Kind, Limits, Outcome, Progress,
    RecToken, Recognition,
};
use speech_text::Unit;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

const VERSION: &str = "long-form-v2";

struct Script {
    units: Vec<Unit>,
    // Scalar boundaries in original UTF-16 coordinates, including EOF.
    offsets: Vec<i64>,
    blocks: Vec<Range<usize>>,
}

#[derive(Debug, PartialEq)]
struct Location {
    blocks: Vec<usize>,
    scalar: Range<usize>,
    utf16: Range<i64>,
    seconds: Range<f64>,
}

impl Script {
    fn new(parts: &[&str]) -> Self {
        let mut offsets = vec![0];
        let mut blocks = vec![];
        for part in parts {
            let start = offsets.len() - 1;
            for c in part.chars() {
                offsets.push(offsets.last().unwrap() + c.len_utf16() as i64);
            }
            blocks.push(start..offsets.len() - 1);
        }
        Self {
            units: speech_text::units(&parts.concat(), None),
            offsets,
            blocks,
        }
    }

    fn locate(&self, utf16: Range<i64>, seconds: Range<f64>) -> Location {
        let index = |x| self.offsets.binary_search(&x).unwrap();
        let scalar = index(utf16.start)..index(utf16.end);
        // Retain every possible owner at a seam. Never round a surrogate
        // boundary or assign a cross-block loss by its first character.
        let blocks = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                if scalar.is_empty() {
                    b.start <= scalar.start && scalar.start <= b.end
                } else {
                    b.start < scalar.end && scalar.start < b.end
                }
            })
            .map(|(i, _)| i + 1)
            .collect();
        Location {
            blocks,
            scalar,
            utf16,
            seconds,
        }
    }

    fn span(&self, units: Range<usize>) -> Range<i64> {
        let start = self
            .units
            .get(units.start)
            .map_or_else(|| self.units.last().unwrap().range.end, |u| u.range.start);
        start..if units.is_empty() {
            start
        } else {
            self.units[units.end - 1].range.end
        }
    }

    // Punctuation and whitespace after the last readable unit belong to
    // the block but do not disqualify a tail loss.
    fn tail(&self, end: usize) -> bool {
        let last = self.units[end - 1].range.end;
        self.blocks.iter().any(|b| {
            let edge = self.offsets[b.end];
            last <= edge && self.units.get(end).is_none_or(|u| u.range.start >= edge)
        })
    }

    // Sliding a pure deletion through identical neighbors leaves the same
    // transcript. Report the union of possible positions instead of silently
    // picking one block from the aligner's tie break.
    fn possible_gap(&self, gap: Range<usize>, bounds: &Range<usize>) -> Range<usize> {
        let equal = |a: usize, b: usize| {
            self.units[a]
                .normalized
                .nfd()
                .eq(self.units[b].normalized.nfd())
        };
        let mut span = gap.clone();
        while span.start > bounds.start && equal(span.start - 1, span.start - 1 + gap.len()) {
            span.start -= 1;
        }
        while span.end < bounds.end && equal(span.end, span.end - gap.len()) {
            span.end += 1;
        }
        span
    }

    fn first(&self, tokens: &[RecToken], duration: f64) -> Option<(String, Location)> {
        match inspect(
            &self.units,
            Progress::default(),
            tokens,
            true,
            duration,
            || false,
        ) {
            Some(Outcome::Review(d)) => {
                let loc = self.locate(
                    d["start_utf16"].as_i64().unwrap()..d["end_utf16"].as_i64().unwrap(),
                    d["left"].as_f64().unwrap()..d["right"].as_f64().unwrap(),
                );
                println!("{VERSION} inspect-first {} {loc:?}", d["kind"]);
                Some((d["kind"].as_str().unwrap().to_owned(), loc))
            }
            Some(Outcome::Match(_)) => {
                println!("{VERSION} inspect-match");
                None
            }
            None => panic!("unavailable recognition"),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Signal {
    Gap(usize),
    AmbiguousGap(usize),
    Repeat(usize),
    Loop(usize),
    Negation,
    Sparse(usize),
    Unreliable,
}

#[derive(Debug, PartialEq)]
struct Candidate(Signal, Location);

// Require complete copies for insertions. Replacements may cut a final
// cycle short, but need three full cycles without a source to corroborate.
fn period(extra: &[Recognition], insertion: bool) -> Option<usize> {
    let copies = if insertion { 2 } else { 3 };
    (2..=extra.len() / copies).find(|&p| {
        (!insertion || extra.len().is_multiple_of(p))
            && extra
                .iter()
                .zip(&extra[p..])
                .all(|(a, b)| a.0.nfd().eq(b.0.nfd()))
    })
}

struct View<'a> {
    script: &'a Script,
    recs: Vec<Recognition>,
    pairs: Vec<Anchor>,
    time: Range<f64>,
    units: Range<usize>,
}

impl<'a> View<'a> {
    // Window inputs use absolute recording time. Keep global reference
    // coordinates even when the second look starts inside a block.
    fn new(script: &'a Script, units: Range<usize>, tokens: &[RecToken], time: Range<f64>) -> Self {
        // match_window admits 350 ms of padding. Split multi-unit tokens
        // first, then align only recognition starts in this half-open core.
        let mut recs = recognition(tokens, time.start, time.end);
        recs.retain(|r| time.contains(&r.1));
        let mut previous = time.start;
        for (_, start, end) in &mut recs {
            *start = start.max(previous);
            *end = end.clamp(*start, time.end);
            previous = *start;
        }
        let mut pairs = lexical_pairs(
            &script.units[units.clone()],
            &recs,
            Limits::default(),
            &|| false,
        );
        for (i, _) in &mut pairs {
            *i += units.start;
        }
        Self {
            script,
            recs,
            pairs,
            time,
            units,
        }
    }

    fn enclosing_time(&self, span: &Range<usize>) -> Range<f64> {
        let left = self.pairs.partition_point(|&(i, _)| i < span.start);
        let right = self.pairs.partition_point(|&(i, _)| i < span.end);
        let at = |&(_, j): &Anchor| self.recs[j].1;
        self.pairs[..left].last().map_or(self.time.start, at)
            ..self.pairs.get(right).map_or(self.time.end, at)
    }

    fn candidates(&self) -> Vec<Candidate> {
        let refs = &self.script.units;
        let recs = &self.recs;
        let mut result = vec![];
        let mut emit = |signal, span, time| {
            let loc = self.script.locate(self.script.span(span), time);
            println!("{VERSION} offline-review {signal:?} {loc:?}");
            result.push(Candidate(signal, loc));
        };
        println!(
            "{VERSION} units={:?} anchors={} recognized={} window={:?}",
            self.units,
            self.pairs.len(),
            recs.len(),
            self.time
        );
        // No provider confidence is available on RecToken. Use lack of
        // lexical support as a low-confidence control, never a confirmed gap.
        if self.pairs.is_empty() {
            emit(Signal::Unreliable, self.units.clone(), self.time.clone());
            return result;
        }
        let (mut from, mut consumed) = (self.units.start, 0);
        let mut left = self.time.start;
        let mut matched = vec![false; refs.len()];
        let mut explained = vec![false; refs.len()];
        for &(i, j) in self
            .pairs
            .iter()
            .chain(std::iter::once(&(self.units.end, recs.len())))
        {
            let missing = from..i;
            let extra = consumed..j;
            let right = recs.get(j).map_or(self.time.end, |r| r.1);
            if i < self.units.end {
                matched[i] = true;
            }
            let numeric = !missing.is_empty()
                && !extra.is_empty()
                && missing.len().max(extra.len()) <= 20
                && refs[missing.clone()].iter().all(|u| number(&u.normalized))
                && recs[extra.clone()].iter().all(|r| number(&r.0));
            if numeric {
                matched[missing.clone()].fill(true);
            } else if let Some(p) = period(&recs[extra.clone()], missing.is_empty()) {
                // For insertions compare the outer copies to real neighbors,
                // never to another copy inside the insertion itself.
                if !missing.is_empty()
                    || repeats(refs, &recs[..consumed + p], i, consumed..consumed + p)
                    || repeats(refs, &recs[j - p..], i, 0..p)
                {
                    explained[missing.clone()].fill(true);
                    emit(Signal::Loop(p), missing, left..right);
                }
            } else if let Some(f) = finding(refs, recs, missing.clone(), extra.clone(), left, right)
            {
                match f.kind {
                    Kind::Gap => {
                        let possible = if extra.is_empty() {
                            self.script.possible_gap(missing.clone(), &self.units)
                        } else {
                            missing.clone()
                        };
                        let mut ends = possible.start + missing.len()..=possible.end;
                        if f.net_gap() >= 4 || ends.any(|end| self.script.tail(end)) {
                            explained[missing.clone()].fill(true);
                            if possible != missing {
                                let time = self.enclosing_time(&possible);
                                emit(Signal::AmbiguousGap(f.net_gap()), possible, time)
                            } else {
                                emit(Signal::Gap(f.net_gap()), missing, left..right)
                            }
                        }
                    }
                    Kind::Repeat => emit(Signal::Repeat(f.recognized), missing, left..right),
                }
            } else if extra.is_empty()
                && missing.len() == 1
                && matches!(refs[from].normalized.as_str(), "不" | "没" | "未" | "别")
            {
                emit(Signal::Negation, missing, left..right);
            }
            (from, consumed, left) = (i + 1, j + 1, right);
        }
        // Scan every readable start, retaining the worst 20-unit window
        // per overlapping cluster. Skip windows explained by a gap/loop.
        let mut windows: Vec<(Range<usize>, usize)> = vec![];
        for (k, w) in matched[self.units.clone()].windows(20).enumerate() {
            let count = w.iter().filter(|&&b| b).count();
            if count >= 10 {
                continue;
            }
            let start = self.units.start + k;
            let span = start..start + 20;
            // Only discount actual unmatched slots explained by gaps or
            // replacements, never the full uncertainty envelope or a point.
            if count + explained[span.clone()].iter().filter(|&&b| b).count() >= 10 {
                continue;
            }
            match windows.last_mut() {
                Some((prev, n)) if prev.end > start => {
                    if count < *n {
                        *prev = span;
                        *n = count;
                    }
                }
                _ => windows.push((span, count)),
            }
        }
        for (span, count) in windows {
            let time = self.enclosing_time(&span);
            emit(Signal::Sparse(count), span, time);
        }
        result.sort_by_key(|c| c.1.utf16.start);
        result
    }
}

fn replay(parts: &[&str], spoken: &str) -> Vec<Candidate> {
    let s = Script::new(parts);
    let tokens = points(spoken);
    let duration = tokens.len() as f64;
    s.first(&tokens, duration);
    View::new(&s, 0..s.units.len(), &tokens, 0.0..duration).candidates()
}

#[test]
fn thresholds_and_ownership() {
    for n in [3, 4, 5, 7] {
        let text = format!("🌙甲{}乙", "竹".repeat(n));
        let hits = replay(&[&text], "甲乙");
        if n == 3 {
            assert!(hits.is_empty());
        } else {
            assert_eq!(
                hits,
                [Candidate(
                    Signal::Gap(n),
                    Location {
                        blocks: vec![1],
                        scalar: 2..2 + n,
                        utf16: 3..3 + n as i64,
                        seconds: 0.0..1.0
                    }
                )]
            );
        }
    }
    assert!(replay(&["甲风灯小船乙"], "甲呀乙").is_empty());
    assert_eq!(replay(&["甲风灯小船桥乙"], "甲呀乙")[0].0, Signal::Gap(4));
    assert!(replay(&["甲风灯。", "乙"], "甲乙").is_empty());
    assert_eq!(replay(&["甲风灯桥。", "乙"], "甲乙")[0].0, Signal::Gap(3));
    assert_eq!(replay(&["甲风灯桥。"], "甲")[0].0, Signal::Gap(3));
    let cross = replay(&["🌙甲风灯", "小船乙"], "甲乙");
    assert_eq!(cross[0].1.blocks, [1, 2]);
    assert_eq!(cross[0].1.scalar, 2..6);
    let ambiguous = replay(&["甲小船靠岸。", "小船靠岸乙"], "甲小船靠岸乙");
    assert_eq!(ambiguous[0].0, Signal::AmbiguousGap(4));
    assert_eq!(ambiguous[0].1.blocks, [1, 2]);
    assert_eq!(ambiguous[0].1.scalar, 1..10);
    assert_eq!(ambiguous[0].1.utf16, 1..10);
    assert_eq!(ambiguous[0].1.seconds, 0.0..5.0);
    let repeated = replay(&["🌙甲", "小船靠岸乙"], "甲小船靠岸小船靠岸乙");
    assert_eq!(
        repeated,
        [Candidate(
            Signal::Repeat(4),
            Location {
                blocks: vec![1, 2],
                scalar: 2..2,
                utf16: 3..3,
                seconds: 0.0..5.0
            }
        )]
    );
}

#[test]
fn sparse_local_substitutions_and_controls() {
    // Eleven isolated or paired substitutions, no contiguous production gap.
    let text = "🌙起，甲乙丙丁戊己庚辛壬癸。春夏秋冬东南西北上下，止";
    for (spoken, n) in [
        ("起山乙山丁山己山辛山癸山夏山冬山南山北山山止", 9),
        ("起山乙山丁山己山辛山癸山夏山冬山南山北山下止", 10),
    ] {
        let s = Script::new(&[text]);
        let tokens = points(spoken);
        assert!(s.first(&tokens, 22.).is_none());
        let hits = View::new(&s, 0..s.units.len(), &tokens, 0.0..22.).candidates();
        if n == 9 {
            assert_eq!(
                hits,
                [Candidate(
                    Signal::Sparse(n),
                    Location {
                        blocks: vec![1],
                        scalar: 3..24,
                        utf16: 4..25,
                        seconds: 0.0..21.0
                    }
                )]
            );
        } else {
            assert!(hits.is_empty());
        }
    }
    assert_eq!(replay(&["请不要走"], "请要走")[0].0, Signal::Negation);
    assert_eq!(replay(&["东岸清晨"], "野火漫山")[0].0, Signal::Unreliable);
    for (text, spoken) in [
        ("慢走，慢走！", "慢走慢走"),
        ("呀呀呀呀呀呀", "呀呀呀呀呀呀"),
        ("林清到站", "林青到站"),
        ("今年2025年", "今年二零二五年"),
        ("明天去海边", "明天去那边"),
        ("カ\u{3099}ラス", "ガラス"),
    ] {
        let s = Script::new(&[text]);
        let tokens = points(spoken);
        assert!(s.first(&tokens, 12.).is_none());
        assert!(View::new(&s, 0..s.units.len(), &tokens, 0.0..12.)
            .candidates()
            .is_empty());
    }
}

#[test]
fn chapter() {
    let mut parts = vec![];
    for port in "柳湾椿潭杏浦荷洲枫溪梨湖桂泽松汀".chars() {
        let mut part = format!("🌙{port}港夜航记。");
        for cargo in "茶米盐油布糖".chars() {
            part.push_str(&format!(
                "装{cargo}的木船静静靠岸。守夜人提起竹灯，在簿子上记下水位，又向桥头招手。"
            ));
        }
        part.push_str("等所有渡客登上石阶他才收起跳板摇响最后的铜铃。\n");
        parts.push(part);
    }
    let script = Script::new(&parts.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(script.offsets.len() > 3000);
    let clean = points(&parts.concat());
    let end = clean.len() as f64;
    assert!(script.first(&clean, end).is_none());
    assert!(View::new(&script, 0..script.units.len(), &clean, 0.0..end)
        .candidates()
        .is_empty());
    let mut heard = parts.clone();
    // Replace a long suffix with unrelated repeated speech of the same
    // readable length. The other losses are in the same recognition stream.
    let units = |i: usize| {
        speech_text::units(&parts[i], None)
            .into_iter()
            .map(|u| u.normalized)
            .collect::<Vec<_>>()
    };
    let mut second = units(1);
    second.truncate(second.len() - 120);
    heard[1] = second.concat() + &"霜雪雁群".repeat(30);
    for (i, at, n) in [(4, 23, 5), (8, 45, 7), (13, units(13).len() - 22, 22)] {
        let mut words = units(i);
        words.drain(at..at + n);
        heard[i] = words.concat();
    }
    let mut words = units(10);
    words.splice(24..24, words[20..24].to_vec());
    heard[10] = words.concat();
    let mut tokens = points(&heard.concat());
    for t in &mut tokens {
        t.start /= 5.;
        t.end = t.start + 0.12;
    }
    let duration = tokens.last().unwrap().end;
    let (kind, first) = script.first(&tokens, duration).unwrap();
    assert_eq!(kind, "difference");
    assert_eq!(first.blocks, [2]);
    assert_eq!(first.scalar, 334..468);
    assert_eq!(first.utf16, 336..470);
    assert_eq!(first.seconds, 64.2..88.6);
    let hits = View::new(&script, 0..script.units.len(), &tokens, 0.0..duration).candidates();
    assert_eq!(hits.len(), 5);
    assert_eq!(first, hits[0].1);
    for (hit, (block, signal)) in hits.iter().zip([
        (2, Signal::Loop(4)),
        (5, Signal::Gap(5)),
        (9, Signal::Gap(7)),
        (11, Signal::Repeat(4)),
        (14, Signal::Gap(22)),
    ]) {
        assert_eq!(hit.0, signal);
        assert_eq!(hit.1.blocks, [block]);
        assert_eq!(hit.1.utf16.start, hit.1.scalar.start as i64 + block as i64);
        assert!(hit.1.seconds.start < hit.1.seconds.end);
    }
    let tail = script.blocks[13].end - 2;
    assert_eq!(hits[4].1.scalar, tail - 22..tail);
}

#[test]
fn shifted_windows_and_resume() {
    let s = Script::new(&["春夏秋冬风穿过竹林，", "小船靠岸"]);
    let mut tokens = points("春夏秋冬风小船靠岸");
    for t in &mut tokens {
        t.end = t.start + 0.4;
    }
    let Some(Outcome::Match(p)) = inspect(
        &s.units,
        Progress::default(),
        &tokens[..5],
        false,
        4.5,
        || false,
    ) else {
        panic!()
    };
    assert_eq!((p.cursor, p.run), (5, 5));
    // Reconstruct only persisted fields. A jittered copy overlaps the
    // checkpoint and must not count as an extra word.
    let restored = Progress {
        cursor: p.cursor,
        last: p.last,
        last_end: p.last_end,
        run: p.run,
        trailing: p.trailing,
    };
    let mut next = tokens[4..].to_vec();
    next[0].start += 0.1;
    let Some(Outcome::Review(d)) = inspect(&s.units, restored, &next, true, 9., || false) else {
        panic!()
    };
    assert_eq!(d["kind"], "gap");
    let (kind, first) = s.first(&tokens, 9.).unwrap();
    assert_eq!(kind, "gap");
    assert_eq!(d["start_utf16"], first.utf16.start);
    assert_eq!(d["end_utf16"], first.utf16.end);
    assert_eq!(first.blocks, [1]);
    let cut = View::new(&s, 0..9, &tokens[..5], 0.0..4.5).candidates();
    assert_eq!(cut[0].1.utf16, first.utf16);
    let full = points("春夏秋冬风穿过竹林小船靠岸");
    let mut jitter = full[4..].to_vec();
    jitter[0].start += 0.1;
    assert!(matches!(
        inspect(&s.units, restored, &jitter, true, 13., || false),
        Some(Outcome::Match(_))
    ));
    // Same recognizer, two contexts. Agreement only tests stability.
    for start in [1, 3] {
        let hits =
            View::new(&s, start..s.units.len(), &tokens[start..], start as f64..9.).candidates();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, first);
        // A cut that initially looked like a tail loss disappears with context.
        assert!(
            View::new(&s, start..s.units.len(), &full[start..], start as f64..13.)
                .candidates()
                .is_empty()
        );
    }
}

// Signed mono 16 kHz. Frame energy, not token spacing, defines a pause.
// Only its attribution uses anchors. Seam proximity is a separate statistic.
fn pauses(view: &View<'_>, pcm: &[i16], seams_ms: &[usize]) -> (usize, usize, usize) {
    let threshold = 32768. * 10_f64.powf(-48. / 20.);
    let quiet = pcm.chunks_exact(160).map(|frame| {
        let energy = frame.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
        energy < 160. * threshold.powi(2)
    });
    let mut start = None;
    let mut unpunctuated = 0;
    let mut long = 0;
    let mut seams = 0;
    for (frame, low) in quiet.chain([false]).enumerate() {
        let end = frame * 10;
        if low {
            start.get_or_insert(end);
            continue;
        }
        let Some(begin) = start.take() else { continue };
        if end - begin < 300 {
            continue;
        }
        let seconds = begin as f64 / 1000.0..end as f64 / 1000.0;
        let adjacent = view.pairs.windows(2).find(|pair| {
            let [(a, j), (b, k)] = [pair[0], pair[1]];
            b == a + 1
                && k == j + 1
                && view.script.units[a].range.end == view.script.units[b].range.start
                && view.recs[j].2 <= seconds.start
                && seconds.end <= view.recs[k].1
        });
        if let Some(pair) = adjacent {
            unpunctuated += 1;
            let at = view.script.units[pair[1].0].range.start;
            let loc = view.script.locate(at..at, seconds);
            println!("{VERSION} pcm-unpunctuated {loc:?}");
        }
        long += usize::from(end - begin >= 800);
        let seam = seams_ms.iter().any(|&s| s + 80 >= begin && s <= end + 80);
        seams += usize::from(seam);
        println!("{VERSION} pcm ms={begin}..{end} seam={seam}");
    }
    (unpunctuated, long, seams)
}

#[test]
fn pcm_thresholds() {
    for (text, spoken, ms, level, expected) in [
        ("甲乙", "甲乙", 290, 0, (0, 0, 0)),
        ("甲乙", "甲乙", 300, 130, (1, 0, 1)),
        ("甲乙", "甲乙", 790, 0, (1, 0, 1)),
        ("甲乙", "甲乙", 800, 0, (1, 1, 1)),
        ("甲，乙", "甲乙", 800, 0, (0, 1, 1)),
        ("甲，乙", "甲乙", 790, 0, (0, 0, 1)),
        ("甲丙乙", "甲乙", 800, 0, (0, 1, 1)),
        ("甲乙", "甲丙乙", 800, 0, (0, 1, 1)),
        ("甲乙", "甲乙", 800, 131, (0, 0, 0)),
    ] {
        let s = Script::new(&[text]);
        let mut tokens = points(spoken);
        tokens.last_mut().unwrap().start = 1.;
        tokens.last_mut().unwrap().end = 1.;
        assert!(s.first(&tokens, 1.1).is_none());
        let view = View::new(&s, 0..s.units.len(), &tokens, 0.0..1.1);
        assert!(view.candidates().is_empty());
        let mut pcm = vec![1000; 17600];
        pcm[1600..1600 + ms * 16].fill(level);
        assert_eq!(pauses(&view, &pcm, &[20]), expected);
        assert_eq!(pauses(&view, &pcm, &[19]).2, 0);
    }
}

#[test]
fn adjacent_copies() {
    for extra in 1..=4 {
        let spoken = format!("甲{}乙", "小船靠岸".repeat(extra + 1));
        let hits = replay(&["甲小船靠岸乙"], &spoken);
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].0,
            if extra == 1 {
                Signal::Repeat(4)
            } else {
                Signal::Loop(4)
            }
        );
        assert_eq!(hits[0].1.scalar, 1..1);
    }
    for (text, spoken) in [
        ("甲小船靠岸小船靠岸乙", "甲小船靠岸小船靠岸乙"),
        (
            "甲小船靠岸小船靠岸乙",
            "甲小船靠岸小船靠岸小船靠岸小船靠岸乙",
        ),
        ("甲小船靠岸丙乙", "甲小船靠岸丙小船靠岸小船靠岸乙"),
    ] {
        assert!(replay(&[text], spoken).is_empty());
    }
}

#[test]
fn sparse_with_negation() {
    let hits = replay(
        &["甲不乙丙丁戊己庚辛壬癸春夏秋冬东南西北上"],
        "甲乙山丁山己山辛山癸山夏山冬山南山山山",
    );
    assert!(hits.iter().any(|h| h.0 == Signal::Negation));
    assert!(hits
        .iter()
        .any(|h| h.0 == Signal::Sparse(9) && h.1.scalar == (0..20)));
}

#[test]
fn sparse_with_insertion() {
    let hits = replay(
        &["起甲乙丙丁戊己庚辛壬癸春夏秋冬东南西北上"],
        "起甲乙丙丁甲乙丙丁山己山辛山癸山夏山云风雨梅树石",
    );
    assert!(hits.iter().any(|h| h.0 == Signal::Repeat(4)));
    assert!(hits
        .iter()
        .any(|h| h.0 == Signal::Sparse(9) && h.1.scalar == (0..20)));
}

#[test]
fn ambiguous_tail() {
    assert_eq!(
        replay(&["甲小船靠小船靠。", "乙"], "甲小船靠乙"),
        [Candidate(
            Signal::AmbiguousGap(3),
            Location {
                blocks: vec![1],
                scalar: 1..7,
                utf16: 1..7,
                seconds: 0.0..4.0
            }
        )]
    );
}

#[test]
fn dense_shifted_windows() {
    let script = Script::new(&["春夏秋冬风穿过竹林，", "小船靠岸东南西北"]);
    let mut stream = points("春夏秋冬风小船靠岸东南西北");
    let mut clean = points("春夏秋冬风穿过竹林小船靠岸东南西北");
    for t in stream.iter_mut().chain(&mut clean) {
        t.start /= 10.;
        t.end = t.start + 0.08;
    }
    for start in [1, 3] {
        let time = start as f64 / 10.0..(start + 7) as f64 / 10.0;
        let view = View::new(&script, start..start + 11, &stream, time.clone());
        let hits = view.candidates();
        assert_eq!(view.recs.len(), 7);
        assert!(view.recs.iter().all(|r| time.contains(&r.1)));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1.seconds, 0.4..0.5);
        assert_eq!(hits[0].1.scalar, 5..9);
        assert_eq!(hits[0].1.blocks, [1]);
        assert!(View::new(&script, start..start + 7, &clean, time)
            .candidates()
            .is_empty());
    }
    // At a cut the absent outer anchor is replaced by the core boundary.
    for (units, time, expected) in [(1..9, 0.1..0.48, 0.4..0.48), (5..12, 0.45..0.8, 0.45..0.5)] {
        let hits = View::new(&script, units, &stream, time).candidates();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1.seconds, expected);
    }
}

#[test]
fn short_substitution_and_canonical_boundaries() {
    // A short equal-length replacement can cause an online review without
    // enough context to evaluate the offline 20-unit density criterion.
    let s = Script::new(&["🌙甲风过竹林乙"]);
    let tokens = points("甲石桥流水乙");
    let (kind, first) = s.first(&tokens, 6.).unwrap();
    assert_eq!(kind, "difference");
    assert_eq!(first.utf16, 3..7);
    assert!(View::new(&s, 0..6, &tokens, 0.0..6.)
        .candidates()
        .is_empty());

    // Canonically identical neighbors differ in scalar width. Invisible
    // separators still occupy source positions.
    let hits = replay(
        &["🌙甲\u{200b}ガ小船", "\u{feff}カ\u{3099}小船。乙"],
        "甲ガ小船乙",
    );
    assert_eq!(
        hits,
        [Candidate(
            Signal::AmbiguousGap(3),
            Location {
                blocks: vec![1, 2],
                scalar: 3..11,
                utf16: 4..12,
                seconds: 0.0..4.
            }
        )]
    );
}

#[test]
fn pcm_across_blocks() {
    let s = Script::new(&["甲", "乙，", "丙"]);
    let mut tokens = points("甲乙丙");
    for (t, start) in tokens.iter_mut().zip([0., 0.4, 1.3]) {
        t.start = start;
        t.end = start + 0.09;
    }
    let mut pcm = vec![1000; 1400 * 16];
    pcm[100 * 16..400 * 16].fill(0);
    pcm[500 * 16..1300 * 16].fill(0);
    let view = View::new(&s, 0..3, &tokens, 0.0..1.4);
    assert_eq!(pauses(&view, &pcm, &[250, 900]), (1, 1, 2));
    assert_eq!(s.locate(1..1, 0.1..0.4).blocks, [1, 2]);
    assert!(s.first(&tokens, 1.4).is_none());
    assert!(view.candidates().is_empty());
}
