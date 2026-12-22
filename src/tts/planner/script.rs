//! 共用朗读文本、原文偏移和受保护词。只有明确选择的读音编码器可引入控制标记。
use super::cosy;
use pinyin::ToPinyinMulti;
use std::{collections::HashMap, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Pronunciation {
    Cosy,
    QwenRetake,
    QwenHomophone,
    QwenParticle,
}

impl Pronunciation {
    // Qwen's tokenizer can read Latin letters out loud. For an already
    // validated single-syllable correction, prefer a common, unambiguous
    // Han character when the local dictionary has one.
    pub(crate) fn preferred(self, rule: &str) -> Self {
        if self != Self::QwenRetake {
            return self;
        }
        let mut fields = rule.split_whitespace();
        let phrase = fields.next().unwrap_or_default();
        let mut targets = phrase.chars().zip(fields).filter(|(_, p)| *p != "-");
        match (targets.next(), targets.next()) {
            (Some(('地' | '得', "de5")), None) => Self::QwenParticle,
            (Some((_, p)), None) if homophone(p).is_some() => Self::QwenHomophone,
            _ => self,
        }
    }

    fn encode(self, source: char, pinyin: &str) -> Option<String> {
        match self {
            Self::Cosy => cosy::phoneme(pinyin),
            Self::QwenHomophone => homophone(pinyin).map(|c| c.to_string()),
            // 的 has several readings. This separate trial is available only
            // after the same neutral particle is flagged in two recordings.
            Self::QwenParticle => {
                (matches!(source, '地' | '得') && pinyin == "de5").then(|| "的".to_owned())
            }
            // Base tokenizes this as ordinary text. Only a reviewed alternative
            // can try a single marked syllable. Never emit brackets or digits.
            Self::QwenRetake => {
                if pinyin.ends_with('5') {
                    return None;
                }
                let (initial, last) = syllable(pinyin)?;
                Some(format!("{initial}{}", last.replace('v', "ü")))
            }
        }
    }
}

pub(crate) fn spellings(c: char) -> Vec<String> {
    let mut options = Vec::new();
    if let Some(all) = c.to_pinyin_multi() {
        for p in all {
            let mut raw = p.with_tone_num_end().replace('ü', "v");
            if !raw.ends_with(|c: char| c.is_ascii_digit()) {
                raw.push('5');
            }
            options.push(raw);
        }
    }
    options.sort();
    options.dedup();
    options
}

// Traditional Qwen input can lose entire syllables. Use the local
// character/phrase dictionary, without regional vocabulary replacement.
// Do not infer the script from one variant. Reject the whole suggestion
// if a change shifts offsets or has no shared Mandarin reading.
pub(super) fn simplified_copy(text: &str) -> Option<String> {
    if text.is_ascii() || text.graphemes(true).any(|g| g.chars().nth(1).is_some()) {
        return None;
    }
    let copy = hanconv::tw2s(text);
    if text.len() != copy.len() || text.chars().count() != copy.chars().count() {
        return None;
    }
    let mut changes = 0;
    for (old, new) in text.chars().zip(copy.chars()).filter(|(a, b)| a != b) {
        let readings = spellings(new);
        if old.len_utf8() != new.len_utf8() || !spellings(old).iter().any(|r| readings.contains(r))
        {
            return None;
        }
        changes += 1;
    }
    (changes >= 2).then_some(copy)
}

// Build a stable index from common GB 2312 level-one characters. A letter in
// the book, an AI-supplied replacement or an ambiguous character can never
// extend this index. The full numbered syllable includes the lexical tone.
fn homophone(pinyin: &str) -> Option<char> {
    static INDEX: LazyLock<HashMap<String, char>> = LazyLock::new(|| {
        let mut map = HashMap::new();
        for row in 0xb0..=0xd7 {
            for col in 0xa1..=0xfe {
                if row == 0xd7 && col > 0xf9 {
                    break;
                }
                let bytes = [row, col];
                if let Some(decoded) =
                    encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(&bytes)
                {
                    if let Some(c) = decoded.chars().next() {
                        if let [only] = spellings(c).as_slice() {
                            map.entry(only.clone()).or_insert(c);
                        }
                    }
                }
            }
        }
        map
    });
    if pinyin.ends_with('5') {
        return None;
    }
    INDEX.get(pinyin).copied()
}

fn target<'a>(text: &str, rule: &'a str) -> Option<(usize, &'a str)> {
    let mut fields = rule.split_whitespace();
    let phrase = fields.next()?;
    let mut hits = text
        .char_indices()
        .filter(|(i, _)| text[*i..].starts_with(phrase));
    let (start, _) = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    let mut readings = phrase.char_indices().zip(fields).filter(|(_, r)| *r != "-");
    let ((pos, _), sound) = readings.next()?;
    readings.next().is_none().then_some((start + pos, sound))
}

