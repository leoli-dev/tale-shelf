//! 按 Unicode 码点计算偏移，沿扩展字素簇边界切分，并遵守各服务商的加权上限。
use super::CountRule;
use unicode_segmentation::UnicodeSegmentation;

pub fn count(text: &str, rule: &CountRule) -> usize {
    text.chars().map(|c| if matches!(rule, CountRule::CjkDouble) && matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af) { 2 } else { 1 }).sum()
}
pub fn readable(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_alphanumeric() || matches!(c as u32, 0x1f000..=0x1faff | 0x2600..=0x27bf))
}
fn closing(s: &str) -> bool {
    matches!(
        s,
        "\"" | "'" | "”" | "’" | "」" | "』" | "》" | "〉" | "）" | ")" | "]" | "}" | "】"
    )
}

pub fn chunk(
    text: &str,
    limit: usize,
    rule: &CountRule,
) -> Result<Vec<(usize, usize)>, &'static str> {
    if !readable(text) {
        return Err("NOTHING_TO_READ");
    }
    if limit == 0 {
        return Err("INVALID_REQUEST");
    }
    let gs: Vec<_> = text.graphemes(true).collect();
    let mut offsets = vec![0];
    let mut weights = vec![0];
    for g in &gs {
        let weight = count(g, rule);
        if weight > limit {
            return Err("INVALID_REQUEST");
        }
        offsets.push(offsets.last().unwrap() + g.chars().count());
        weights.push(weights.last().unwrap() + weight);
    }
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    while start < gs.len() {
        let mut end = start;
        while end < gs.len() && weights[end + 1] - weights[start] <= limit {
            end += 1;
        }
        let mut cut = end;
        if end < gs.len() {
            for level in 0..3 {
                let found = (start + 1..=end).rev().find(|&i| match level {
                    0 => gs[i - 1].contains('\n'),
                    1 => {
                        let mut j = i;
                        while j > start && closing(gs[j - 1]) {
                            j -= 1;
                        }
                        j > start
                            && matches!(
                                gs[j - 1],
                                "。" | "！" | "？" | "!" | "?" | "；" | ";" | "…" | "."
                            )
                            && (i == gs.len() || !closing(gs[i]))
                    }
                    _ => matches!(gs[i - 1], "，" | "," | "、"),
                });
                if let Some(i) = found {
                    cut = i;
                    break;
                }
            }
        }
        out.push((start, cut));
        start = cut;
    }
    // Fold unreadable spans in either direction only when the strict limit fits.
    let mut i = 0;
    while i < out.len() {
        let (a, b) = out[i];
        if !readable(&gs[a..b].concat()) {
            if i > 0 && weights[b] - weights[out[i - 1].0] <= limit {
                out[i - 1].1 = b;
                out.remove(i);
                continue;
            }
            if i + 1 < out.len() && weights[out[i + 1].1] - weights[a] <= limit {
                out[i + 1].0 = a;
                out.remove(i);
                continue;
            }
        }
        i += 1;
    }
    Ok(out
        .into_iter()
        .map(|(a, b)| (offsets[a], offsets[b]))
        .collect())
}
