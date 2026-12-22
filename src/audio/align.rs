//! 移植自 AudioBookMaker `66c33c1` 的 `Aligner.swift`，不执行输入输出操作。
use super::{audio_timings::Span, speech_text};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Limits {
    /// 单个窗口允许的动态规划单元数，超出后改用贪心算法。每个单元用两位记录回溯路径，
    /// 默认上限为 8 MB。
    pub max_cells: i64,
    #[serde(rename = "maxWindowUTF16")]
    pub max_window_utf16: i64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_cells: 32_000_000,
            max_window_utf16: 4_000,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RecToken {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

pub fn align(
    text: &str,
    tokens: &[RecToken],
    chunks: Option<&[Span]>,
    duration: f64,
    limits: Limits,
) -> Vec<Span> {
    align_cancellable(text, tokens, chunks, duration, limits, || false)
}

/// 取消检查点与 Swift 的 `Task.isCancelled` 一致。即使在最后一个窗口收到取消请求，
/// 动态规划函数也会返回空锚点列表。
pub fn align_cancellable(
    text: &str,
    tokens: &[RecToken],
    chunks: Option<&[Span]>,
    duration: f64,
    limits: Limits,
    cancelled: impl Fn() -> bool,
) -> Vec<Span> {
    align_cancellable_with_evidence(text, tokens, chunks, duration, limits, cancelled).spans
}
#[derive(Default)]
pub struct Alignment {
    pub spans: Vec<Span>,
    /// 分窗对齐在插值前选中的真实词项配对。把时间均摊给未匹配项得到的区间不作为证据。
    pub matched_anchors: usize,
    /// 按对齐窗口（分块）顺序记录完整性统计。统计不改动时间区间，结果仍与 Swift 实现一致。
    pub windows: Vec<WindowStat>,
    /// 所有窗口的 `WindowStat::unspoken` 之和。
    pub unspoken_units: usize,
}
/// 记录窗口内原文单元总数和未读单元数。先保证时间区间单调，再检查最终结果。
/// 若连续至少 [`UNSPOKEN_MIN_RUN`] 个单元经线性插值后被挤入不超过 [`UNSPOKEN_MAX_DURATION`] 秒的区间，
/// 就判为识别结果中缺失的原文，用于对齐完整性检查。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowStat {
    pub units: usize,
    pub unspoken: usize,
}
pub const UNSPOKEN_MAX_DURATION: f64 = 0.010;
pub const UNSPOKEN_MIN_RUN: usize = 8;
pub fn align_cancellable_with_evidence(
    text: &str,
    tokens: &[RecToken],
    chunks: Option<&[Span]>,
    duration: f64,
    limits: Limits,
    cancelled: impl Fn() -> bool,
) -> Alignment {
    let mut matched_anchors = 0;
    let length = text.encode_utf16().count() as i64;
    let windows: Vec<Span> = match chunks.filter(|c| !c.is_empty()) {
        Some(chunks) => chunks
            .iter()
            .filter_map(|c| {
                let (lo, hi) = (c.lower().max(0), c.upper().min(length));
                (lo < hi).then(|| Span::new(lo, hi, c.start, swift_max(c.start, c.end)))
            })
            .collect(),
        None => vec![Span::new(0, length, 0., swift_max(0., duration))],
    };
    let mut out = Vec::new();
    let mut window_stats = Vec::new();
    let mut window_slices: Vec<(usize, usize)> = Vec::new();
    for window in windows {
        let slice_start = out.len();
        let bound = limits.max_window_utf16.max(1);
        let len = window.upper() - window.lower();
        let count = ((len as f64 / bound as f64).ceil() as i64).max(1);
        for index in 0..count {
            if cancelled() {
                return Alignment::default();
            }
            let lo = window.lower() + index * bound;
            let hi = window.upper().min(lo.saturating_add(bound));
            let span = swift_max(0., window.end - window.start);
            let (start, end) = if len > bound {
                (
                    window.start + span * (lo - window.lower()) as f64 / len as f64,
                    window.start + span * (hi - window.lower()) as f64 / len as f64,
                )
            } else {
                (window.start, window.end)
            };
            let refs = speech_text::units(text, Some(lo..hi));
            if refs.is_empty() {
                continue;
            }
            let (recs, pairs) = match_window(&refs, tokens, start, end, limits, &cancelled);
            let mut anchors = vec![None; refs.len()];
            for (i, j) in pairs {
                anchors[i] = Some((recs[j].1, recs[j].2));
            }
            let mut times = vec![(start, end); refs.len()];
            let matched: Vec<_> = anchors
                .iter()
                .enumerate()
                .filter_map(|(i, a)| a.map(|_| i))
                .collect();
            matched_anchors += matched.len();
            if matched.is_empty() {
                spread(&refs, start, end, &mut times);
            } else {
                for &i in &matched {
                    times[i] = anchors[i].unwrap();
                }
                let first = matched[0];
                let last = *matched.last().unwrap();
                spread(
                    &refs[..first],
                    start,
                    anchors[first].unwrap().0,
                    &mut times[..first],
                );
                spread(
                    &refs[last + 1..],
                    anchors[last].unwrap().1,
                    end,
                    &mut times[last + 1..],
                );
                for pair in matched.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    spread(
                        &refs[a + 1..b],
                        anchors[a].unwrap().1,
                        anchors[b].unwrap().0,
                        &mut times[a + 1..b],
                    );
                }
            }
            for (i, unit) in refs.iter().enumerate() {
                let upper = refs
                    .get(i + 1)
                    .map(|u| u.range.start)
                    .unwrap_or(hi)
                    .max(unit.range.end);
                out.push(Span::new(unit.range.start, upper, times[i].0, times[i].1));
            }
        }
        if out.len() > slice_start {
            window_stats.push(WindowStat {
                units: out.len() - slice_start,
                unspoken: 0,
            });
            window_slices.push((slice_start, out.len() - slice_start));
        }
    }
    let mut floor = 0.;
    for s in &mut out {
        let mut start = swift_max(s.start, floor);
        let mut end = swift_max(s.end, start);
        if !start.is_finite() {
            start = floor;
        }
        if !end.is_finite() {
            end = start;
        }
        s.start = start;
        s.end = end;
        floor = start;
    }
    // gate metric on the finalized spans: consecutive runs of at
    // least UNSPOKEN_MIN_RUN units squeezed to UNSPOKEN_MAX_DURATION or
    // less were text the audio never spoke. Runs are detected globally
    // (matching the offline replay), then attributed to their window.
    let mut flagged = vec![false; out.len()];
    let mut i = 0;
    while i < out.len() {
        let mut j = i;
        while j < out.len() && out[j].end - out[j].start <= UNSPOKEN_MAX_DURATION {
            j += 1;
        }
        if j - i >= UNSPOKEN_MIN_RUN {
            for flag in flagged.iter_mut().take(j).skip(i) {
                *flag = true;
            }
        }
        i = j.max(i + 1);
    }
    for (stat, (start, len)) in window_stats.iter_mut().zip(window_slices) {
        stat.unspoken = flagged[start..start + len].iter().filter(|f| **f).count();
    }
    let unspoken_units = window_stats.iter().map(|w| w.unspoken).sum();
    Alignment {
        spans: out,
        matched_anchors,
        windows: window_stats,
        unspoken_units,
    }
}