// A listener can use a different phrase for the same occurrence. Match
// both the position in this packet and the requested pronunciation.
pub(crate) fn same_target(text: &str, first: &str, second: &str) -> bool {
    target(text, first).is_some_and(|a| Some(a) == target(text, second))
}

// A validated rule can disambiguate which occurrence to listen for.
// Return only a unique phrase sliced from the book, never the reading.
pub(crate) fn repeated_target_phrase<'a>(text: &'a str, rule: &str) -> Option<&'a str> {
    let word = rule.split_whitespace().next()?;
    let (pos, _) = target(text, rule)?;
    let letter = text.get(pos..)?.chars().next()?;
    if !(2..=8).contains(&word.chars().count())
        || word.matches(letter).count() != 1
        || text.matches(letter).nth(1).is_none()
    {
        return None;
    }
    let start = text.find(word)?;
    text.get(start..start + word.len())
}

// The first retake can expose another misreading. Preserve the first
// dictionary substitution only when both independently validated rules
// still match and affect exactly the two requested offsets. Overlapping
// phrases can shadow one another during rendering.
pub(crate) fn paired_homophones(text: &str, first: &str, second: &str) -> Option<String> {
    let (a, _) = target(text, first)?;
    let (b, _) = target(text, second)?;
    let pair = format!("{first}\n{second}");
    let rendered = Script::render(text, Some(Pronunciation::QwenHomophone), Some(&pair))?;
    let changes = text
        .char_indices()
        .zip(rendered.input.chars())
        .filter_map(|((i, old), new)| (old != new).then_some(i));
    changes.eq([a.min(b), a.max(b)]).then_some(pair)
}

const INITIALS: &[&str] = &[
    "zh", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x", "r",
    "z", "c", "s", "y", "w",
];

pub(super) fn syllable(input: &str) -> Option<(&str, String)> {
    let (tone, base) = input.as_bytes().split_last()?;
    let n = usize::from(tone.checked_sub(b'1')?);
    if n > 4 || !base.iter().all(u8::is_ascii_lowercase) {
        return None;
    }
    let base = std::str::from_utf8(base).ok()?;
    let initial = INITIALS
        .iter()
        .copied()
        .find(|s| base.starts_with(s))
        .unwrap_or("");
    let final_part = &base[initial.len()..];
    // Standard tone position, including iu, ui and ou.
    let index = final_part
        .find('a')
        .or_else(|| final_part.find('e'))
        .or_else(|| final_part.find("ou"))
        .or_else(|| final_part.rfind(['i', 'o', 'u', 'v']))?;
    let mut last = final_part.to_owned();
    let tone_chars = match final_part.as_bytes()[index] {
        b'a' => "āáǎàa",
        b'e' => "ēéěèe",
        b'i' => "īíǐìi",
        b'o' => "ōóǒòo",
        b'u' => "ūúǔùu",
        b'v' => "ǖǘǚǜv",
        _ => return None,
    };
    last.replace_range(index..=index, &tone_chars.chars().nth(n)?.to_string());
    Some((initial, last))
}

struct Reading<'a> {
    phrase: &'a str,
    sounds: Vec<Option<String>>,
}

fn parse(raw: &str, layer: Pronunciation) -> Option<Vec<Reading<'_>>> {
    if raw.chars().count() > 2048 {
        return None;
    }
    let mut rules = Vec::<Reading<'_>>::new();
    for line in raw.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let mut parts = line.split_whitespace();
        let phrase = parts.next()?;
        if rules.len()==32 || !(1..=8).contains(&phrase.chars().count())
            || !phrase.chars().all(|c|matches!(c,'\u{3400}'..='\u{4dbf}'|'\u{4e00}'..='\u{9fff}'|'\u{20000}'..='\u{323af}'))
            || rules.iter().any(|r|r.phrase==phrase) {return None;}
        let mut sounds = Vec::new();
        for c in phrase.chars() {
            let p = parts.next()?;
            sounds.push(if p == "-" {
                None
            } else {
                Some(layer.encode(c, p)?)
            });
        }
        if parts.next().is_some() {
            return None;
        }
        rules.push(Reading { phrase, sounds });
    }
    rules.sort_by_key(|r| std::cmp::Reverse(r.sounds.len()));
    (!rules.is_empty()).then_some(rules)
}

