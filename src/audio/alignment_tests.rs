use super::{
    align::{self, Limits, RecToken},
    audio_timings::{AudioTimings, Granularity, Span},
    speech_text,
    subtitle::{self, Format},
};
use serde::Deserialize;
use serde_json::Value;

fn same_json(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_json(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, a)| b.get(k).is_some_and(|b| same_json(a, b)))
        }
        _ => actual == expected,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    text: String,
    tokens: Vec<RecToken>,
    chunks: Option<Vec<Span>>,
    duration: f64,
    max_cells: Option<i64>,
    #[serde(rename = "maxWindowUTF16")]
    max_window_utf16: Option<i64>,
    unit_range: Option<[i64; 2]>,
}
#[test]
fn swift_golden_alignment_units_contract_and_subtitles() {
    let input: Vec<Case> =
        serde_json::from_str(include_str!("../../tests/fixtures/alignment/input.json")).unwrap();
    let expected: Vec<Value> =
        serde_json::from_str(include_str!("../../tests/fixtures/alignment/golden.json")).unwrap();
    assert!(input.len() >= 20);
    assert_eq!(input.len(), expected.len());
    for (case, expected) in input.iter().zip(expected) {
        assert_eq!(case.name, expected["name"]);
        let spans = align::align(
            &case.text,
            &case.tokens,
            case.chunks.as_deref(),
            case.duration,
            Limits {
                max_cells: case.max_cells.unwrap_or(1_000_000),
                max_window_utf16: case.max_window_utf16.unwrap_or(4_000),
            },
        );
        let golden: Vec<Span> = serde_json::from_value(expected["spans"].clone()).unwrap();
        assert_eq!(spans.len(), golden.len(), "{}", case.name);
        for (actual, want) in spans.iter().zip(golden) {
            assert_eq!(actual.range, want.range, "{}", case.name);
            assert!(
                (actual.start - want.start).abs() <= 1e-9,
                "{} start: {} != {}",
                case.name,
                actual.start,
                want.start
            );
            assert!(
                (actual.end - want.end).abs() <= 1e-9,
                "{} end: {} != {}",
                case.name,
                actual.end,
                want.end
            );
        }
        assert!(spans.windows(2).all(|w| w[0].start <= w[1].start));
        assert!(spans.iter().all(|s| s.end >= s.start));
        let units = speech_text::units(&case.text, case.unit_range.map(|r| r[0]..r[1]));
        let units: Vec<_> = units.into_iter().map(|u|serde_json::json!({"normalized":u.normalized,"range":[u.range.start,u.range.end]})).collect();
        assert_eq!(
            serde_json::to_value(units).unwrap(),
            expected["units"],
            "{} units",
            case.name
        );
        assert_eq!(
            speech_text::normalize(&case.text),
            expected["normalized"],
            "{} normalize",
            case.name
        );
        let timings: AudioTimings = serde_json::from_value(expected["timings"].clone()).unwrap();
        assert!(
            same_json(
                &serde_json::to_value(&timings).unwrap(),
                &expected["timings"]
            ),
            "{} contract",
            case.name
        );
        assert_eq!(
            subtitle::export(&timings, &case.text, Format::Srt),
            expected["srt"].as_str().map(str::to_owned),
            "{} srt",
            case.name
        );
        assert_eq!(
            subtitle::export(&timings, &case.text, Format::Vtt),
            expected["vtt"].as_str().map(str::to_owned),
            "{} vtt",
            case.name
        );
        // Optional output path is used only by the Docker FFmpeg verification harness.
        if let Ok(dir) = std::env::var("ALIGNMENT_SUBTITLE_OUTPUT") {
            if case.name == "english-perfect" {
                for (format, ext) in [(Format::Srt, "srt"), (Format::Vtt, "vtt")] {
                    std::fs::write(
                        std::path::Path::new(&dir).join(format!("sample.{ext}")),
                        subtitle::export(&timings, &case.text, format).unwrap(),
                    )
                    .unwrap();
                }
            }
        }
    }
}

#[test]
fn swift_long_book_bounded_windows() {
    let text = vec!["word"; 100_000].join(" ");
    let tokens: Vec<_> = (0..30_000)
        .map(|i| RecToken {
            text: "word".into(),
            start: i as f64,
            end: (i + 1) as f64,
        })
        .collect();
    let spans = align::align(&text, &tokens, None, 30_000., Limits::default());
    assert_eq!(spans.len(), 100_000);
    assert_eq!(spans[0].lower(), 0);
    assert_eq!(
        spans.last().unwrap().upper(),
        text.encode_utf16().count() as i64
    );
    assert!(spans.last().unwrap().end <= 30_000.);
}

