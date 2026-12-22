//! 仅记录文本锚点，句子边界不能用作声学对齐结果。
use crate::import::decode::{
    NormalizedText, BLANK_LINES_NORMALIZATION_VERSION, MAX_CODEPOINTS, NORMALIZATION_VERSION,
};
use sha2::{Digest, Sha256};
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_SEGMENTS: usize = 200_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentError {
    InvalidLimit,
    InvalidText,
    InvalidChapters,
    SegmentLimit { limit: usize, at_least: usize },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentKind {
    Paragraph,
    Sentence,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentWarning {
    HeuristicSentences,
    LongSentence,
}

// Offsets are revision-wide. A temporary paragraph ordinal on sentences expresses
// containment for this plan only; text_segments has no parent column.
pub struct Segment {
    pub chapter_ordinal: usize,
    pub kind: SegmentKind,
    pub ordinal: usize,
    pub paragraph_ordinal: Option<usize>,
    pub display_start_cp: usize,
    pub display_end_cp: usize,
    pub spoken_start_cp: usize,
    pub spoken_end_cp: usize,
}
pub struct SegmentPlan {
    pub segments: Vec<Segment>,
    pub warnings: Vec<SegmentWarning>,
}

fn validate_text(text: &NormalizedText) -> Result<usize, SegmentError> {
    let count = text.display.chars().take(MAX_CODEPOINTS + 1).count();
    if count > MAX_CODEPOINTS
        || text.display.contains('\r')
        || text.display != text.spoken
        || text.display_length_cp != count
        || text.spoken_length_cp != count
        || !matches!(
            text.normalization_version,
            NORMALIZATION_VERSION | BLANK_LINES_NORMALIZATION_VERSION
        )
        || text.mapping.schema_version != 1
    {
        return Err(SegmentError::InvalidText);
    }
    let hash = format!("{:x}", Sha256::digest(text.display.as_bytes()));
    if text.display_sha256 != hash
        || text.spoken_sha256 != hash
        || text.mapping.display_sha256 != hash
        || text.mapping.spoken_sha256 != hash
    {
        return Err(SegmentError::InvalidText);
    }
    if count == 0 {
        if !text.mapping.spans.is_empty() {
            return Err(SegmentError::InvalidText);
        }
    } else if text.mapping.spans.len() != 1 {
        return Err(SegmentError::InvalidText);
    } else {
        let span = &text.mapping.spans[0];
        if span.kind != "copy"
            || span.display_start_cp != 0
            || span.spoken_start_cp != 0
            || span.display_end_cp != count
            || span.spoken_end_cp != count
        {
            return Err(SegmentError::InvalidText);
        }
    }
    Ok(count)
}
fn validate_chapters(text: &str, count: usize, chapters: &ChapterPlan) -> Result<(), SegmentError> {
    if chapters.chapters.len() > MAX_CHAPTERS {
        return Err(SegmentError::InvalidChapters);
    }
    let mut end = 0;
    for (index, chapter) in chapters.chapters.iter().enumerate() {
        if chapter.ordinal != index
            || chapter.start_cp != end
            || chapter.end_cp <= end
            || chapter.end_cp > count
        {
            return Err(SegmentError::InvalidChapters);
        }
        end = chapter.end_cp;
    }
    if end != count {
        return Err(SegmentError::InvalidChapters);
    }
    // Reject externally altered plans that split an extended grapheme.
    let mut cumulative = 0;
    let mut next = 0;
    for grapheme in text.graphemes(true) {
        cumulative += grapheme.chars().count();
        if let Some(chapter) = chapters.chapters.get(next) {
            if cumulative > chapter.end_cp {
                return Err(SegmentError::InvalidChapters);
            }
            if cumulative == chapter.end_cp {
                next += 1;
            }
        }
    }
    if next != chapters.chapters.len() {
        return Err(SegmentError::InvalidChapters);
    }
    Ok(())
}
struct Builder {
    segments: Vec<Segment>,
    limit: usize,
    long_sentence: bool,
}
impl Builder {
    fn push(
        &mut self,
        chapter: usize,
        kind: SegmentKind,
        ordinal: usize,
        paragraph: Option<usize>,
        start: usize,
        end: usize,
    ) -> Result<(), SegmentError> {
        if self.segments.len() >= self.limit {
            return Err(SegmentError::SegmentLimit {
                limit: self.limit,
                at_least: self.limit + 1,
            });
        }
        if kind == SegmentKind::Sentence && end - start > 3000 {
            self.long_sentence = true;
        }
        self.segments.push(Segment {
            chapter_ordinal: chapter,
            kind,
            ordinal,
            paragraph_ordinal: paragraph,
            display_start_cp: start,
            display_end_cp: end,
            spoken_start_cp: start,
            spoken_end_cp: end,
        });
        Ok(())
    }
}
fn closing(g: &str) -> bool {
    matches!(
        g,
        "\"" | "'" | "”" | "’" | "」" | "』" | "》" | "〉" | "）" | ")" | "]" | "}" | "】"
    )
}
fn punctuation(g: &str) -> bool {
    matches!(g, "。" | "！" | "？" | "!" | "?" | "." | "…")
}
fn sentence_ranges(
    builder: &mut Builder,
    chapter: usize,
    paragraph: usize,
    paragraph_start: usize,
    text: &str,
    sentence_ordinal: &mut usize,
) -> Result<(), SegmentError> {
    let mut iter = text.graphemes(true).peekable();
    let mut cp = paragraph_start;
    let mut start = cp;
    let mut pending = false;
    let mut previous = None;
    while let Some(g) = iter.next() {
        let whitespace = g.chars().all(char::is_whitespace);
        if pending && !punctuation(g) && !closing(g) && !whitespace {
            builder.push(
                chapter,
                SegmentKind::Sentence,
                *sentence_ordinal,
                Some(paragraph),
                start,
                cp,
            )?;
            *sentence_ordinal += 1;
            start = cp;
            pending = false;
        }
        let next = iter.peek().and_then(|g| g.chars().next());
        let decimal_point = g == "."
            && previous.is_some_and(|c: char| c.is_ascii_digit())
            && next.is_some_and(|c| c.is_ascii_digit());
        if punctuation(g) && !decimal_point {
            pending = true;
        }
        cp += g.chars().count();
        previous = g.chars().last();
    }
    if start < cp {
        builder.push(
            chapter,
            SegmentKind::Sentence,
            *sentence_ordinal,
            Some(paragraph),
            start,
            cp,
        )?;
        *sentence_ordinal += 1;
    }
    Ok(())
}

pub fn plan(text: &NormalizedText, chapters: &ChapterPlan) -> Result<SegmentPlan, SegmentError> {
    plan_with_limit(text, chapters, MAX_SEGMENTS)
}
/// 上限按整个正文版本计算，两种类型合计。可以调低，但不得超过书库上限。
pub fn plan_with_limit(
    text: &NormalizedText,
    chapters: &ChapterPlan,
    limit: usize,
) -> Result<SegmentPlan, SegmentError> {
    if !(1..=MAX_SEGMENTS).contains(&limit) {
        return Err(SegmentError::InvalidLimit);
    }
    let count = validate_text(text)?;
    validate_chapters(&text.display, count, chapters)?;
    let mut builder = Builder {
        segments: Vec::new(),
        limit,
        long_sentence: false,
    };
    let mut start_byte = 0;
    for chapter in &chapters.chapters {
        let cp_len = chapter.end_cp - chapter.start_cp;
        let rest = &text.display[start_byte..];
        let chapter_bytes = rest
            .char_indices()
            .nth(cp_len)
            .map_or(rest.len(), |(offset, _)| offset);
        let chapter_text = &rest[..chapter_bytes];
        let mut cp = chapter.start_cp;
        let mut sentence_ordinal = 0;
        for (paragraph_ordinal, paragraph) in chapter_text.split_inclusive('\n').enumerate() {
            let end = cp + paragraph.chars().count();
            builder.push(
                chapter.ordinal,
                SegmentKind::Paragraph,
                paragraph_ordinal,
                None,
                cp,
                end,
            )?;
            sentence_ranges(
                &mut builder,
                chapter.ordinal,
                paragraph_ordinal,
                cp,
                paragraph,
                &mut sentence_ordinal,
            )?;
            cp = end;
        }
        start_byte += chapter_bytes;
    }
    let mut warnings = if builder.segments.is_empty() {
        Vec::new()
    } else {
        vec![SegmentWarning::HeuristicSentences]
    };
    if builder.long_sentence {
        warnings.push(SegmentWarning::LongSentence);
    }
    Ok(SegmentPlan {
        segments: builder.segments,
        warnings,
    })
}

// Explicit ranges supplied by callers; no automatic chapter parsing.
const MAX_CHAPTERS: usize = 10000;
pub struct ChapterPlan {
    pub chapters: Vec<ChapterRange>,
}
pub struct ChapterRange {
    pub ordinal: usize,
    pub start_cp: usize,
    pub end_cp: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::decode::{decode, SourceEncoding};
    #[test]
    fn explicit_ranges_preserve_unicode_boundaries_and_limits() {
        let text = decode("甲😀。\n乙！".as_bytes(), SourceEncoding::Utf8).unwrap();
        let ranges = ChapterPlan {
            chapters: vec![
                ChapterRange {
                    ordinal: 0,
                    start_cp: 0,
                    end_cp: 4,
                },
                ChapterRange {
                    ordinal: 1,
                    start_cp: 4,
                    end_cp: 6,
                },
            ],
        };
        let result = plan(&text, &ranges).unwrap();
        assert!(!result.segments.is_empty());
        assert!(result.segments.iter().all(|s| s.display_end_cp <= 6));
        assert!(plan_with_limit(&text, &ranges, 1).is_err());
        let invalid = ChapterPlan {
            chapters: vec![
                ChapterRange {
                    ordinal: 0,
                    start_cp: 0,
                    end_cp: 1,
                },
                ChapterRange {
                    ordinal: 1,
                    start_cp: 1,
                    end_cp: 3,
                },
            ],
        };
        // A boundary inside a grapheme must never be accepted.
        let combined = decode("a\u{301}。".as_bytes(), SourceEncoding::Utf8).unwrap();
        assert!(plan(&combined, &invalid).is_err());
    }
}