pub(crate) mod quality;

type Recognition = (String, f64, f64);
type Anchor = (usize, usize);

/// 插值前保留以原文单元为坐标的词项配对。离线质检也使用这套单窗口对齐逻辑。
fn match_window(
    refs: &[speech_text::Unit],
    tokens: &[RecToken],
    start: f64,
    end: f64,
    limits: Limits,
    cancelled: &impl Fn() -> bool,
) -> (Vec<Recognition>, Vec<Anchor>) {
    let recs = recognition(tokens, start, end);
    let pairs = lexical_pairs(refs, &recs, limits, cancelled);
    (recs, pairs)
}
fn recognition(tokens: &[RecToken], start: f64, end: f64) -> Vec<Recognition> {
    let mut recs = Vec::new();
    for token in tokens
        .iter()
        .filter(|t| t.end >= start - 0.35 && t.start <= end + 0.35)
    {
        let cores = speech_text::cores(&token.text);
        let total: usize = cores.iter().map(|c| speech_text::character_count(c)).sum();
        let mut consumed = 0;
        for core in cores {
            let time = token.start
                + swift_max(0., token.end - token.start) * consumed as f64 / total as f64;
            consumed += speech_text::character_count(&core);
            recs.push((
                speech_text::normalize(&core),
                time,
                token.start
                    + swift_max(0., token.end - token.start) * consumed as f64 / total as f64,
            ));
        }
    }
    recs
}
fn lexical_pairs(
    refs: &[speech_text::Unit],
    recs: &[Recognition],
    limits: Limits,
    cancelled: &impl Fn() -> bool,
) -> Vec<Anchor> {
    // Swift String equality is canonically equivalent, even when Foundation
    // folding leaves non-Latin combining sequences in their original form.
    let a_keys: Vec<String> = refs.iter().map(|u| u.normalized.nfd().collect()).collect();
    let b_keys: Vec<String> = recs.iter().map(|u| u.0.nfd().collect()).collect();
    let a: Vec<_> = a_keys.iter().map(String::as_str).collect();
    let b: Vec<_> = b_keys.iter().map(String::as_str).collect();
    let mut pairs = matches(&a, &b, limits.max_cells, cancelled);
    pairs.retain(|&(i, _)| !a[i].is_empty());
    pairs
}