#[test]
fn cancellation_and_nonfinite_global_clamp() {
    assert!(
        align::align_cancellable("hello", &[], None, 1., Limits::default(), || true).is_empty()
    );
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let chunks = [Span::new(0, 1, bad, bad)];
        let spans = align::align("中", &[], Some(&chunks), 1., Limits::default());
        assert_eq!(spans, vec![Span::new(0, 1, 0., 0.)]);
    }
}

#[test]
fn swift_timestamp_and_v1_roundtrips() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(serde_json::to_vec(&Span::new(0, 1, bad, 1.)).is_err());
        assert!(serde_json::to_vec(&Span::new(0, 1, 0., bad)).is_err());
    }
    assert_eq!(subtitle::timestamp(0., '.'), "00:00:00.000");
    assert_eq!(subtitle::timestamp(3.5, '.'), "00:00:03.500");
    assert_eq!(subtitle::timestamp(3661.25, ','), "01:01:01,250");
    let span = Span::new(3, 11, 0.5, 1.25);
    assert_eq!(
        serde_json::to_value(&span).unwrap(),
        serde_json::json!({"range":[3,11],"start":0.5,"end":1.25})
    );
    assert_eq!(span.lower(), 3);
    assert_eq!(span.upper(), 11);
    for granularity in [Granularity::Chunk, Granularity::Word] {
        let t = AudioTimings::new(
            granularity,
            vec![span.clone()],
            if granularity == Granularity::Word {
                Some(vec![Span::new(0, 2, 0., 0.4), Span::new(2, 5, 0.4, 1.)])
            } else {
                None
            },
        );
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(
            serde_json::from_value::<AudioTimings>(json.clone()).unwrap(),
            t
        );
        if t.words.is_none() {
            assert!(json.get("words").is_none());
        }
    }
    for range in [vec![], vec![3], vec![3, 11, 19]] {
        let span = Span {
            range: range.clone(),
            start: 0.,
            end: 1.,
        };
        assert_eq!(span.lower(), range.first().copied().unwrap_or(0));
        assert_eq!(
            span.upper(),
            range.get(1).or(range.first()).copied().unwrap_or(0)
        );
    }
}

#[test]
fn swift_store_path_roundtrip_missing_and_delete() {
    use super::audio_timings as store;
    let dir = tempfile::tempdir().unwrap();
    let audio = dir.path().join("revision_0001_20260712.mp3");
    assert_eq!(
        store::sidecar_path(&audio).file_name().unwrap(),
        "revision_0001_20260712.mp3.timings.json"
    );
    assert!(store::load(&audio).is_none());
    assert!(store::load_data(&audio).is_none());
    let mut timings = AudioTimings::new(
        Granularity::Chunk,
        vec![Span::new(0, 5, 0., 1.), Span::new(5, 9, 1., 2.5)],
        None,
    );
    store::save(&timings, &audio).unwrap();
    assert_eq!(store::load(&audio), Some(timings.clone()));
    assert!(store::load_data(&audio).is_some());
    timings.words = Some(vec![Span::new(0, 2, 0., 0.4), Span::new(2, 5, 0.4, 1.)]);
    timings.granularity = Granularity::Word;
    store::save(&timings, &audio).unwrap();
    assert_eq!(store::load(&audio), Some(timings));
    store::delete(&audio);
    assert!(store::load(&audio).is_none());
    store::delete(&audio);
    std::fs::write(store::sidecar_path(&audio), "invalid").unwrap();
    assert!(store::load(&audio).is_none());
}

#[test]
fn subtitle_book_length_export_preserves_every_utf16_unit() {
    let text = "中".repeat(100_000);
    let words = (0..100_000)
        .map(|i| Span::new(i, i + 1, i as f64 / 10., (i + 1) as f64 / 10.))
        .collect();
    let timings = AudioTimings::new(Granularity::Word, vec![], Some(words));
    for format in [Format::Srt, Format::Vtt] {
        let output = subtitle::export(&timings, &text, format).unwrap();
        assert_eq!(output.matches(" --> ").count(), 100_000);
        assert!(output.ends_with("中\n\n"));
    }
}

