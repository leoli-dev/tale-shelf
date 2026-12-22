//! 识别器可能把“校对”写成“叫队”。仅查词典无法确定当前语境下的读法，
//! 应在现有单独听审中询问实际发音，不向听审方透露答案。
use super::{align_packet, alike, folded, planner, Finding, Match, Signal};
use crate::tts::planner::script::spellings;
use crate::tts::reading_ai::listening::{Confidence, Fault, ReadingCheck};
use serde::{Deserialize, Serialize};

// Ordinary results and previously stored decisions keep their wire format.
// Store only indices and counts for the text judge.
// Neither a transcript nor a transcript fragment belongs in the ledger.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(in super::super) enum Transcript {
    Verdict(Match),
    Check {
        offset: usize,
        reading: u8,
    },
    Difference {
        verdict: Match,
        expected: usize,
        heard: usize,
        prefix: usize,
        suffix: usize,
    },
}

impl Transcript {
    // Distinguish one missed syllable from a truncated sentence without
    // retaining (or forwarding) the recognizer's free-form transcript.
    pub(in super::super) fn with_counts(self, text: &str, heard: &str) -> Self {
        let Self::Verdict(verdict) = self else {
            return self;
        };
        if verdict == Match::Exact {
            return self;
        }
        let a = folded(text);
        let b = folded(heard);
        let prefix = a
            .iter()
            .zip(&b)
            .take_while(|(x, y)| alike(**x, **y))
            .count();
        let suffix = a[prefix..]
            .iter()
            .rev()
            .zip(b[prefix..].iter().rev())
            .take_while(|(x, y)| alike(**x, **y))
            .count();
        Self::Difference {
            verdict,
            expected: a.len(),
            heard: b.len(),
            prefix,
            suffix,
        }
    }

    pub(in super::super) fn counts(self) -> Option<serde_json::Value> {
        if let Self::Difference {
            expected,
            heard,
            prefix,
            suffix,
            ..
        } = self
        {
            Some(
                serde_json::json!({"expected_units":expected,"heard_units":heard,
                "matching_prefix":prefix,"matching_suffix":suffix}),
            )
        } else {
            None
        }
    }
    pub(in super::super) fn assess(
        policy: &planner::Policy,
        text: &str,
        asr: &str,
        attempt: i64,
        signal: Signal,
    ) -> Self {
        let verdict = align_packet(policy, text, asr);
        if attempt == 0 && signal == Signal::Normal && verdict == Match::Discrepancy {
            if let Some(check) = Self::candidate(text, asr) {
                return check;
            }
        }
        Self::Verdict(verdict)
    }

    fn candidate(text: &str, asr: &str) -> Option<Self> {
        let a = folded(text);
        let b = folded(asr);
        if a.len() != b.len() {
            return None;
        }
        let mut different = a
            .iter()
            .zip(&b)
            .enumerate()
            .filter(|(_, (x, y))| !alike(**x, **y));
        let (pos, (&from, &to)) = different.next()?;
        if different.next().is_some() {
            return None;
        }
        let heard = spellings(to);
        let [only] = heard.as_slice() else {
            return None;
        };
        let options = spellings(from);
        if options.len() < 2 || only.ends_with('5') {
            return None;
        }
        let reading = u8::try_from(options.iter().position(|s| s == only)?).ok()?;
        // Folding can expand quantities and compatibility characters. Locate
        // the literal character and verify its prefix instead of guessing.
        let ordinal = a[..pos].iter().filter(|&&c| c == from).count();
        let (offset, _) = text.match_indices(from).nth(ordinal)?;
        if folded(&text[..offset]) != a[..pos] {
            return None;
        }
        let check = Self::Check { offset, reading };
        check.question(text)?;
        Some(check)
    }