// Swift max returns its first argument when the comparison is unordered.
pub(crate) fn swift_max(a: f64, b: f64) -> f64 {
    if a < b {
        b
    } else {
        a
    }
}
/// 在 `[from, to]` 上为未匹配单元线性插值。时间与 Swift 移植版保持一致，
/// 待区间确定后再统计未读单元，见 `Alignment::windows`。
fn spread(units: &[speech_text::Unit], from: f64, to: f64, times: &mut [(f64, f64)]) {
    let lengths: Vec<_> = units
        .iter()
        .map(|u| speech_text::character_count(&u.normalized).max(1))
        .collect();
    let total: usize = lengths.iter().sum();
    let mut consumed = 0;
    for (i, len) in lengths.into_iter().enumerate() {
        let start = from + swift_max(0., to - from) * consumed as f64 / total as f64;
        consumed += len;
        times[i] = (
            start,
            from + swift_max(0., to - from) * consumed as f64 / total as f64,
        );
    }
}
fn matches(
    a: &[&str],
    b: &[&str],
    max_cells: i64,
    cancelled: &impl Fn() -> bool,
) -> Vec<(usize, usize)> {
    match_prefix(a, b, max_cells, cancelled, false)
}

// A streaming recognition window has no known reference end. Use the same
// scores and traceback as the aligner, leaving the unused suffix unpenalized.
fn match_prefix(
    a: &[&str],
    b: &[&str],
    max_cells: i64,
    cancelled: &impl Fn() -> bool,
    open_end: bool,
) -> Vec<Anchor> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return vec![];
    }
    if (n + 1)
        .checked_mul(m + 1)
        .is_none_or(|c| c > max_cells.max(1) as usize)
    {
        let mut positions: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, v) in b.iter().enumerate() {
            positions.entry(v).or_default().push(i);
        }
        let mut next = 0;
        let mut result = Vec::new();
        for (i, v) in a.iter().enumerate() {
            if cancelled() {
                return vec![];
            }
            let Some(candidates) = positions.get(v) else {
                continue;
            };
            let Some(&j) = candidates.get(candidates.partition_point(|&j| j < next)) else {
                continue;
            };
            next = j + 1;
            result.push((i, j));
        }
        return result;
    }
    // Same scores and tie-breaking as the full Swift matrix, but only two score
    // rows plus a 2-bit traceback per cell: 32M cells fit the 8 MB that 1M i64
    // cells used to, so whole TTS chunks no longer fall back to greedy matching.
    const DIAG: u8 = 0;
    const UP: u8 = 1;
    const LEFT: u8 = 2;
    let mut moves = vec![0u8; (n * m).div_ceil(4)];
    let mut prev: Vec<i64> = (0..=m as i64).map(|j| -j).collect();
    let mut row = vec![0i64; m + 1];
    let mut endpoint = (0, prev[m]);
    for i in 1..=n {
        if cancelled() {
            return vec![];
        }
        row[0] = -(i as i64);
        for j in 1..=m {
            let diag = prev[j - 1] + if a[i - 1] == b[j - 1] { 2 } else { -1 };
            let best = diag.max(prev[j] - 1).max(row[j - 1] - 1);
            let step = if best == diag {
                DIAG
            } else if best == prev[j] - 1 {
                UP
            } else {
                LEFT
            };
            let cell = (i - 1) * m + (j - 1);
            moves[cell / 4] |= step << (2 * (cell % 4));
            row[j] = best;
        }
        if row[m] > endpoint.1 {
            endpoint = (i, row[m]);
        }
        std::mem::swap(&mut prev, &mut row);
    }
    let (mut i, mut j) = (if open_end { endpoint.0 } else { n }, m);
    let mut pairs = Vec::new();
    while i > 0 && j > 0 {
        let cell = (i - 1) * m + (j - 1);
        match (moves[cell / 4] >> (2 * (cell % 4))) & 3 {
            DIAG => {
                if a[i - 1] == b[j - 1] {
                    pairs.push((i - 1, j - 1));
                }
                i -= 1;
                j -= 1;
            }
            UP => i -= 1,
            _ => j -= 1,
        }
    }
    pairs.reverse();
    pairs
}

