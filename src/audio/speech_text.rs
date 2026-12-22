//! 兼容 Swift 的 `Character` 分段和 Foundation 字符折叠规则。
use serde::Deserialize;
use std::{collections::HashMap, ops::Range, sync::OnceLock};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub normalized: String,
    pub range: Range<i64>,
}
#[derive(Deserialize)]
struct Tables {
    folding: HashMap<String, String>,
    word: Vec<[u32; 2]>,
    extend: Vec<[u32; 2]>,
    whitespace: Vec<[u32; 2]>,
}
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        serde_json::from_str(include_str!("speech_text_tables.json"))
            .expect("generated Foundation tables")
    })
}
fn contains(ranges: &[[u32; 2]], c: char) -> bool {
    let v = c as u32;
    let index = ranges.partition_point(|r| r[1] <= v);
    ranges.get(index).is_some_and(|r| r[0] <= v)
}
pub fn character_count(s: &str) -> usize {
    s.graphemes(true).count()
}
pub fn is_cjk(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x4e00..=0x9fff | 0x3400..=0x4dbf | 0x20000..=0x2a6df | 0xf900..=0xfaff | 0x3040..=0x309f | 0x30a0..=0x30ff | 0xac00..=0xd7af))
}
pub fn is_word_character(s: &str) -> bool {
    !s.is_empty() && !is_cjk(s) && s.chars().all(|c| contains(&tables().word, c))
}
pub(crate) fn is_whitespace(c: char) -> bool {
    contains(&tables().whitespace, c)
}

pub fn normalize(text: &str) -> String {
    // CFStringFold consumes a starter and following Grapheme_Extend scalars.
    // It strips all following marks for Roman/Greek/Cyrillic starters; for other
    // unchanged starters it strips only the first mark when that mark <= 050F.
    let mut chars = text.chars().peekable();
    let mut out = String::new();
    while let Some(base) = chars.next() {
        // CFStringFold's cluster helper returns immediately for U+0000.
        if base == '\0' {
            out.push(base);
            continue;
        }
        let key = (base as u32).to_string();
        let mapped = tables().folding.get(&key);
        let folded = mapped.cloned().unwrap_or_else(|| base.to_string());
        let strip = folded.chars().last().is_some_and(|c| (c as u32) < 0x510);
        out.push_str(&folded);
        let mut first = true;
        let mut marks = String::new();
        while chars.peek().is_some_and(|&c| contains(&tables().extend, c)) {
            let c = chars.next().unwrap();
            if !(strip || first && mapped.is_none() && (c as u32) <= 0x50f) {
                marks.push(c);
            }
            first = false;
        }
        out.extend(marks.nfd());
    }
    out
}

/// 按 `NSString` 规则截取子串，包括用替代字符处理被截断的代理对。
pub(crate) fn substring(text: &str, range: Range<i64>) -> String {
    let utf16: Vec<_> = text.encode_utf16().collect();
    substring_utf16(&utf16, range)
}
pub(crate) fn substring_utf16(utf16: &[u16], range: Range<i64>) -> String {
    let lower = range.start.max(0) as usize;
    let upper = (range.end.max(lower as i64) as usize).min(utf16.len());
    if lower >= upper {
        return String::new();
    }
    String::from_utf16_lossy(&utf16[lower..upper])
}
pub fn units(text: &str, range: Option<Range<i64>>) -> Vec<Unit> {
    let requested = range.unwrap_or(0..text.encode_utf16().count() as i64);
    let lower = requested.start.max(0);
    let substring = substring(text, lower..requested.end);
    let mut offset = lower;
    let mut start = lower;
    let mut buffer = String::new();
    let mut result = Vec::new();
    fn flush(buffer: &mut String, start: i64, offset: i64, out: &mut Vec<Unit>) {
        if !buffer.is_empty() {
            out.push(Unit {
                normalized: normalize(buffer),
                range: start..offset,
            });
            buffer.clear();
        }
    }
    for ch in substring.graphemes(true) {
        let width = ch.encode_utf16().count() as i64;
        if is_cjk(ch) {
            flush(&mut buffer, start, offset, &mut result);
            result.push(Unit {
                normalized: normalize(ch),
                range: offset..offset + width,
            });
        } else if is_word_character(ch) {
            if buffer.is_empty() {
                start = offset;
            }
            buffer.push_str(ch);
        } else {
            flush(&mut buffer, start, offset, &mut result);
        }
        offset += width;
    }
    flush(&mut buffer, start, offset, &mut result);
    result
}
pub(crate) fn cores(text: &str) -> Vec<String> {
    let mut cores = Vec::new();
    let mut buffer = String::new();
    for ch in text.graphemes(true) {
        if is_cjk(ch) {
            if !buffer.is_empty() {
                cores.push(std::mem::take(&mut buffer));
            }
            cores.push(ch.to_owned());
        } else if is_word_character(ch) {
            buffer.push_str(ch);
        } else if !buffer.is_empty() {
            cores.push(std::mem::take(&mut buffer));
        }
    }
    if !buffer.is_empty() {
        cores.push(buffer);
    }
    cores
}
