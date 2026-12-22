//! 听审可能发现被识别器自动纠正的读音错误。单次关于声调的判断也不足以直接淘汰录音。
mod numbers;
mod verification;
use super::*;
use crate::tts::reading_ai::listening::{Confidence, Fault, Finding, Vote, Winner};
use numbers::{folded, missing_marker};
use pinyin::ToPinyin;
pub(super) use verification::Transcript;

#[derive(Debug, Serialize, Deserialize, Copy, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Match {
    Exact,
    Discrepancy,
    Missing,
    Extra,
    Numeric,
    Unintelligible,
}

fn alike(a: char, b: char) -> bool {
    a == b
        || a.to_pinyin()
            .zip(b.to_pinyin())
            .is_some_and(|(a, b)| a.with_tone_num_end() == b.with_tone_num_end())
}

// A recognizer can hear 六比零五 for a clock time. Require the digits
// and every other syllable to match, allowing only an omitted trailing 分.
fn point_read_as_ratio(source: &[char], heard: &[char]) -> bool {
    let Some(i) = source.iter().zip(heard).position(|(&x, &y)| !alike(x, y)) else {
        return false;
    };
    if i == 0 || source[i] != '点' || heard[i] != '比' || !source[i - 1].is_ascii_digit() {
        return false;
    }
    let end = i
        + 1
        + source[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
    if end == i + 1 || heard.get(i + 1..end) != Some(&source[i + 1..end]) {
        return false;
    }
    let skip = usize::from(source.get(end) == Some(&'分') && source.len() == heard.len() + 1);
    source.len() == heard.len() + skip
        && source[end + skip..]
            .iter()
            .zip(&heard[end..])
            .all(|(&x, &y)| alike(x, y))
}

// Compute a bounded syllable edit distance. An ASR text difference alone
// cannot determine the reading of a polyphone. Never persist the transcript.
pub(super) fn align(text: &str, asr: &str) -> Match {
    let a = folded(text);
    let b = folded(asr);
    if b.is_empty() {
        return Match::Unintelligible;
    }
    if a.is_empty() {
        return Match::Discrepancy;
    }
    // Most transcriptions already agree after folding. Only compute edit
    // distance when there is an actual difference to classify.
    if a.len() == b.len() && a.iter().zip(&b).all(|(&x, &y)| alike(x, y)) {
        return Match::Exact;
    }
    if missing_marker(&a, &b) || (b.contains(&'比') && point_read_as_ratio(&a, &b)) {
        return Match::Numeric;
    }
    let mut prev: Vec<_> = (0..=b.len()).collect();
    for (i, &x) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, &y) in b.iter().enumerate() {
            row.push(
                (row[j] + 1)
                    .min(prev[j + 1] + 1)
                    .min(prev[j] + usize::from(!alike(x, y))),
            );
        }
        prev = row;
    }
    let n = prev[b.len()];
    // A changed digit in the same position overrides a flattering vote.
    // Require the rest of the text to line up before comparing numbers of
    // different lengths. Do not infer quantities from missing words.
    let digits = |v: &[char]| {
        v.iter()
            .copied()
            .filter(char::is_ascii_digit)
            .collect::<Vec<_>>()
    };
    let ax = digits(&a);
    let bx = digits(&b);
    let non_digits = |v: &[char]| {
        v.iter()
            .copied()
            .filter(|c| !c.is_ascii_digit())
            .collect::<Vec<_>>()
    };
    if !ax.is_empty()
        && !bx.is_empty()
        && ax != bx
        && ((a.len() == b.len()
            && a.iter()
                .zip(&b)
                .any(|(x, y)| x.is_ascii_digit() && y.is_ascii_digit() && x != y))
            || non_digits(&a) == non_digits(&b))
    {
        return Match::Numeric;
    }
    // Do not infer omitted words from an abbreviation or an ambiguous
    // expansion. The listening pass still receives the unmodified source.
    if a.iter()
        .chain(&b)
        .any(|c| c.is_ascii_alphabetic() || "十百千万萬亿億".contains(*c))
    {
        return Match::Discrepancy;
    }
    if n * 2 > a.len().max(b.len()) && a.len() >= 4 {
        return Match::Unintelligible;
    }
    if n == a.len().abs_diff(b.len()) && n >= 1 {
        if a.len() > b.len() {
            Match::Missing
        } else {
            Match::Extra
        }
    } else {
        Match::Discrepancy
    }
}