    pub(in super::super) fn question(self, text: &str) -> Option<ReadingCheck<'_>> {
        let Self::Check { offset, reading } = self else {
            return None;
        };
        let target = text.get(offset..)?.chars().next()?;
        let han = |c: &char| matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{323af}');
        if !han(&target) {
            return None;
        }
        let end = offset + target.len_utf8();
        let side = |c: &char| han(c) && *c != target;
        let left: usize = text[..offset]
            .chars()
            .rev()
            .take(2)
            .take_while(side)
            .map(char::len_utf8)
            .sum();
        let right: usize = text[end..]
            .chars()
            .take(2)
            .take_while(side)
            .map(char::len_utf8)
            .sum();
        let phrase = &text[offset - left..end + right];
        if left + right == 0
            || text
                .char_indices()
                .filter(|(i, _)| text[*i..].starts_with(phrase))
                .nth(1)
                .is_some()
        {
            return None;
        }
        Some(ReadingCheck {
            phrase,
            target,
            pinyin: spellings(target).get(usize::from(reading))?.clone(),
        })
    }

    pub(in super::super) fn resolve(self, finding: &Finding) -> Match {
        match self {
            Self::Verdict(v) | Self::Difference { verdict: v, .. } => v,
            Self::Check { .. }
                if finding.confirmed
                    && finding.fault == Fault::Clean
                    && finding.confidence == Confidence::High =>
            {
                Match::Exact
            }
            Self::Check { .. } => Match::Discrepancy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = "三更时分，校尉命人校对书信。";

    #[test]
    fn comparison_counts_do_not_store_recognized_words_or_overlap() {
        let saved = Transcript::Verdict(Match::Missing).with_counts("他已经回家", "他回家");
        assert_eq!(
            saved.counts().unwrap(),
            serde_json::json!({
                "expected_units":5,"heard_units":3,"matching_prefix":1,"matching_suffix":2
            })
        );
        let raw = serde_json::to_string(&saved).unwrap();
        assert!(raw.is_ascii());
        let duplicate = Transcript::Verdict(Match::Extra).with_counts("好好", "好好好");
        assert_eq!(duplicate.counts().unwrap()["matching_suffix"], 0);
        assert!(Transcript::Verdict(Match::Exact)
            .with_counts(SOURCE, SOURCE)
            .counts()
            .is_none());
    }

    fn assess(text: &str, asr: &str, attempt: i64, signal: Signal) -> Transcript {
        let policy: planner::Policy = serde_json::from_value(serde_json::json!({
            "version":"vs-zh-v2","model":"qwen3-tts","chunk_chars":120,
            "max_input_chars":240,"rule":"chars","qwen_simplify":true
        }))
        .unwrap();
        Transcript::assess(&policy, text, asr, attempt, signal)
    }
    #[test]
    fn only_a_corroborated_alternate_can_settle_an_initial_discrepancy() {
        for (text, heard, target, phrase, pronunciation) in [
            (
                SOURCE,
                "三更时分，校尉命人叫队书信。",
                '校',
                "命人校对书",
                "jiao4",
            ),
            (
                "整理桌上的供品，稍后再来。",
                "整理桌上的贡品，稍后再来。",
                '供',
                "上的供品",
                "gong4",
            ),
            ("交给仇先生。", "交给裘先生。", '仇', "交给仇先生", "qiu2"),
        ] {
            let result = assess(text, heard, 0, Signal::Normal);
            let encoded = serde_json::to_string(&result).unwrap();
            assert!(encoded.is_ascii() && !encoded.contains(pronunciation));
            let saved: Transcript = serde_json::from_str(&encoded).unwrap();
            let check = saved.question(text).unwrap();
            assert_eq!(check.phrase, phrase);
            assert_eq!(check.target, target);
            assert_eq!(check.pinyin, pronunciation);
            let mut finding: Finding =
                serde_json::from_str(r#"{"fault":"clean","confidence":"high","correction":null}"#)
                    .unwrap();
            assert_eq!(saved.resolve(&finding), Match::Discrepancy);
            finding.confirmed = true;
            assert_eq!(saved.resolve(&finding), Match::Exact);
            finding.confidence = Confidence::Medium;
            assert_eq!(saved.resolve(&finding), Match::Discrepancy);
            finding.confidence = Confidence::High;
            finding.fault = Fault::Pronunciation;
            assert_eq!(saved.resolve(&finding), Match::Discrepancy);
            assert!(assess(text, heard, 1, Signal::Normal)
                .question(text)
                .is_none());
            assert!(assess(text, heard, 0, Signal::Suspicious)
                .question(text)
                .is_none());
        }
    }
    #[test]
    fn a_hint_cannot_cover_omissions_quantity_changes_or_multiple_mismatches() {
        for (text, heard) in [
            (SOURCE, "三更时分，校尉命人叫队信。"),
            (SOURCE, "三更时分，校尉命人叫队书书信。"),
            (SOURCE, "三更时分，校尉命人叫队书里。"),
            (SOURCE, "三更时分，校尉命人笑对书信。"),
            ("区伯伯来了。", "去伯伯来了。"),
            ("校对。校对。", "叫队。校对。"),
            ("校。", "叫。"),
            ("明天校对 3 页。", "明天叫队 4 页。"),
            ("明天校对 3%。", "明天叫队 3。"),
            ("校对完毕。", "校对完毕。"),
            ("他收拾行李。", "她收拾行李。"),
        ] {
            let value = assess(text, heard, 0, Signal::Normal);
            assert!(value.question(text).is_none(), "{text} {heard}");
        }
        for stored in [
            "exact",
            "discrepancy",
            "missing",
            "numeric",
            "unintelligible",
            "extra",
        ] {
            let old = format!("\"{stored}\"");
            let parsed: Transcript = serde_json::from_str(&old).unwrap();
            assert_eq!(serde_json::to_string(&parsed).unwrap(), old);
        }
    }
}