/// 回填回归测试。模拟 MiniMax 两块中文音频，首块 2907 字、622.855 秒。
/// 曾因 `(units+1)*(recs+1)` 超过 `max_cells` 而回退到贪心算法，在首处识别错误后超前于音频，
/// 导致时间轴挤在一起。
#[test]
fn long_cjk_chunk_with_recognition_errors_tracks_audio() {
    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }
    // Skewed draw over 800 CJK ideographs gives realistic repeats of common characters.
    fn draw(seed: &mut u64) -> char {
        let r = (next(seed) % 1_000_000) as f64 / 1_000_000.;
        char::from_u32(0x4E00 + (r * r * r * 800.) as u32).unwrap()
    }
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let text: String = (0..4732).map(|_| draw(&mut seed)).collect();
    let chars: Vec<char> = text.chars().collect();
    let map = [
        (0usize, 2907usize, 0., 622.855),
        (2907, 4732, 622.855, 1015.958),
    ];
    let chunks: Vec<Span> = map
        .iter()
        .map(|&(a, b, s, e)| Span::new(a as i64, b as i64, s, e))
        .collect();
    let truth = |k: usize| {
        let &(a, b, s, e) = map.iter().find(|c| k < c.1).unwrap();
        s + (e - s) * (k - a) as f64 / (b - a) as f64
    };
    // STT words of 1-3 characters; ~4% substitutions and ~1% deletions.
    let mut tokens = Vec::new();
    let mut k = 0;
    while k < chars.len() {
        let len = (1 + next(&mut seed) % 3) as usize;
        let end = (k + len).min(chars.len());
        let word: String = chars[k..end]
            .iter()
            .filter_map(|&c| match next(&mut seed) % 100 {
                0 => None,
                1..=4 => Some(draw(&mut seed)),
                _ => Some(c),
            })
            .collect();
        if !word.is_empty() {
            tokens.push(RecToken {
                text: word,
                start: truth(k),
                end: truth(end - 1) + (truth(end - 1) - truth(k.max(1) - 1)).min(0.3),
            });
        }
        k = end;
    }
    let spans = align::align(&text, &tokens, Some(&chunks), 1015.958, Limits::default());
    assert_eq!(spans.len(), chars.len());
    let off: Vec<f64> = spans
        .iter()
        .map(|s| (s.start - truth(s.lower() as usize)).abs())
        .collect();
    let within = off.iter().filter(|&&d| d <= 0.3).count();
    let worst = off.iter().cloned().fold(0., f64::max);
    assert!(
        within * 100 >= spans.len() * 98 && worst < 2.,
        "{within}/{} units within 300 ms, worst {worst:.1} s",
        spans.len()
    );
}

// ---- alignment completeness gate ----

use super::alignment_cases::{self as cases, Chunk};