// ASR can return the spelling or spoken clock time of the synthesis copy.
// Only resolve an ordinary mismatch with an exact syllable match. Never
// count an experimental pronunciation substitution as the expected text.
pub(super) fn align_packet(policy: &planner::Policy, text: &str, asr: &str) -> Match {
    let result = align(text, asr);
    if result != Match::Discrepancy {
        return result;
    }
    let Some(copy) = policy.spoken_copy(text) else {
        return result;
    };
    match align(&copy, asr) {
        verdict @ (Match::Exact | Match::Numeric) => verdict,
        _ => result,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Signal {
    Normal,
    Suspicious,
    Invalid,
}

// A short pop in an otherwise quiet pause can survive both a transcript
// check and a comparison with a mispronounced original. Work in 20 ms
// frames. Require 160 ms of quiet on *each* side, with speech beyond it.
// Allow one shoulder frame for codec spill, but protect sustained sounds.
fn isolated_burst(frames: &[f64], active: &[usize], threshold: f64) -> bool {
    let mut start = None;
    for gap in active.windows(2).filter(|w| w[1] - w[0] > 8) {
        let Some(first) = start.replace(gap[1]) else {
            continue;
        };
        let last = gap[0];
        if last - first >= 3 {
            continue;
        }
        let burst = &frames[first..=last];
        let peak = burst.iter().copied().fold(0., f64::max);
        if peak >= threshold * 8. && burst.iter().filter(|&&x| x >= peak / 2.).count() <= 2 {
            return true;
        }
    }
    false
}

// Use the actual 24 kHz PCM. A suspicious signal triggers review and
// cannot on its own disqualify a recording. Never excise a suspected pop.
pub(super) fn signal(pcm: &[u8], text: &str) -> Signal {
    let mut clipped = 0usize;
    let frames: Vec<_> = pcm
        .chunks_exact(960)
        .map(|frame| {
            let mut energy = 0f64;
            for v in frame.chunks_exact(2) {
                let s = i16::from_le_bytes([v[0], v[1]]);
                clipped += usize::from(s.unsigned_abs() >= 32760);
                energy += f64::from(s).powi(2);
            }
            (energy / 480.).sqrt()
        })
        .collect();
    let peak = frames.iter().copied().fold(0., f64::max);
    let threshold = (peak * 0.022).max(40.);
    let active: Vec<_> = frames
        .iter()
        .enumerate()
        .filter_map(|(n, e)| (*e >= threshold).then_some(n))
        .collect();
    if active.len() < 3 || peak < 120. || clipped * 20 > pcm.len() / 2 {
        return Signal::Invalid;
    }
    let duration = active.last().unwrap() - active[0] + 1;
    let han = text
        .chars()
        .filter(|c| matches!(*c, '\u{3400}'..='\u{9fff}'))
        .count();
    if active.windows(2).any(|a| a[1] - a[0] > 100)
        || clipped * 1000 > pcm.len() / 2
        || (han >= 8 && han * 50 > duration * 10)
        || isolated_burst(&frames, &active, threshold)
    {
        Signal::Suspicious
    } else {
        Signal::Normal
    }
}

pub(super) struct Assessment {
    pub tone_note: bool,
    pub finding: Finding,
    pub heard: Match,
    pub signal: Signal,
}
impl Assessment {
    // A spelling difference or missing tone alignment alone is not enough
    // evidence to spend the fast pass's single retake on this packet.
    pub fn needs_quick_retake(&self) -> bool {
        self.signal != Signal::Normal
            || self.finding.correction.is_some()
            || matches!(
                self.heard,
                Match::Missing | Match::Extra | Match::Numeric | Match::Unintelligible
            )
    }

    pub fn phrasing_fault(&self) -> bool {
        self.finding.fault == Fault::Phrasing && self.finding.confidence == Confidence::High
    }

    pub fn clear(&self) -> bool {
        self.signal == Signal::Normal
            && self.heard == Match::Exact
            && self.finding.fault == Fault::Clean
            && self.finding.confidence == Confidence::High
    }
    pub fn eligible(&self) -> bool {
        // Two independent findings, or a broken signal, veto a recommendation.
        if self.signal == Signal::Invalid
            || matches!(self.heard, Match::Unintelligible | Match::Numeric)
        {
            return false;
        }
        let problem = self.finding.fault;
        !(self.finding.confidence == Confidence::High
            && (matches!(
                problem,
                Fault::Missing | Fault::Repeat | Fault::Substitution
            ) && self.heard != Match::Exact
                || problem == Fault::Pronunciation && self.heard == Match::Discrepancy
                || matches!(problem, Fault::Phrasing | Fault::Noise | Fault::Prosody)
                    && self.signal == Signal::Suspicious))
    }
    pub fn issue(&self) -> &'static str {
        use Fault::*;
        match self.finding.fault {
            Missing => "missing",
            Repeat => "repeat",
            Substitution => "substitution",
            Pronunciation => "pronunciation",
            Phrasing => "phrasing",
            Prosody => "prosody",
            Noise => "noise",
            Uncertain => "uncertain",
            Clean => match self.heard {
                Match::Missing => "missing",
                Match::Extra => "repeat",
                Match::Numeric => "substitution",
                Match::Exact if self.signal != Signal::Normal => "signal",
                _ => "uncertain",
            },
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Decision {
    Keep,
    Replace,
    Undecided,
}
pub(super) fn choose(base: &Assessment, alt: &Assessment, ab: Vote, ba: Vote) -> Decision {
    blind_choice(
        ab,
        ba,
        base.eligible(),
        alt.eligible(),
        !(base.phrasing_fault() && alt.phrasing_fault()),
    )
}

pub(super) fn blind_choice(
    ab: Vote,
    ba: Vote,
    base_ok: bool,
    alt_ok: bool,
    allow_tie: bool,
) -> Decision {
    // Normalize the reversed verdict. Votes on acceptability must also match.
    if ab.confidence != Confidence::High
        || ba.confidence != Confidence::High
        || ab.a_ok != ba.b_ok
        || ab.b_ok != ba.a_ok
    {
        return Decision::Undecided;
    }
    match (ab.winner, ba.winner) {
        (Winner::B, Winner::A) if ab.b_ok && alt_ok => Decision::Replace,
        (Winner::A, Winner::B) if ab.a_ok && base_ok => Decision::Keep,
        // Two equally choppy recordings can tie in a relative comparison.
        // A tie alone cannot clear both high-confidence solo reports.
        (Winner::Tie, Winner::Tie) if allow_tie && ab.a_ok && ab.b_ok && base_ok => Decision::Keep,
        _ => Decision::Undecided,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spelling_equivalence_cannot_clear_missing_syllables_or_number_changes() {
        let mut policy: planner::Policy = serde_json::from_value(serde_json::json!({
            "version":"vs-zh-v2","model":"qwen3-tts","chunk_chars":120,
            "max_input_chars":240,"rule":"chars","qwen_simplify":true
        }))
        .unwrap();
        let original = "「別著急，我們還有時間。」她輕聲說。\n";
        let heard = "别着急，我们还有时间，他轻声说。";
        assert_eq!(align(original, heard), Match::Discrepancy);
        assert_eq!(align_packet(&policy, original, heard), Match::Exact);
        assert_ne!(
            align_packet(&policy, original, "别着急，我们还有时间。"),
            Match::Exact
        );
        assert_eq!(
            align_packet(&policy, "我們還有 20 分鐘。", "我们还有 30 分钟。"),
            Match::Numeric
        );
        policy.qwen_simplify = false;
        assert_eq!(align_packet(&policy, original, heard), Match::Discrepancy);
    }

    #[test]
    fn spoken_clock_times_require_matching_transcripts() {
        let policy: planner::Policy = serde_json::from_value(serde_json::json!({
            "version":"vs-zh-v2","model":"qwen3-tts","chunk_chars":90,
            "max_input_chars":240,"rule":"chars","qwen_clock":true
        }))
        .unwrap();
        for (source, good, wrong) in [
            ("早上6:05。", "早上六点零五分。", "早上六比零五分。"),
            ("上午8:00开门。", "上午八点整开门。", "上午九点整开门。"),
            (
                "将在19:30发车。",
                "将在十九点三十分发车。",
                "将在十九比三十发车。",
            ),
            (
                "将于11:15到站。",
                "将于十一点十五分到站。",
                "将于十一比十五分到站。",
            ),
        ] {
            assert_eq!(
                align_packet(&policy, source, good),
                Match::Exact,
                "{source}"
            );
            assert_ne!(
                align_packet(&policy, source, wrong),
                Match::Exact,
                "{source}"
            );
            if wrong.contains('比') {
                assert_eq!(align_packet(&policy, source, wrong), Match::Numeric);
            }
        }
        assert_eq!(
            align_packet(&policy, "她定在早上6:05。", "他定在早上六比零五分。"),
            Match::Numeric
        );
        assert_ne!(align("这一点比以前好。", "这一比以前好。"), Match::Numeric);
        assert_ne!(align("票价一点五元。", "票价一比五美元。"), Match::Numeric);
        assert_ne!(
            align_packet(&policy, "比分1:12", "比分一点十二分"),
            Match::Exact
        );
    }

    #[test]
    fn asr_preserves_signs_and_separators_that_change_the_value() {
        for (source, heard) in [
            ("票价涨了15%。", "票价涨了十五。"),
            ("水位是−3米", "水位是三米"),
            ("还剩1/3", "还剩十三"),
            ("他分到½", "他分到十二"),
            ("衣服要¥20", "衣服要20"),
            ("室外3℃", "室外3"),
            ("上午6:05出发", "上午605出发"),
            ("比分1:12", "比分一点十二分"),
            ("比例1:30", "比例一百三十"),
            ("还有12—13人", "还有1213人"),
            ("第1、2节", "第十二节"),
            ("1,2", "12"),
            ("版本2.5.6", "版本2.56"),
            ("凌晨00:10:20", "凌晨零点十分二十"),
            ("时间27:81", "时间二十七点八十一分"),
        ] {
            assert_ne!(align(source, heard), Match::Exact, "{source}");
            assert_ne!(align(heard, source), Match::Exact, "{heard}");
        }
        for (source, heard) in [
            ("温度为-３℃", "温度为负三摄氏度"),
            ("水位为−.5米", "水位为负零点五米"),
            ("损耗为.5%", "损耗为百分之零点五"),
            ("零下3°C", "零下三摄氏度"),
            ("票价涨了１５％", "票价涨了百分之十五"),
            ("有100%的把握", "有百分之百的把握"),
            ("还有1.5%", "还有百分之一点五"),
            ("损耗约3‰", "损耗约千分之三"),
            ("今晚19:30出发", "今晚十九点三十分出发"),
            ("上午八点半", "上午8:30"),
            ("明早6:05", "明早六点五分"),
            ("早上 06：05 见", "早上六点零五分见"),
            ("半场比分1:12", "半场比分１：１２"),
        ] {
            assert_eq!(align(source, heard), Match::Exact, "{source}");
            assert_eq!(align(heard, source), Match::Exact, "{heard}");
        }
        assert_eq!(align("票价涨了15%", "票价涨了百分之五"), Match::Numeric);
        assert_eq!(align("明早6:05", "明早六点零八分"), Match::Numeric);
    }

    #[test]
    fn asr_cannot_drop_a_leading_decimal_or_inequality() {
        for prefix in [".", "-.", "+.", "≥", "≤", "≠", "≈", "≦", "≧", "~"] {
            let signed = format!("剩余{prefix}5米");
            assert_ne!(align(&signed, "剩余5米"), Match::Exact, "{prefix}");
            assert_ne!(align("剩余5米", &signed), Match::Exact, "{prefix}");
        }
        assert_ne!(align("水位-.5米", "水位.5米"), Match::Exact);
        assert_ne!(align("版本A.5", "版本A0.5"), Match::Exact);
        assert_ne!(align("版本1.2.3", "版本1.20.3"), Match::Exact);
    }

    #[test]
    fn a_sole_value_changing_omission_vetoes_even_a_preferred_recording() {
        for (source, heard) in [
            ("还剩1.5米", "还剩十五米"),
            ("气温−3℃", "气温三摄氏度"),
            ("涨了15%", "涨了十五"),
            ("折损3‰", "折损三"),
            ("原料还剩1/3", "原料还剩十三"),
            ("票价是￥50", "票价是五十"),
            ("水位≥5米", "水位五米"),
            ("水位.5米", "水位五米"),
            ("比分1:12", "比分112"),
        ] {
            let result = align(source, heard);
            assert_eq!(result, Match::Numeric, "{source}");
            assert_eq!(align(heard, source), Match::Numeric, "{heard}");
            assert!(!reading(Fault::Clean, result).eligible());
        }
        for (source, heard) in [
            ("气温−3℃", "气温零下三度"),
            ("气温3℃", "气温三度"),
            ("他买了三张票", "他买了票"),
            ("他负伤了", "他伤了"),
            ("多一点勇气", "多一份勇气"),
        ] {
            assert_ne!(align(source, heard), Match::Numeric, "{source}");
        }
    }

    #[test]
    fn asr_keeps_homophones_and_equivalent_numbers_but_flags_real_changes() {
        for (original, heard) in [
            (
                "她坐上三号线，下午三点半到达北站。",
                "他坐上３號線，下午三點半到達北站",
            ),
            ("二〇二五年，她带了两千元。", "2025年他带了2,000元"),
            ("两千零三元和十二元", "2003元和12元"),
            ("三点五公里", "3.5公里"),
            ("房号零零三", "房号003"),
        ] {
            assert_eq!(align(original, heard), Match::Exact, "{heard}");
        }
        for (original, heard) in [
            ("三号线", "四号线"),
            ("3号线", "十三号线"),
            ("付两千元", "付200元"),
            ("一百二十三", "一百二十四"),
        ] {
            assert_eq!(align(original, heard), Match::Numeric);
        }
        assert_ne!(align("一千二", "1002"), Match::Exact);
        assert_ne!(align("3.5公里", "35公里"), Match::Exact);
        assert_eq!(
            align(
                "他提着行李走进银行，准备取出两千元。",
                "他提着行李走进银行，准备取出。"
            ),
            Match::Missing
        );
        assert_eq!(
            align("提着行李走进银行", "提着行李提着行李走进银行"),
            Match::Extra
        );
        assert_eq!(align("到了", "…"), Match::Unintelligible);
        assert_eq!(align("已经到达车站", "天气晴朗无风"), Match::Unintelligible);
    }

    fn reading(fault: Fault, heard: Match) -> Assessment {
        Assessment {
            tone_note: false,
            signal: Signal::Normal,
            heard,
            finding: Finding {
                fault,
                confidence: Confidence::High,
                correction: None,
                confirmed: false,
            },
        }
    }
    fn vote(winner: Winner, a_ok: bool, b_ok: bool) -> Vote {
        Vote {
            winner,
            a_ok,
            b_ok,
            confidence: Confidence::High,
        }
    }
    #[test]
    fn tied_takes_do_not_clear_two_independent_phrasing_reports() {
        let original = reading(Fault::Phrasing, Match::Exact);
        let mut alt = reading(Fault::Phrasing, Match::Exact);
        let tie = vote(Winner::Tie, true, true);
        assert_eq!(choose(&original, &alt, tie, tie), Decision::Undecided);
        alt.finding.confidence = Confidence::Medium;
        assert_eq!(choose(&original, &alt, tie, tie), Decision::Keep);
        assert_eq!(choose(&alt, &original, tie, tie), Decision::Keep);
        let clean = reading(Fault::Clean, Match::Exact);
        assert_eq!(choose(&original, &clean, tie, tie), Decision::Keep);
    }

    #[test]
    fn a_pair_must_agree_on_the_same_recording_and_acceptability() {
        let original = reading(Fault::Pronunciation, Match::Exact);
        assert!(!original.clear());
        let better = reading(Fault::Clean, Match::Exact);
        assert!(better.clear());
        let ab = vote(Winner::B, false, true);
        let ba = vote(Winner::A, true, false);
        assert_eq!(choose(&original, &better, ab, ba), Decision::Replace);
        for v in [
            ab,
            vote(Winner::A, true, true),
            vote(Winner::Neither, false, false),
            Vote {
                confidence: Confidence::Medium,
                ..ba
            },
        ] {
            assert_eq!(choose(&original, &better, ab, v), Decision::Undecided);
        }
        let tie = vote(Winner::Tie, true, true);
        assert_eq!(choose(&original, &better, tie, tie), Decision::Keep);
        let broken = reading(Fault::Missing, Match::Missing);
        assert_eq!(choose(&broken, &better, tie, tie), Decision::Undecided);
        for defect in [
            broken,
            reading(Fault::Clean, Match::Numeric),
            reading(Fault::Clean, Match::Unintelligible),
            Assessment {
                signal: Signal::Invalid,
                ..reading(Fault::Clean, Match::Exact)
            },
        ] {
            assert_eq!(choose(&original, &defect, ab, ba), Decision::Undecided);
        }
    }
    #[test]
    fn signal_gate_distinguishes_silence_clipping_long_gaps_and_high_speaking_rate() {
        let samples = |amp: i16, frames: usize| amp.to_le_bytes().repeat(480 * frames);
        assert_eq!(signal(&samples(0, 50), "测试"), Signal::Invalid);
        assert_eq!(signal(&samples(i16::MIN, 50), "测试"), Signal::Invalid);
        let regular = samples(3000, 50);
        assert_eq!(signal(&regular, "这是一段话"), Signal::Normal);
        assert_eq!(
            signal(&regular, "一秒钟内读完这一整行文字"),
            Signal::Suspicious
        );
        let gap = [regular.clone(), samples(0, 110), regular].concat();
        assert_eq!(signal(&gap, "三号线"), Signal::Suspicious);
    }

    #[test]
    fn pops_between_quiet_intervals_need_review_without_penalizing_normal_speech() {
        let samples = |level: i16, frames: usize| level.to_le_bytes().repeat(480 * frames);
        let classify = |before, burst: &[i16], after| {
            let mut pcm = samples(6000, 20);
            pcm.extend(samples(10, before));
            for &level in burst {
                pcm.extend(samples(level, 1));
            }
            pcm.extend(samples(10, after));
            pcm.extend(samples(4500, 20));
            signal(&pcm, "他低声问。")
        };
        for burst in [&[1600][..], &[1100, 1200], &[200, 1800, 150]] {
            assert_eq!(classify(8, burst, 8), Signal::Suspicious);
        }
        assert_eq!(classify(7, &[1600], 10), Signal::Normal);
        assert_eq!(classify(10, &[1600], 7), Signal::Normal);
        assert_eq!(classify(10, &[180, 230, 220], 10), Signal::Normal);
        assert_eq!(classify(10, &[1700, 1800, 1500], 10), Signal::Normal);
        assert_eq!(classify(10, &[250, 1900, 800, 200], 10), Signal::Normal);
        let head = [samples(2000, 1), samples(10, 10), samples(6000, 20)].concat();
        let tail = [samples(6000, 20), samples(10, 10), samples(2000, 1)].concat();
        assert_eq!(signal(&head, "开始"), Signal::Normal);
        assert_eq!(signal(&tail, "结束"), Signal::Normal);
    }

    #[test]
    fn corroborated_noise_vetoes_a_preferred_retake() {
        let original = reading(Fault::Pronunciation, Match::Exact);
        let mut alt = reading(Fault::Noise, Match::Exact);
        let ab = vote(Winner::B, false, true);
        let ba = vote(Winner::A, true, false);
        assert_eq!(choose(&original, &alt, ab, ba), Decision::Replace);
        alt.signal = Signal::Suspicious;
        assert_eq!(choose(&original, &alt, ab, ba), Decision::Undecided);
        alt.finding.fault = Fault::Clean;
        assert!(!alt.clear());
        assert!(alt.eligible());
    }
}