pub(crate) fn valid(raw: &str) -> bool {
    parse(raw, Pronunciation::Cosy).is_some()
}

/// 两份映射均按原文 Unicode 码点边界索引。规划器不得拆分短语，回退到字素边界时也一样。
/// 修复片段时后台任务复用完整上下文。
pub(crate) struct Script {
    input: String,
    byte: Vec<usize>,
    extra: Vec<usize>,
    locked: Vec<bool>,
}
impl Script {
    pub(in crate::tts) fn build(source: &str, raw: Option<&str>) -> Option<Self> {
        Self::render(source, Some(Pronunciation::Cosy), raw)
    }
    pub(in crate::tts) fn render(
        source: &str,
        layer: Option<Pronunciation>,
        raw: Option<&str>,
    ) -> Option<Self> {
        let rules = match raw {
            Some(s) => parse(s, layer?)?,
            None => vec![],
        };
        let mut input = String::new();
        let mut byte = vec![0];
        let mut extra = vec![0];
        let mut locked = vec![false];
        let mut consumed = 0;
        let mut active: &[Option<String>] = &[];
        let mut protect = 0;
        let mut added = 0;
        let mut boundaries = vec![false; source.len() + 1];
        for (b, _) in source.grapheme_indices(true) {
            boundaries[b] = true;
        }
        boundaries[source.len()] = true;
        for (i, c) in source.char_indices() {
            let rest = &source[i..];
            let mut automatic = false;
            if consumed == 0 && boundaries[i] {
                if let Some(rule) = rules
                    .iter()
                    .find(|r| rest.starts_with(r.phrase) && boundaries[i + r.phrase.len()])
                {
                    active = &rule.sounds;
                    consumed = active.len();
                    protect = protect.max(consumed);
                } else if layer == Some(Pronunciation::Cosy) && cosy::surrender(rest) {
                    automatic = true;
                    protect = 4;
                }
            }
            let tag = if consumed > 0 {
                consumed -= 1;
                active[active.len() - consumed - 1].as_deref()
            } else if automatic {
                Some("[x][iáng]")
            } else {
                None
            };
            if let Some(tag) = tag {
                input.push_str(tag);
                added += tag.chars().count() - 1;
            } else {
                input.push(c)
            }
            protect = protect.saturating_sub(1);
            locked.push(protect > 0);
            byte.push(input.len());
            extra.push(added);
        }
        Some(Self {
            input,
            byte,
            extra,
            locked,
        })
    }
    pub(crate) fn packet(&self, a: usize, b: usize) -> Option<&str> {
        self.input.get(*self.byte.get(a)?..*self.byte.get(b)?)
    }
    pub(crate) fn synthesis(&self, a: usize, b: usize) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        let text = self.packet(a, b)?.trim();
        if !text.contains(['\r', '\n']) {
            return Some(Cow::Borrowed(text));
        }
        // A provider can remove line breaks entirely. Keep an audible pause
        // between two unpunctuated lines, including compact fallback plans.
        let mut packet = String::with_capacity(text.len());
        for line in text
            .split(['\r', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if line.chars().all(|c| matches!(c, '.' | '·' | '*' | '＊')) {
                continue;
            }
            if (packet.ends_with(char::is_alphanumeric) || packet.ends_with(']'))
                && (line.starts_with(char::is_alphanumeric) || line.starts_with('['))
            {
                packet.push('，');
            }
            packet.push_str(line);
        }
        Some(Cow::Owned(packet))
    }
    pub(super) fn added(&self, a: usize, b: usize) -> usize {
        self.extra[b] - self.extra[a]
    }
    pub(in crate::tts) fn locked(&self, i: usize) -> bool {
        self.locked[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn longest_match_repeated_names_and_original_offsets() {
        let text = "🪷重阳节，重阳；重来。";
        let script = Script::build(text, Some("重 chong2\n重阳节 - - -\n重阳 chong2 -")).unwrap();
        assert_eq!(script.input, "🪷重阳节，[ch][óng]阳；[ch][óng]来。");
        assert_eq!(script.packet(5, 7), Some("[ch][óng]阳"));
        assert_eq!(script.packet(0, 1), Some("🪷"));
        assert!(script.locked(6));
        assert_eq!(script.packet(30, 34), None);
        assert_eq!(
            script.added(0, text.chars().count()) + text.chars().count(),
            script.input.chars().count()
        );
        assert_eq!(
            Script::build("行\u{fe00}人", Some("行 hang2"))
                .unwrap()
                .input,
            "行\u{fe00}人"
        );
    }
    #[test]
    fn internal_line_breaks_survive_normalization_and_decorations_are_silent() {
        let text = "作者：\r\n北海\n\n白云岛。\n.\n";
        let s = Script::build(text, None).unwrap();
        assert_eq!(
            s.synthesis(0, text.chars().count()).unwrap(),
            "作者：北海，白云岛。"
        );
        assert_eq!(s.packet(0, text.chars().count()).unwrap(), text);
        let tagged = Script::build("重阳\n重阳", Some("重阳 chong2 yang2")).unwrap();
        assert_eq!(
            tagged.synthesis(0, 5).unwrap(),
            "[ch][óng][y][áng]，[ch][óng][y][áng]"
        );
    }
    #[test]
    fn surrender_context_does_not_change_falling_prices() {
        let s = Script::build("有降魏之意。举城降赵，气温下降，降价后再降两成。", None).unwrap();
        assert_eq!(
            s.input,
            "有[x][iáng]魏之意。举城降赵，气温下降，降价后再降两成。"
        );
        assert_eq!(
            Script::build("降蜀之心", Some("降蜀 - -")).unwrap().input,
            "降蜀之心"
        );
    }
}

#[cfg(test)]
mod phonetic_tests {
    use super::*;

    #[test]
    fn repeated_readings_can_be_located_without_supplying_a_pronunciation() {
        let passage = "打开空调，他临时调班。";
        assert_eq!(
            repeated_target_phrase(passage, "临时调班 - - diao4 -"),
            Some("临时调班")
        );
        assert_eq!(
            repeated_target_phrase(passage, "空调 - tiao2"),
            Some("空调")
        );
        assert_eq!(repeated_target_phrase(passage, "空调 kong1 -"), None);
        assert_eq!(repeated_target_phrase(passage, "吊班 diao4 -"), None);
        assert_eq!(repeated_target_phrase(passage, "调班 diao4 ban1"), None);
        assert_eq!(repeated_target_phrase("调班又调班", "调班 diao4 -"), None);
        assert_eq!(repeated_target_phrase("调调空调", "调调 tiao2 -"), None);
    }

    #[test]
    fn homophone_pairs_must_change_two_distinct_unambiguous_positions() {
        let text = "他在银行重新核对重量。";
        let first = "银行 - hang2";
        let next = "重新 chong2 -";
        assert_eq!(
            paired_homophones(text, next, first),
            Some(format!("{next}\n{first}"))
        );
        assert!(paired_homophones(text, first, "在银行 - - hang2").is_none());
        assert!(paired_homophones(text, first, "行重新 - chong2 -").is_none());
        assert!(paired_homophones(text, first, "重新 de5 -").is_none());
        assert!(paired_homophones("银行重新选了银行。", first, next).is_none());
    }

    #[test]
    fn substitutions_require_a_single_matching_lexical_tone() {
        for syllable in ["xiang2", "qiu2", "hang2", "zhuan4", "huan2", "liang2"] {
            let c = homophone(syllable).unwrap();
            assert_eq!(spellings(c), [syllable]);
        }
        assert!(homophone("ma5").is_none());
        assert!(homophone("aa2").is_none());
        let text = "请把钱还给我，他还在等。";
        assert!(same_target(text, "还给 huan2 -", "钱还给 - huan2 -"));
        assert!(!same_target(text, "还给 huan2 -", "钱还给 - hai2 -"));
        assert!(!same_target(text, "还给 huan2 -", "还在 huan2 -"));
        assert!(!same_target("还给还给", "还给 huan2 -", "还给 huan2 -"));
    }
}