fn tts14b_chunks(text: &str, chunks: &[Chunk], duration: f64) -> Vec<super::audio_timings::Span> {
    let mut offsets = vec![0i64];
    for c in text.chars() {
        offsets.push(offsets.last().unwrap() + c.len_utf16() as i64);
    }
    chunks
        .iter()
        .map(|c| {
            super::audio_timings::Span::new(
                offsets[c.start_char as usize],
                offsets[c.end_char as usize],
                c.start_ms / 1000.,
                (c.end_ms / 1000.).min(duration),
            )
        })
        .collect()
}
/// 识别结果中间的缺口允许插值，末尾缺失则没有可用的时间跨度。
#[test]
fn tts14b_repeated_tail_is_rejected() {
    let f = cases::repeated_tail_missing();
    let chunks = tts14b_chunks(&f.text, &f.chunks, f.duration);
    let aligned = align::align_cancellable_with_evidence(
        &f.text,
        &f.tokens,
        Some(&chunks),
        f.duration,
        Limits::default(),
        || false,
    );
    assert_eq!(aligned.matched_anchors, 286);
    let report = crate::audio::alignment::assess_completeness(&aligned);
    assert_eq!(report.level, crate::audio::alignment::Completeness::Reject);
    assert_eq!(report.units, 504);
    assert_eq!(report.unspoken_units, 107);
    assert!((report.unspoken_ratio - 0.2123).abs() <= 0.0005);
    assert!((report.worst_chunk_ratio - 0.212).abs() <= 0.0005);
    // Statistics never change the published spans.
    assert_eq!(
        aligned.spans,
        align::align(
            &f.text,
            &f.tokens,
            Some(&chunks),
            f.duration,
            Limits::default()
        )
    );
}
/// 完整对照组使用相同正文，没有缺失单元。
#[test]
fn tts14b_complete_control_passes_without_unspoken() {
    let f = cases::repeated_complete();
    let chunks = tts14b_chunks(&f.text, &f.chunks, f.duration);
    let aligned = align::align_cancellable_with_evidence(
        &f.text,
        &f.tokens,
        Some(&chunks),
        f.duration,
        Limits::default(),
        || false,
    );
    let report = crate::audio::alignment::assess_completeness(&aligned);
    assert_eq!(report.level, crate::audio::alignment::Completeness::Pass);
    assert_eq!(report.unspoken_units, 0);
    assert_eq!(report.unspoken_ratio, 0.);
    assert_eq!(report.worst_chunk_ratio, 0.);
}
/// 468 个单元缺失 57 个，仅按整节比例就超过拒绝阈值。
#[test]
fn tts14b_distinct_tail_is_rejected_by_ratio() {
    let f = cases::distinct_tail_missing();
    let chunks = tts14b_chunks(&f.text, &f.chunks, f.duration);
    let aligned = align::align_cancellable_with_evidence(
        &f.text,
        &f.tokens,
        Some(&chunks),
        f.duration,
        Limits::default(),
        || false,
    );
    let report = crate::audio::alignment::assess_completeness(&aligned);
    assert_eq!(report.level, crate::audio::alignment::Completeness::Reject);
    assert_eq!(report.unspoken_units, 57);
    assert!((report.unspoken_ratio - 0.1218).abs() <= 0.0005);
    assert!((report.worst_chunk_ratio - 0.122).abs() <= 0.0005);
}
/// 完整朗读也要同时统计全局和最差窗口的缺失比例。
#[test]
fn tts14b_long_narration_measures_missing_text() {
    let f = cases::long_narration();
    let chunks = tts14b_chunks(&f.text, &f.chunks, f.duration);
    let aligned = align::align_cancellable_with_evidence(
        &f.text,
        &f.tokens,
        Some(&chunks),
        f.duration,
        Limits::default(),
        || false,
    );
    assert_eq!(aligned.matched_anchors, 19418);
    let report = crate::audio::alignment::assess_completeness(&aligned);
    assert_eq!(report.level, crate::audio::alignment::Completeness::Reject);
    assert_eq!(report.units, 31032);
    assert_eq!(aligned.windows.len(), 62);
    assert_eq!(aligned.windows[0].unspoken, 165);
    assert!(aligned.windows[1..61].iter().all(|w| w.unspoken == 64));
    assert_eq!(aligned.windows[61].unspoken, 0);
    assert_eq!(report.unspoken_units, 4005);
    assert!((report.unspoken_ratio - 0.1291).abs() <= 0.005);
    assert!((report.worst_chunk_ratio - 0.327).abs() <= 0.005);
    assert!(report.unspoken_ratio >= 0.05 && report.worst_chunk_ratio >= 0.20);
}
fn tts14b_alignment(
    units: usize,
    unspoken: usize,
    windows: Vec<(usize, usize)>,
) -> align::Alignment {
    align::Alignment {
        spans: (0..units as i64)
            .map(|i| super::audio_timings::Span::new(i, i + 1, i as f64, i as f64))
            .collect(),
        matched_anchors: 1,
        windows: windows
            .into_iter()
            .map(|(units, unspoken)| align::WindowStat { units, unspoken })
            .collect(),
        unspoken_units: unspoken,
    }
}
/// 验证阈值边界。整节恰好 5% 或最差分块恰好 20% 都应拒绝。
/// 小于这两个阈值且存在缺失时给出警告，无缺失时通过。
#[test]
fn tts14b_gate_threshold_boundaries() {
    use crate::audio::alignment::{assess_completeness, Completeness};
    // Exactly 5%: 5/100 == 0.05 as f64, the same value as the threshold.
    let exactly_five = tts14b_alignment(100, 5, vec![(100, 5)]);
    assert_eq!(
        assess_completeness(&exactly_five).level,
        Completeness::Reject
    );
    // Just below 5% on both rules: warn.
    let just_below = tts14b_alignment(100, 4, vec![(100, 4)]);
    assert!(assess_completeness(&just_below).unspoken_ratio < 0.05);
    assert_eq!(assess_completeness(&just_below).level, Completeness::Warn);
    // Fractional boundary: 4.99% rendition share warns, not rejects.
    let four_ninety_nine = tts14b_alignment(10_000, 499, vec![(10_000, 499)]);
    assert!(assess_completeness(&four_ninety_nine).unspoken_ratio < 0.05);
    assert_eq!(
        assess_completeness(&four_ninety_nine).level,
        Completeness::Warn
    );
    // Exactly 20% worst chunk with the rendition ratio below 5%: reject.
    let exactly_twenty = tts14b_alignment(100, 4, vec![(20, 4), (80, 0)]);
    assert_eq!(assess_completeness(&exactly_twenty).worst_chunk_ratio, 0.2);
    assert_eq!(
        assess_completeness(&exactly_twenty).level,
        Completeness::Reject
    );
    // 15% worst chunk: warn.
    let fifteen = tts14b_alignment(100, 3, vec![(20, 3), (80, 0)]);
    assert_eq!(assess_completeness(&fifteen).level, Completeness::Warn);
    // Fractional boundary: 19.99% worst chunk with the rendition share
    // diluted below 5% still warns; only >= 20% rejects.
    let nineteen_ninety_nine = tts14b_alignment(40_000, 1_999, vec![(10_000, 1_999), (30_000, 0)]);
    assert!(assess_completeness(&nineteen_ninety_nine).worst_chunk_ratio < 0.20);
    assert!(assess_completeness(&nineteen_ninety_nine).unspoken_ratio < 0.05);
    assert_eq!(
        assess_completeness(&nineteen_ninety_nine).level,
        Completeness::Warn
    );
    // Clean: pass.
    let clean = tts14b_alignment(100, 0, vec![(60, 0), (40, 0)]);
    assert_eq!(assess_completeness(&clean).level, Completeness::Pass);
}
/// 末尾连续单元均被压到 5 毫秒。恰好 7 个单元未达到最短连续长度，应通过检查。
/// 达到 8 个就拒绝。
#[test]
fn tts14b_unspoken_run_length_boundary() {
    fn run_case(trailing: usize) -> usize {
        let text = "字".repeat(92 + trailing);
        let tokens = vec![RecToken {
            text: "字".repeat(92),
            start: 0.,
            end: 10.,
        }];
        // The trailing spread gets 0.02 s for its units: 5 ms each at 4
        // units, still <=10 ms; only the run length differs.
        let chunks = vec![super::audio_timings::Span::new(
            0,
            text.encode_utf16().count() as i64,
            0.,
            10. + 0.02 * trailing as f64 / 4.,
        )];
        let aligned = align::align_cancellable_with_evidence(
            &text,
            &tokens,
            Some(&chunks),
            10. + 0.02 * trailing as f64 / 4.,
            Limits::default(),
            || false,
        );
        aligned.unspoken_units
    }
    assert_eq!(run_case(7), 0);
    assert_eq!(run_case(8), 8);
}
/// 持久化诊断应能按规范 JSON 往返转换，格式异常的内容不能返回给客户端。
#[test]
fn tts14b_audio_incomplete_serialization() {
    use crate::audio::alignment::{AudioIncomplete, Completeness};
    let diagnostic = AudioIncomplete {
        level: Completeness::Warn,
        unspoken_ratio: 0.0183,
        worst_chunk_ratio: 0.12,
        unspoken_units: 176,
        units: 9622,
    };
    let json = diagnostic.to_json();
    assert_eq!(
        AudioIncomplete::parse(&json).unwrap().level,
        Completeness::Warn
    );
    assert_eq!(AudioIncomplete::parse(&json).unwrap().unspoken_units, 176);
    assert!(diagnostic.to_string().contains("audio incomplete"));
    for bad in [
        "",
        "null",
        "{}",
        r#"{"level":"nope","unspoken_ratio":0.1,"worst_chunk_ratio":0.1,"unspoken_units":1,"units":2}"#,
        // "pass" is not a valid persisted/exposed level (OpenAPI carries
        // only reject and warning).
        r#"{"level":"pass","unspoken_ratio":0.0,"worst_chunk_ratio":0.0,"unspoken_units":0,"units":2}"#,
        r#"{"level":"reject","unspoken_ratio":1.5,"worst_chunk_ratio":0.1,"unspoken_units":1,"units":2}"#,
        r#"{"level":"reject","unspoken_ratio":0.1,"worst_chunk_ratio":0.1,"unspoken_units":-1,"units":2}"#,
        r#"{"level":"reject","unspoken_ratio":0.1,"worst_chunk_ratio":0.1,"unspoken_units":1}"#,
    ] {
        assert!(AudioIncomplete::parse(bad).is_none(), "{bad}");
    }
}
