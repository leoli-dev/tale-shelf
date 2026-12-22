//! 按已冻结的朗读策略向 CosyVoice 3 提供普通话读音提示。合成时每个提示替换一个原文码点，
//! 正文、进度、修复范围和字幕仍以原版本为准。
use unicode_segmentation::UnicodeSegmentation;

// Only finals represented by a single native CosyVoice 3 token are safe.
// Keep this explicit. Inventing a spelling can make the model read brackets.
const FINALS: &str = "
a ai an ang ao e ei en eng i ian in ing iu o ong ou u uang ue un uo
ià iàn iàng iào iá ián iáng iáo iè ié iòng ióng iù iú iā iān iāng iāo iē iě iōng iū iǎ iǎn iǎng iǎo iǒng iǔ
uà uài uàn uàng uá uái uán uáng uè ué uì uí uò uó uā uāi uān uāng uē uī uǎ uǎi uǎn uǎng uǐ uǒ vè
à ài àn àng ào á ái án áng áo è èi èn èng èr é éi én éng ér
ì ìn ìng í ín íng ò òng òu ó óng óu ù ùn ú ún ā āi ān āng āo ē ēi ēn ēng
ě ěi ěn ěng ěr ī īn īng ō ōng ōu ū ūn ǎ ǎi ǎn ǎng ǎo ǐ ǐn ǐng ǒ ǒng ǒu ǔ ǔn ǘ ǚ ǜ";

// The [e] token after [zh], [d] or [l] can produce an unrelated m-initial
// sound. Leave these neutral syllables in context even on AI retakes.
// Manual and already frozen rules still use the full tokenizer below.
pub(in crate::tts) fn allow_ai_hint(pinyin: &str) -> bool {
    !matches!(pinyin, "zhe5" | "de5" | "le5")
}

pub(super) fn phoneme(input: &str) -> Option<String> {
    let (initial, last) = super::script::syllable(input)?;
    let mut result = String::new();
    if !initial.is_empty() {
        result.push_str(&format!("[{initial}]"))
    }
    if !FINALS.split_whitespace().any(|s| s == last) {
        return None;
    }
    result.push_str(&format!("[{last}]"));
    Some(result)
}

pub(crate) fn valid_seed(n: i64) -> bool {
    (0..=i64::from(i32::MAX)).contains(&n)
}

/// 只持久化同一不可变版本中的码点偏移。标识某次录音的短语不随请求发送给服务商。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct SeedRange {
    start: usize,
    end: usize,
    seed: i64,
}

impl SeedRange {
    pub(super) fn valid(&self) -> bool {
        self.start < self.end && valid_seed(self.seed)
    }

    pub(super) fn at(&self, start: usize, end: usize) -> Option<i64> {
        (start <= self.start && self.end <= end).then_some(self.seed)
    }
}

pub(crate) fn seed_ranges(text: &str, raw: &str) -> Option<Vec<SeedRange>> {
    if raw.chars().count() > 2048 {
        return None;
    }
    let mut anchors = Vec::new();
    let mut boundaries = vec![false; text.len() + 1];
    for (at, _) in text.grapheme_indices(true) {
        boundaries[at] = true;
    }
    boundaries[text.len()] = true;
    for line in raw.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (number, rest) = line.split_once(char::is_whitespace)?;
        let phrase = rest.trim();
        if anchors.len() == 32
            || !number.bytes().all(|b| b.is_ascii_digit())
            || !phrase.chars().any(char::is_alphanumeric)
            || phrase.chars().any(char::is_control)
        {
            return None;
        }
        // match_indices skips overlapping matches (e.g. 哈哈 in 哈哈哈).
        let mut matches = text.char_indices().filter(|&(i, _)| {
            boundaries[i] && text[i..].starts_with(phrase) && boundaries[i + phrase.len()]
        });
        let offset = matches.next()?.0;
        if matches.next().is_some() {
            return None;
        }
        let start = text[..offset].chars().count();
        let anchor = SeedRange {
            start,
            end: start + phrase.chars().count(),
            seed: number.parse().ok()?,
        };
        if !anchor.valid() {
            return None;
        }
        anchors.push(anchor);
    }
    anchors.sort_unstable_by_key(|a| a.start);
    (!anchors.is_empty()).then_some(anchors)
}

/// 只有同时出现明确国名和投降语境时才采用军事义。避免只凭单个“降”字或其后一个字猜测读音。
pub(super) fn surrender(rest: &str) -> bool {
    let Some(rest) = rest.strip_prefix('降') else {
        return false;
    };
    let mut chars = rest.chars();
    if !chars
        .next()
        .is_some_and(|c| "秦齐齊楚赵趙魏韩韓燕汉漢吴吳蜀晋晉隋唐宋辽遼金元明清周梁陈陳".contains(c))
    {
        return false;
    }
    let suffix = chars.as_str();
    ["之心", "之意", "之计", "之計", "之志", "为臣", "為臣"]
        .iter()
        .any(|s| suffix.starts_with(s))
}

#[cfg(test)]
mod tests {
    use super::super::script::valid;
    use super::*;
    #[test]
    fn only_supported_sound_sequences_can_be_sent() {
        for (spelling, expected) in [
            ("li3", "[l][ǐ]"),
            ("ye4", "[y][è]"),
            ("xiang2", "[x][iáng]"),
            ("zhi4", "[zh][ì]"),
            ("chong2", "[ch][óng]"),
            ("gui1", "[g][uī]"),
            ("liu2", "[l][iú]"),
            ("nv3", "[n][ǚ]"),
            ("er2", "[ér]"),
            ("de5", "[d][e]"),
        ] {
            assert_eq!(phoneme(spelling).as_deref(), Some(expected));
        }
        for bad in [
            "",
            "x",
            "x5",
            "1",
            "降3",
            "[x][iáng]",
            "de6",
            "shua99",
            "<|x|>",
            "Liu2",
            "a1b2",
            "zuo0",
        ] {
            assert!(phoneme(bad).is_none());
        }
        for bad in [
            " ",
            "江",
            "渔火 yu2",
            "江 a1 a3",
            "江 [breath]",
            "A a1",
            "江 jiang1\n江 jiang4",
            "江\n水 shui3",
            "一二三四五六七八九 - - - - - - - - -",
        ] {
            assert!(!valid(bad));
        }
        let excess = (0..33)
            .map(|i| format!("{} a1\n", char::from_u32(0x4e00 + i).unwrap()))
            .collect::<String>();
        assert!(!valid(&excess));
    }
}