#[cfg(test)]
mod tests {
    #[test]
    fn interpolation_can_cover_three_missing_characters_without_anchor_evidence() {
        let tokens = [
            super::RecToken {
                text: "灯".into(),
                start: 0.,
                end: 0.3,
            },
            super::RecToken {
                text: "灭".into(),
                start: 1.18,
                end: 1.5,
            },
        ];
        let result = super::align_cancellable_with_evidence(
            "灯不应该灭",
            &tokens,
            None,
            1.5,
            super::Limits::default(),
            || false,
        );
        assert_eq!(result.matched_anchors, 2);
        assert_eq!(result.spans.len(), 5);
        for span in &result.spans[1..4] {
            assert!((span.end - span.start - 0.88 / 3.).abs() < 1e-6);
        }
        assert_eq!(result.unspoken_units, 0);
    }

    /// 保留原来的完整矩阵动态规划实现，以验证压缩回溯选出的配对完全相同，
    /// 包括分数相等时的取舍。
    fn full_matrix(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
        let (n, m) = (a.len(), b.len());
        let mut dp = vec![vec![0i64; m + 1]; n + 1];
        for (i, row) in dp.iter_mut().enumerate() {
            row[0] = -(i as i64);
        }
        for j in 0..=m {
            dp[0][j] = -(j as i64);
        }
        for i in 1..=n {
            for j in 1..=m {
                let diag = dp[i - 1][j - 1] + if a[i - 1] == b[j - 1] { 2 } else { -1 };
                dp[i][j] = diag.max(dp[i - 1][j] - 1).max(dp[i][j - 1] - 1);
            }
        }
        let (mut i, mut j) = (n, m);
        let mut pairs = Vec::new();
        while i > 0 && j > 0 {
            let diag = dp[i - 1][j - 1] + if a[i - 1] == b[j - 1] { 2 } else { -1 };
            if dp[i][j] == diag {
                if a[i - 1] == b[j - 1] {
                    pairs.push((i - 1, j - 1));
                }
                i -= 1;
                j -= 1;
            } else if dp[i][j] == dp[i - 1][j] - 1 {
                i -= 1;
            } else {
                j -= 1;
            }
        }
        pairs.reverse();
        pairs
    }

    #[test]
    fn packed_traceback_matches_full_matrix() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let alphabet = ["a", "b", "c", "d", "e", "f", "g", "h", ""];
        for case in 0..2_000 {
            let k = 2 + case % (alphabet.len() - 1);
            let n = (next() % 40) as usize;
            let m = (next() % 40) as usize;
            let a: Vec<&str> = (0..n).map(|_| alphabet[next() as usize % k]).collect();
            let b: Vec<&str> = (0..m).map(|_| alphabet[next() as usize % k]).collect();
            let want = if n == 0 || m == 0 {
                vec![]
            } else {
                full_matrix(&a, &b)
            };
            assert_eq!(
                super::matches(&a, &b, i64::MAX, &|| false),
                want,
                "{a:?} {b:?}"
            );
        }
    }
}
