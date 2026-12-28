use super::*;
use axum::{
    body::Body,
    extract::{FromRequest, Multipart},
    http::Request,
};
use input::{Break, Config, Reading};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use task::{FailureCode, Phase, Reason};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    net::TcpListener,
};

const ID: &str = "11111111-1111-4111-8111-111111111111";
const RID: &str = "22222222-2222-4222-8222-222222222222";
const TEXT: &str = "\u{feff}晴😀\r\n 霁雨风云夜星月";
const AUDIO: &[u8] = b"synthetic transport bytes";
const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn expected() -> Expected<'static> {
    Expected {
        id: uuid4(ID).unwrap(),
        request_sha256: Some(HASH),
    }
}

fn config() -> Config {
    Config {
        revision_id: "test-01.2".into(),
        model: Model::Qwen3Tts,
        speed: 1.125,
        reference_text: "甲乙".into(),
        readings: vec![Reading {
            start_char: 1,
            end_char: 2,
            spoken: "晴".into(),
            phonetic: Some("[q][íng]".into()),
        }],
        breaks: vec![Break {
            end_char: 4,
            pause_ms: 100,
        }],
        max_failed_char_percent: Some(12.5),
        retry_of: Some(RID.into()),
    }
}
fn section() -> Section {
    Section::new(config(), TEXT.into()).unwrap()
}

fn wav(rate: u32, n: u32) -> Vec<u8> {
    let size = n * 2;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((size + 36).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend(size.to_le_bytes());
    bytes.resize(44 + size as usize, 1);
    bytes
}

#[test]
fn input_bounds_and_reproducible_defaults() {
    let s = section();
    for rate in [16000, 22050, 24000, 44100, 48000] {
        for n in [rate * 3, rate * 30] {
            assert!(s.form(&wav(rate, n)).is_ok());
        }
    }
    for (rate, n) in [(16000, 47999), (16000, 480001), (8000, 24000)] {
        assert!(s.form(&wav(rate, n)).is_err());
    }
    let mut bytes = wav(16000, 48000);
    for offset in [0, 4, 20, 22, 28, 32, 34, 40] {
        bytes[offset] ^= 1;
        assert!(s.form(&bytes).is_err());
        bytes[offset] ^= 1;
    }
    bytes[44..].fill(0);
    assert!(s.form(&bytes).is_err());
    let mut cfg = config();
    cfg.model = Model::CosyVoice3;
    cfg.max_failed_char_percent = None;
    cfg.retry_of = None;
    cfg.readings.clear();
    cfg.breaks.clear();
    let wire = serde_json::to_value(&cfg).unwrap();
    assert_eq!(wire["model"], "cosyvoice3");
    assert!(wire.get("max_failed_char_percent").is_none() && wire.get("retry_of").is_none());
    assert!(Section::new(cfg, "第123章".into()).is_ok());
    let mutations: &[fn(&mut Config)] = &[
        |c: &mut Config| c.revision_id = "bad/id".into(),
        |c| c.reference_text = "甲".repeat(2001),
        |c| c.speed = f64::NAN,
        |c| c.max_failed_char_percent = Some(100.01),
        |c| c.retry_of = Some(Uuid::nil().to_string()),
        |c| c.breaks[0].pause_ms = 3001,
        |c| {
            c.breaks.push(Break {
                end_char: 4,
                pause_ms: 0,
            })
        },
        |c| c.readings[0].end_char = 5,
        |c| c.readings[0].phonetic = Some("[q]".into()),
        |c| {
            c.readings.push(Reading {
                start_char: 1,
                end_char: 3,
                spoken: "天".into(),
                phonetic: None,
            })
        },
        |c| {
            c.readings[0].end_char = 3;
            c.breaks[0].end_char = 2;
        },
    ];
    for change in mutations {
        let mut cfg = config();
        change(&mut cfg);
        assert!(Section::new(cfg, TEXT.into()).is_err());
    }
}

fn sha(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn meta(b: &[u8]) -> Value {
    json!({"bytes":b.len(),"sha256":sha(b)})
}
fn queued() -> Value {
    json!({"task_id":ID,"request_sha256":HASH,"status":"queued","phase":"queued","error":null,
        "result":null,"resource_id":null,"progress":{"percent":0,"approved":0,"total":2,"attempts":0}})
}

struct Fixture {
    task: Value,
    tl: Value,
    qa: Value,
}
impl Fixture {
    fn new(warnings: bool) -> Self {
        let mut task = queued();
        let link = json!({"version":1,"task_id":ID,"revision_id":"test-01.2","request_sha256":HASH,
            "audio_sha256":sha(AUDIO),"text_sha256":sha(TEXT.as_bytes())});
        let mut tl = link.clone();
        let mut qa = link;
        let first = json!({"start_char":0,"end_char":4,"start_ms":0,"end_ms":500});
        let chunks = json!([first,{"start_char":4,"end_char":6,"start_ms":500,"end_ms":500},
            {"start_char":6,"end_char":13,"start_ms":500,"end_ms":1000}]);
        tl.as_object_mut().unwrap().extend(json!({"granularity":"chunk","offset_unit":"unicode_codepoint","time_unit":"millisecond",
            "sample_rate":24000,"samples":24001,"duration_ms":1000,"chunks":chunks}).as_object().unwrap().clone());
        let n = u8::from(warnings);
        let summary = json!({"total_chars":8,"failed_chars":n,"failed_segments":n,
            "failed_char_percent":12.5*f64::from(n),"max_failed_char_percent":12.5});
        qa.as_object_mut().unwrap().extend(json!({"policy":"section-zh-v4","summary":summary,
            "verdict":if warnings {"passed_with_warnings"} else {"passed"},
            "model":"qwen3-tts","speed":1.125,"asr":"SenseVoice","phones":"HanziFlow","scope":"post_speed_pcm",
            "segments":2,"attempts":4,"retakes":2,"earlier_rounds":[],"reused":1,
            "explicit_marks":1,"unaligned_unmarked":1,"speech_samples":21601,
            "units":[{"segments":1,"attempts":3,"earlier_rounds":[{"segments":1,"approved":0,"attempts":2}]},
                {"segments":1,"attempts":1,"reused":1}],
            "details":[{"chunk":0,"attempt":1,"aligned":true,"marks":1,"homophones":0,"pause_ms":100},
                {"chunk":2,"attempt":1,"aligned":false,"marks":0,"from_prior":true,"homophones":0,"pause_ms":0}]
        }).as_object().unwrap().clone());
        if warnings {
            let mut warning = first;
            warning["reasons"] = json!(["pace"]);
            warning["repair_round"] = json!(1);
            warning["chars"] = json!(1);
            qa["details"][0]["warning"] = warning;
        }
        task["status"] = json!("succeeded");
        task["phase"] = json!("ready");
        task["resource_id"] = json!(RID);
        task["progress"] = json!({"percent":100,"approved":2-n,"total":2,"attempts":4});
        task["result"] = json!({"duration_ms":1000,"quality":summary,"parts":{
            "audio":meta(AUDIO),"timeline":meta(tl.to_string().as_bytes()),"quality":meta(qa.to_string().as_bytes())}});
        Self { task, tl, qa }
    }
    fn verify(&self) -> Result<reports::Checked, Error> {
        self.verify_for(&section())
    }
    fn verify_for(&self, s: &Section) -> Result<reports::Checked, Error> {
        let task = parse_for(&self.task, s)?;
        let State::Succeeded(success) = task.state() else {
            panic!()
        };
        reports::verify(
            s,
            &task,
            &success.manifest,
            &self.tl.to_string(),
            &self.qa.to_string(),
        )
    }
}

fn parse(value: &Value) -> Result<Task, Error> {
    parse_for(value, &section())
}

fn parse_for(value: &Value, s: &Section) -> Result<Task, Error> {
    Task::parse(
        &serde_json::to_vec(value).unwrap(),
        expected(),
        s,
        Duration::ZERO,
        false,
    )
}

#[test]
fn binds_marks_and_pauses_to_original_ranges() {
    let mut f = Fixture::new(false);
    f.qa["details"][0]["marks"] = json!(0);
    f.qa["explicit_marks"] = json!(0);
    assert!(matches!(f.verify(), Err(Error::Integrity)));

    let mut f = Fixture::new(false);
    f.qa["details"][0]["pause_ms"] = json!(0);
    f.qa["speech_samples"] = json!(24001);
    assert!(matches!(f.verify(), Err(Error::Integrity)));

    let f = Fixture::new(false);
    let mut cfg = config();
    cfg.breaks[0].end_char = 3;
    assert!(f
        .verify_for(&Section::new(cfg, TEXT.into()).unwrap())
        .is_err());

    let mut cfg = config();
    cfg.breaks.insert(
        0,
        Break {
            end_char: 13,
            pause_ms: 0,
        },
    );
    cfg.readings[0].spoken = "晴天啊".into();
    cfg.readings[0].phonetic = Some("[q][íng]天[ā]".into());
    let mut f = Fixture::new(false);
    f.qa["details"][0]["marks"] = json!(2);
    f.qa["explicit_marks"] = json!(2);
    let text = TEXT.replace('晴', "★");
    f.tl["text_sha256"] = json!(sha(text.as_bytes()));
    f.qa["text_sha256"] = f.tl["text_sha256"].clone();
    assert!(f.verify_for(&Section::new(cfg, text).unwrap()).is_ok());

    // A reading with no pronunciation markup still requires speech.
    let mut cfg = config();
    cfg.readings.push(Reading {
        start_char: 5,
        end_char: 6,
        spoken: "星".into(),
        phonetic: None,
    });
    let text = TEXT.replace(' ', "★");
    let mut f = Fixture::new(false);
    f.tl["text_sha256"] = json!(sha(text.as_bytes()));
    f.qa["text_sha256"] = f.tl["text_sha256"].clone();
    let s = Section::new(cfg, text).unwrap();
    assert!(matches!(f.verify_for(&s), Err(Error::Integrity)));
    f.tl["chunks"][1]["end_char"] = json!(5);
    f.tl["chunks"][2]["start_char"] = json!(5);
    assert!(f.verify_for(&s).is_ok());
}

#[test]
fn allows_default_and_repair_pauses_without_splitting_readings() {
    for (text, pause, wrong) in [
        ("雨晴霁\n风云夜星月", 220, 0),
        ("雨晴霁。风云夜星月", 165, 220),
        ("雨晴霁，风云夜星月", 100, 165),
        ("雨晴霁。风云夜星月", 100, 0),
        ("雨晴霁 风云夜星月", 0, 100),
    ] {
        let mut cfg = config();
        cfg.breaks.clear();
        let mut f = Fixture::new(false);
        f.tl["text_sha256"] = json!(sha(text.as_bytes()));
        f.qa["text_sha256"] = f.tl["text_sha256"].clone();
        f.tl["chunks"].as_array_mut().unwrap().remove(1);
        f.tl["chunks"][1]["start_char"] = json!(4);
        f.tl["chunks"][1]["end_char"] = json!(9);
        f.qa["details"][1]["chunk"] = json!(1);
        f.qa["details"][0]["pause_ms"] = json!(pause);
        f.qa["speech_samples"] = json!(24001 - 24 * pause);
        f.qa.as_object_mut().unwrap().remove("units");
        f.qa["earlier_rounds"] = json!([{"segments":1,"approved":0,"attempts":2}]);
        f.qa["reused"] = json!(0);
        f.qa["details"][1]["from_prior"] = json!(false);
        let s = Section::new(cfg, text.into()).unwrap();
        assert!(f.verify_for(&s).is_ok(), "{text} {pause}");
        if pause == 165 {
            let mut cfg = config();
            cfg.breaks.clear();
            cfg.readings[0].end_char = 5;
            assert!(f
                .verify_for(&Section::new(cfg, text.into()).unwrap())
                .is_err());
            f.qa["earlier_rounds"] = json!([]);
            assert!(matches!(f.verify_for(&s), Err(Error::Integrity)));
            f.qa["earlier_rounds"] = json!([{"segments":1,"approved":0,"attempts":2}]);
        }
        f.qa["details"][0]["pause_ms"] = json!(wrong);
        f.qa["speech_samples"] = json!(24001 - 24 * wrong);
        assert!(matches!(f.verify_for(&s), Err(Error::Integrity)));
    }
}

fn positional(value: &mut Value, fields: &str) {
    *value = Value::Array(
        fields
            .split_whitespace()
            .map(|k| value[k].clone())
            .collect(),
    );
}

#[test]
fn requires_json_objects_and_string_identifiers() {
    for (path, fields) in [
        (
            "",
            "task_id request_sha256 status phase progress error resource_id result",
        ),
        ("/progress", "percent approved total attempts"),
        ("/result", "quality duration_ms parts"),
        (
            "/result/quality",
            "total_chars failed_chars failed_segments failed_char_percent max_failed_char_percent",
        ),
        ("/result/parts", "audio timeline quality"),
        ("/result/parts/audio", "bytes sha256"),
    ] {
        let mut t = Fixture::new(true).task;
        positional(t.pointer_mut(path).unwrap(), fields);
        assert!(matches!(parse(&t), Err(Error::Protocol)), "{path}");
    }
    for key in ["phase", "status"] {
        let mut t = queued();
        t[key] = json!({"queued":null});
        assert!(matches!(parse(&t), Err(Error::Protocol)));
    }
    let mut f = Fixture::new(true);
    positional(
        &mut f.tl["chunks"][0],
        "start_char end_char start_ms end_ms",
    );
    assert!(matches!(f.verify(), Err(Error::Protocol)));
    for (path, fields) in [
        ("", "version task_id revision_id request_sha256 text_sha256 audio_sha256 policy verdict summary model speed asr phones scope segments attempts retakes earlier_rounds reused explicit_marks unaligned_unmarked speech_samples details units"),
        ("/details/0", "chunk attempt aligned marks alternate from_prior homophones particles pause_ms warning"),
        ("/details/0/warning", "start_char end_char start_ms end_ms reasons chars repair_round restored"),
        ("/units/0", "segments attempts earlier_rounds reused"),
        ("/units/0/earlier_rounds/0", "segments approved attempts"),
    ] {
        let mut f = Fixture::new(true);
        f.qa["details"][0]["alternate"] = json!(false);
        f.qa["details"][0]["from_prior"] = json!(false);
        f.qa["details"][0]["particles"] = json!(0);
        f.qa["units"][0]["reused"] = json!(0);
        positional(f.qa.pointer_mut(path).unwrap(), fields);
        assert!(matches!(f.verify(), Err(Error::Protocol)), "{path}");
    }
    let mut f = Fixture::new(true);
    f.qa["model"] = json!({"qwen3-tts":null});
    assert!(matches!(f.verify(), Err(Error::Protocol)));
    let mut cfg = serde_json::to_value(config()).unwrap();
    assert!(serde_json::from_value::<Config>(cfg.clone()).is_ok());
    positional(
        &mut cfg["readings"][0],
        "start_char end_char spoken phonetic",
    );
    assert!(serde_json::from_value::<Config>(cfg).is_err());
    let duplicate = queued()
        .to_string()
        .replace("\"total\":2", "\"total\":2,\"total\":2");
    assert!(matches!(
        Task::parse(
            duplicate.as_bytes(),
            expected(),
            &section(),
            Duration::ZERO,
            false
        ),
        Err(Error::Protocol)
    ));
}

#[test]
fn refuses_inconsistent_states_and_manifest() {
    for (path, value) in [
        ("/task_id", json!(RID)),
        ("/request_sha256", json!("b".repeat(64))),
        ("/resource_id", json!(Uuid::nil().to_string())),
        ("/status", json!("unknown")),
        ("/phase", json!("failed")),
        ("/status", json!("running")),
        ("/progress/approved", json!(2)),
        ("/progress/percent", json!(99)),
        ("/result/quality", Value::Null),
        ("/result/quality/failed_char_percent", json!(12.49)),
        ("/result/quality/max_failed_char_percent", json!(12.4)),
        ("/result/parts/audio/bytes", json!(u64::MAX)),
        ("/result/parts/audio/bytes", json!(0)),
        ("/result/parts/quality/sha256", json!("not-a-digest")),
        ("/error", json!({"code":"engine_error","issues":[]})),
    ] {
        let mut t = Fixture::new(true).task;
        *t.pointer_mut(path).unwrap() = value;
        assert!(parse(&t).is_err(), "{path}");
    }
    let mut t = Fixture::new(false).task;
    t["result"]["parts"]["audio"]["bytes"] = json!(1u64 << 33);
    assert!(parse(&t).is_ok());
    t.as_object_mut().unwrap().remove("error");
    assert!(parse(&t).is_err());
}

#[test]
fn rejects_rehashed_but_unrelated_or_inconsistent_reports() {
    for field in [
        "task_id",
        "request_sha256",
        "audio_sha256",
        "text_sha256",
        "revision_id",
        "version",
    ] {
        for timeline in [true, false] {
            let mut f = Fixture::new(true);
            let report = if timeline { &mut f.tl } else { &mut f.qa };
            report[field] = if field == "version" {
                json!(2)
            } else {
                json!("b".repeat(64))
            };
            assert!(f.verify().is_err(), "{field}");
        }
    }
    for (path, value) in [
        ("/sample_rate", json!(44100)),
        ("/duration_ms", json!(1001)),
        ("/samples", json!(24002)),
        ("/chunks/2/start_ms", json!(0)),
        ("/chunks/1/start_char", json!(3)),
        ("/chunks/2/end_char", json!(12)),
        ("/chunks/1/end_ms", json!(501)),
    ] {
        let mut f = Fixture::new(true);
        *f.tl.pointer_mut(path).unwrap() = value;
        assert!(f.verify().is_err(), "{path}");
    }
    let mut extra = Fixture::new(true);
    extra.tl["chunks"][1]["extra"] = json!(true);
    assert!(extra.verify().is_err());
    for (path, value) in [
        ("/policy", json!("section-zh-v3")),
        ("/speed", json!(1.0)),
        ("/model", json!("cosyvoice3")),
        ("/verdict", json!("passed")),
        ("/speech_samples", json!(u64::MAX)),
        ("/retakes", json!(u64::MAX)),
        ("/explicit_marks", json!(0)),
        ("/unaligned_unmarked", json!(0)),
        ("/summary/failed_chars", json!(2)),
        ("/details/1/chunk", json!(1)),
        ("/details/0/pause_ms", json!(0)),
        ("/details/0/aligned", json!(false)),
        ("/details/0/warning/chars", json!(2)),
        ("/details/0/warning/start_ms", json!(1)),
        ("/details/0/warning/reasons", json!(["no_audio"])),
        ("/details/0/warning/repair_round", json!(2)),
        ("/units/0/segments", json!(u64::MAX)),
        ("/units/0/attempts", json!(1)),
        ("/units/1/reused", json!(0)),
        ("/units/0/earlier_rounds/0/approved", json!(1)),
        (
            "/earlier_rounds",
            json!([{"segments":1,"attempts":1,"approved":0}]),
        ),
    ] {
        let mut f = Fixture::new(true);
        *f.qa.pointer_mut(path).unwrap() = value;
        assert!(f.verify().is_err(), "{path}");
    }
}

#[test]
fn settled_failures_bind_reasons_progress_and_counts() {
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["progress"] = json!({"percent":65,"approved":1,"total":2,"attempts":6});
    t["error"] = json!({"code":"quality_blocked","reuse_until_ms":123456,
        "issues":[{"start_char":6,"end_char":13,"reasons":["signal"]}],
        "quality":{"total_chars":8,"failed_chars":7,"failed_segments":1,
                   "failed_char_percent":87.5,"max_failed_char_percent":12.5}});
    assert!(parse(&t).is_ok());
    for (path, value) in [
        ("/error/code", json!("audio_unavailable")),
        ("/error/code", json!({"quality_blocked":null})),
        ("/error/issues/0/reasons", json!([{"signal":null}])),
        ("/error/issues/0/reasons", json!(["no_audio"])),
        ("/error/issues/0/start_char", json!(7)),
        (
            "/error/quality",
            json!({"total_chars":7,"failed_chars":7,"failed_segments":1,
                   "failed_char_percent":100,"max_failed_char_percent":12.5}),
        ),
        ("/progress/approved", json!(0)),
        ("/progress/attempts", json!(1)),
        ("/progress/percent", json!(46)),
    ] {
        let mut bad = t.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(matches!(parse(&bad), Err(Error::Protocol)), "{path}");
    }
    for (path, fields) in [
        ("/error", "code quality issues reuse_until_ms"),
        ("/error/issues/0", "start_char end_char reasons"),
    ] {
        let mut bad = t.clone();
        positional(bad.pointer_mut(path).unwrap(), fields);
        assert!(matches!(parse(&bad), Err(Error::Protocol)));
    }
    t["error"]["code"] = json!("audio_unavailable");
    t["error"]["issues"][0]["reasons"] = json!(["no_audio"]);
    assert!(parse(&t).is_ok());
    t["error"]["issues"][0] = json!({"start_char":0,"end_char":4,"reasons":["no_audio"]});
    t["error"]["quality"]["failed_chars"] = json!(1);
    t["error"]["quality"]["failed_char_percent"] = json!(12.5);
    assert!(parse(&t).is_ok());
    t["error"]["code"] = json!("quality_blocked");
    assert!(parse(&t).is_err());

    // No picks in an active unit: counts aren't settled and the list can
    // contain ordinary warnings from prior units.
    t["error"]["code"] = json!("audio_unavailable");
    t["error"]["issues"][0]["reasons"] = json!(["pace"]);
    t["error"]["quality"] = Value::Null;
    t["error"]["reuse_until_ms"] = Value::Null;
    t["progress"] = json!({"percent":10,"approved":1,"total":9,"attempts":2});
    assert!(parse(&t).is_ok());
    t["error"]["issues"] = json!([{"start_char":0,"end_char":4,"reasons":["pace"]},
        {"start_char":3,"end_char":6,"reasons":["no_audio"]}]);
    assert!(parse(&t).is_err());
    t["error"]["issues"].as_array_mut().unwrap().pop();
    t["error"]["issues"][0]["end_char"] = json!(14);
    assert!(parse(&t).is_err());
}

#[test]
fn settled_progress_counts_indivisible_speech_separately_from_source_chars() {
    for (text, limit, approved, percent) in [("abc雨", 12.5, 2, 63), ("120雨", 10.0, 3, 71)] {
        let mut cfg = config();
        cfg.max_failed_char_percent = Some(limit);
        cfg.readings[0] = Reading {
            start_char: 0,
            end_char: 3,
            spoken: "一百二十".into(),
            phonetic: None,
        };
        cfg.breaks[0] = Break {
            end_char: 3,
            pause_ms: 300,
        };
        let s = Section::new(cfg, text.into()).unwrap();
        let mut t = queued();
        t["status"] = json!("failed");
        t["phase"] = json!("failed");
        t["progress"] = json!({"percent":47,"approved":1,"total":2,"attempts":6});
        t["error"] = json!({"code":"quality_blocked",
            "issues":[{"start_char":3,"end_char":4,"reasons":["signal"]}],
            "quality":{"total_chars":4,"failed_chars":1,"failed_segments":1,
                       "failed_char_percent":25,"max_failed_char_percent":limit}});
        assert!(parse_for(&t, &s).is_ok());
        let mut split = t.clone();
        split["progress"] = json!({"percent":percent,"approved":approved,
            "total":approved+1,"attempts":approved+5});
        assert!(matches!(parse_for(&split, &s), Err(Error::Protocol)));
        for (attempts, ok) in [(30, true), (31, false), (61, false), (u64::MAX, false)] {
            t["progress"]["attempts"] = json!(attempts);
            assert_eq!(parse_for(&t, &s).is_ok(), ok, "{text} {attempts}");
        }
    }
}

#[test]
fn settled_failure_attempts_are_bounded_by_spoken_tokens() {
    let summary = |total_chars: u64, failed_chars: u64, failed_segments: u64| {
        json!({
            "total_chars": total_chars,
            "failed_chars": failed_chars,
            "failed_segments": failed_segments,
            "failed_char_percent": ((100 * failed_chars) as f64) / (total_chars as f64),
            "max_failed_char_percent": 10.0
        })
    };
    let failure = |issues: Value, quality: Value, progress: Value| {
        let mut t = queued();
        t["status"] = json!("failed");
        t["phase"] = json!("failed");
        t["progress"] = progress;
        t["error"] = json!({"code":"quality_blocked","issues":issues,"quality":quality});
        t
    };
    let check = |label: &str, s: &Section, t: &Value, max: u64| {
        for (attempts, ok) in [(max, true), (max + 1, false)] {
            let mut wire = t.clone();
            wire["progress"]["attempts"] = json!(attempts);
            assert_eq!(
                parse_for(&wire, s).is_ok(),
                ok,
                "{label} attempts={attempts}"
            );
        }
    };

    // One indivisible explicit reading covering "120": 15 candidates are
    // possible, 16 are not, regardless of the three source code points.
    let mut cfg = config();
    cfg.readings = vec![Reading {
        start_char: 0,
        end_char: 3,
        spoken: "一百二十".into(),
        phonetic: None,
    }];
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "120".into()).unwrap();
    let t = failure(
        json!([{"start_char":0,"end_char":3,"reasons":["signal"]}]),
        summary(3, 3, 1),
        json!({"percent":0,"approved":0,"total":1,"attempts":15}),
    );
    check("explicit reading", &s, &t, 15);

    // An unannotated continuous English/digit run is also one atomic token.
    let mut cfg = config();
    cfg.readings.clear();
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "kid".into()).unwrap();
    let t = failure(
        json!([{"start_char":0,"end_char":3,"reasons":["signal"]}]),
        summary(3, 3, 1),
        json!({"percent":0,"approved":0,"total":1,"attempts":15}),
    );
    check("unannotated english run", &s, &t, 15);

    // A symbol-only reading is also one token, here in the failed range.
    let mut cfg = config();
    cfg.readings = vec![Reading {
        start_char: 0,
        end_char: 1,
        spoken: "星".into(),
        phonetic: None,
    }];
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "★".into()).unwrap();
    let t = failure(
        json!([{"start_char":0,"end_char":1,"reasons":["signal"]}]),
        summary(1, 1, 1),
        json!({"percent":0,"approved":0,"total":1,"attempts":15}),
    );
    check("failed symbol reading", &s, &t, 15);

    // Approved and failed ranges share one whole-section bound; punctuation,
    // spaces and newlines add no tokens. "甲，★乙 丙\n丁" has five tokens in
    // eight code points, so 75 attempts are allowed and 76 are rejected.
    let mut cfg = config();
    cfg.readings = vec![Reading {
        start_char: 1,
        end_char: 3,
        spoken: "星".into(),
        phonetic: None,
    }];
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "甲，★乙 丙\n丁".into()).unwrap();
    let t = failure(
        json!([{"start_char":7,"end_char":8,"reasons":["signal"]}]),
        summary(5, 1, 1),
        json!({"percent":80,"approved":4,"total":5,"attempts":75}),
    );
    check("mixed spans and punctuation", &s, &t, 75);

    // Moving the boundary between approved and failed ranges does not change
    // the whole-section token bound for "甲乙丙" (three tokens -> 45).
    let mut cfg = config();
    cfg.readings.clear();
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "甲乙丙".into()).unwrap();
    for (issues, failed, segments, approved, total, percent) in [
        (
            json!([{"start_char":2,"end_char":3,"reasons":["signal"]}]),
            1,
            1,
            2,
            3,
            80,
        ),
        (
            json!([{"start_char":1,"end_char":3,"reasons":["signal"]}]),
            2,
            1,
            1,
            2,
            80,
        ),
        (
            json!([
                {"start_char":1,"end_char":2,"reasons":["signal"]},
                {"start_char":2,"end_char":3,"reasons":["signal"]}
            ]),
            2,
            2,
            1,
            3,
            80,
        ),
    ] {
        let t = failure(
            issues,
            summary(3, failed, segments),
            json!({"percent":percent,"approved":approved,"total":total,"attempts":45}),
        );
        check("mixed partition", &s, &t, 45);
    }

    // The automatic chapter ordinal "120" counts as one token, so "第120章"
    // has three tokens (45 attempts) rather than five.
    let mut cfg = config();
    cfg.readings.clear();
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "第120章".into()).unwrap();
    let t = failure(
        json!([{"start_char":0,"end_char":5,"reasons":["signal"]}]),
        summary(5, 5, 1),
        json!({"percent":0,"approved":0,"total":1,"attempts":45}),
    );
    check("automatic chapter ordinal", &s, &t, 45);

    // In "第120章雨", an approved ordinal (three tokens) plus the failed
    // character (one token) still bounds the whole section at 60 attempts.
    let mut cfg = config();
    cfg.readings.clear();
    cfg.breaks.clear();
    cfg.max_failed_char_percent = Some(10.0);
    let s = Section::new(cfg, "第120章雨".into()).unwrap();
    let t = failure(
        json!([{"start_char":5,"end_char":6,"reasons":["signal"]}]),
        summary(6, 1, 1),
        json!({"percent":80,"approved":1,"total":2,"attempts":60}),
    );
    check("approved ordinal and failed character", &s, &t, 60);
}

#[test]
fn failure_ranges_respect_automatic_ordinals_even_before_final_counts() {
    let mut cfg = config();
    cfg.breaks.clear();
    cfg.readings.clear();
    let s = Section::new(cfg, "第120章雨".into()).unwrap();
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["progress"] = json!({"percent":47,"approved":1,"total":2,"attempts":6});
    t["error"] = json!({"code":"quality_blocked",
        "issues":[{"start_char":0,"end_char":1,"reasons":["signal"]}],
        "quality":{"total_chars":6,"failed_chars":1,"failed_segments":1,
                   "failed_char_percent":100.0/6.0,"max_failed_char_percent":12.5}});
    assert!(parse_for(&t, &s).is_ok());
    t["progress"] = json!({"percent":76,"approved":4,"total":5,"attempts":9});
    assert!(matches!(parse_for(&t, &s), Err(Error::Protocol)));
    t["progress"] = json!({"percent":47,"approved":1,"total":2,"attempts":6});
    t["error"]["issues"][0]["end_char"] = json!(2);
    t["error"]["quality"]["failed_chars"] = json!(2);
    t["error"]["quality"]["failed_char_percent"] = json!(200.0 / 6.0);
    assert!(matches!(parse_for(&t, &s), Err(Error::Protocol)));
    t["error"]["code"] = json!("audio_unavailable");
    t["error"]["quality"] = Value::Null;
    t["error"]["issues"][0]["reasons"] = json!(["no_audio"]);
    t["error"]["issues"][0]["start_char"] = json!(2);
    t["error"]["issues"][0]["end_char"] = json!(6);
    assert!(matches!(parse_for(&t, &s), Err(Error::Protocol)));
    t["error"]["issues"][0]["start_char"] = json!(4);
    assert!(parse_for(&t, &s).is_ok());
}

#[test]
fn failure_ranges_cannot_overlap_or_invent_symbol_counts() {
    let mut cfg = config();
    cfg.breaks.clear();
    cfg.readings[0].phonetic = None;
    let s = Section::new(cfg, "云★雨风".into()).unwrap();
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["progress"] = json!({"percent":47,"approved":1,"total":2,"attempts":6});
    t["error"] = json!({"code":"quality_blocked",
        "issues":[{"start_char":2,"end_char":4,"reasons":["signal"]}],
        "quality":{"total_chars":3,"failed_chars":2,"failed_segments":1,
                   "failed_char_percent":200.0/3.0,"max_failed_char_percent":12.5}});
    assert!(parse_for(&t, &s).is_ok());
    t["error"]["quality"]["total_chars"] = json!(4);
    t["error"]["quality"]["failed_char_percent"] = json!(50);
    assert!(parse_for(&t, &s).is_err());
    // A separate approved symbol-only segment contributes one character.
    t["progress"] = json!({"percent":63,"approved":2,"total":3,"attempts":7});
    assert!(parse_for(&t, &s).is_ok());
    t["progress"] = json!({"percent":31,"approved":1,"total":3,"attempts":11});
    t["error"]["quality"]["failed_segments"] = json!(2);
    t["error"]["quality"]["failed_chars"] = json!(3);
    t["error"]["quality"]["failed_char_percent"] = json!(75);
    t["error"]["issues"]
        .as_array_mut()
        .unwrap()
        .push(json!({"start_char":1,"end_char":2,"reasons":["pace"]}));
    assert!(parse_for(&t, &s).is_ok());
    t["error"]["issues"][1]["end_char"] = json!(3);
    assert!(parse_for(&t, &s).is_err());
}

#[test]
fn interior_symbol_needs_a_cut_on_both_sides() {
    let mut cfg = config();
    cfg.readings[0].spoken = "星".into();
    cfg.readings[0].phonetic = None;
    cfg.breaks[0].end_char = 3;
    let s = Section::new(cfg, "甲★乙雨".into()).unwrap();
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["progress"] = json!({"percent":63,"approved":2,"total":3,"attempts":7});
    t["error"] = json!({"code":"quality_blocked",
        "issues":[{"start_char":3,"end_char":4,"reasons":["signal"]}],
        "quality":{"total_chars":4,"failed_chars":1,"failed_segments":1,
                   "failed_char_percent":25,"max_failed_char_percent":12.5}});
    assert!(matches!(parse_for(&t, &s), Err(Error::Protocol)));
    t["progress"] = json!({"percent":71,"approved":3,"total":4,"attempts":8});
    assert!(parse_for(&t, &s).is_ok());
    t["progress"] = json!({"percent":63,"approved":2,"total":3,"attempts":7});
    t["error"]["quality"]["total_chars"] = json!(3);
    t["error"]["quality"]["failed_char_percent"] = json!(100.0 / 3.0);
    assert!(parse_for(&t, &s).is_ok());
}

#[test]
fn approved_counts_match_exhaustive_contiguous_partitions() {
    // Enumerate all cuts independently of the validator, including forced
    // cuts. Each token is a spoken symbol, a Han letter or a single reading
    // for two letters. A final failed segment fixes the right boundary.
    for n in 1..=6 {
        for pattern in 0..1 << n {
            for forced in 0..1 << (n - 1) {
                let mut cfg = config();
                cfg.readings.clear();
                cfg.breaks.clear();
                cfg.max_failed_char_percent = Some(0.0);
                let mut text = String::new();
                let mut weights = Vec::new();
                let mut end = 0;
                for i in 0..n {
                    let (token, weight) = if pattern & (1 << i) == 0 {
                        ("★", 0)
                    } else if i % 2 == 0 {
                        ("甲", 1)
                    } else {
                        ("ab", 2)
                    };
                    text.push_str(token);
                    weights.push(weight);
                    let start = end;
                    end += token.chars().count();
                    if weight != 1 {
                        cfg.readings.push(Reading {
                            start_char: start,
                            end_char: end,
                            spoken: "星".into(),
                            phonetic: None,
                        });
                    }
                    if forced & (1 << i) != 0 {
                        cfg.breaks.push(Break {
                            end_char: end,
                            pause_ms: 0,
                        });
                    }
                }
                text.push('雨');
                let s = Section::new(cfg, text).unwrap();
                let mut possible = std::collections::HashSet::new();
                for cuts in 0..1 << (n - 1) {
                    if cuts & forced != forced {
                        continue;
                    }
                    let (mut segments, mut chars, mut letters) = (0, 0, 0);
                    for (i, weight) in weights.iter().enumerate() {
                        letters += weight;
                        if i + 1 == n || cuts & (1 << i) != 0 {
                            segments += 1;
                            chars += letters.max(1);
                            letters = 0;
                        }
                    }
                    possible.insert((segments, chars));
                }
                let mut t = queued();
                t["status"] = json!("failed");
                t["phase"] = json!("failed");
                t["error"] = json!({"code":"quality_blocked",
                    "issues":[{"start_char":end,"end_char":end+1,"reasons":["signal"]}]});
                for approved in 0..=n {
                    t["progress"] = json!({"percent":95,"approved":approved,"total":approved+1,"attempts":approved+5});
                    for chars in 0..=end {
                        t["error"]["quality"] = json!({"total_chars":chars+1,"failed_chars":1,"failed_segments":1,
                            "failed_char_percent":100.0/(chars+1) as f64,"max_failed_char_percent":0});
                        assert_eq!(
                            parse_for(&t, &s).is_ok(),
                            possible.contains(&(approved, chars)),
                            "text={} forced={forced:b} approved={approved} chars={chars}",
                            s.text
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_separate_spoken_symbol_cannot_hide_a_split_reading() {
    let mut cfg = config();
    cfg.breaks.clear();
    cfg.readings[0].start_char = 0;
    cfg.readings.push(Reading {
        start_char: 2,
        end_char: 3,
        spoken: "星".into(),
        phonetic: None,
    });
    let s = Section::new(cfg, "ab★雨".into()).unwrap();
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["progress"] = json!({"percent":63,"approved":2,"total":3,"attempts":7});
    t["error"] = json!({"code":"quality_blocked",
        "issues":[{"start_char":3,"end_char":4,"reasons":["signal"]}],
        "quality":{"total_chars":4,"failed_chars":1,"failed_segments":1,
                   "failed_char_percent":25,"max_failed_char_percent":12.5}});
    assert!(parse_for(&t, &s).is_ok());
    t["error"]["quality"]["total_chars"] = json!(3);
    t["error"]["quality"]["failed_char_percent"] = json!(100.0 / 3.0);
    assert!(matches!(parse_for(&t, &s), Err(Error::Protocol)));
    t["progress"] = json!({"percent":47,"approved":1,"total":2,"attempts":6});
    assert!(parse_for(&t, &s).is_ok());
}

#[test]
fn nullable_failures_and_decimal_limits() {
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["error"] = json!({"code":"engine_error","issues":[],"quality":null,"reuse_until_ms":null});
    assert!(
        matches!(parse(&t).unwrap().state(),State::Failed(f) if f.quality.is_none() && f.reuse_until_ms.is_none())
    );
    // 42.857142857142854 is strictly below 300/7 even though both
    // round to the same double.
    t["progress"] = json!({"percent":47,"approved":1,"total":2,"attempts":6});
    t["error"] = json!({"code":"quality_blocked","issues":[{"start_char":0,"end_char":4,"reasons":["signal","opaque"]}],
        "quality":{"total_chars":7,"failed_chars":3,"failed_segments":1,"failed_char_percent":300.0/7.0,
            "max_failed_char_percent":300.0/7.0},"reuse_until_ms":123456});
    let mut c = config();
    c.max_failed_char_percent = None;
    let s = Section::new(c, "雨晴霁\n风云星月".into()).unwrap();
    let read = |t: &Value| {
        Task::parse(
            t.to_string().as_bytes(),
            expected(),
            &s,
            Duration::ZERO,
            false,
        )
    };
    let task = read(&t).unwrap();
    let State::Failed(f) = task.state() else {
        panic!()
    };
    assert_eq!(f.code, FailureCode::QualityBlocked);
    assert_eq!(f.issues[0].reasons, [Reason::Signal, Reason::Other]);
    let preview: Value = serde_json::from_str(&f.preview()).unwrap();
    assert_eq!(preview["issues"][0]["reasons"], json!(["signal", "other"]));
    assert_eq!(f.reuse_until_ms, Some(123456));
    t["error"]["quality"]["max_failed_char_percent"] = json!(42.85714285714286);
    assert!(read(&t).is_err());
    assert!(!input::counted('\u{345}') && input::counted('Ⅲ') && input::counted('²'));
}

#[test]
fn failed_task_accepts_optional_diagnostic_object() {
    let mut t = queued();
    t["status"] = json!("failed");
    t["phase"] = json!("failed");
    t["progress"] = json!({"percent":68,"approved":1,"total":2,"attempts":3});
    t["error"] = json!({
        "code":"engine_error",
        "quality":null,
        "issues":[],
        "reuse_until_ms":null,
        "diagnostic":{
            "cause":"worker_exception",
            "exception":"MemoryError",
            "frames":["gpu.py main:251","gpu.py process:212","pipeline.py submit:82"]
        }
    });
    let task = parse(&t).unwrap();
    assert!(matches!(
        task.state(),
        State::Failed(f) if f.code == FailureCode::EngineError
    ));
    // The optional field is an object; malformed shapes remain rejected.
    for invalid in [json!("text"), json!(["text"]), json!(1), json!(true)] {
        let mut bad = t.clone();
        bad["error"]["diagnostic"] = invalid;
        assert!(matches!(parse(&bad), Err(Error::Protocol)));
    }
    // Null is treated as absent; unknown sibling fields keep their strictness.
    t["error"]["diagnostic"] = Value::Null;
    assert!(parse(&t).is_ok());
    let mut extra = queued();
    extra["status"] = json!("failed");
    extra["phase"] = json!("failed");
    extra["error"] = json!({
        "code":"processing_error",
        "quality":null,
        "issues":[],
        "reuse_until_ms":null,
        "diagnostic":{},
        "unexpected":true
    });
    assert!(matches!(parse(&extra), Err(Error::Protocol)));
}

#[test]
fn decimal_midpoint_controls_both_failure_and_success_before_download() {
    // The exact ratio is 64.002227783203125. The nearest shortest decimal
    // with an even last digit is below it, despite parsing to the same f64.
    let mut text = String::new();
    let mut issues = Vec::new();
    let mut end = 0;
    for (count, failed) in [(83_889, true), (131_072 - 83_889, false)] {
        for offset in (0..count).step_by(50) {
            let length = (count - offset).min(50);
            text.push_str(&"甲".repeat(length));
            text.push('\n');
            let start = end;
            end += length + 1;
            if failed {
                issues.push(json!({"start_char":start,"end_char":end,"reasons":["signal"]}));
            }
        }
    }
    assert_eq!(issues.len(), 1678);
    let mut blocked = queued();
    blocked["status"] = json!("failed");
    blocked["phase"] = json!("failed");
    blocked["progress"] = json!({"percent":95,"approved":944,"total":2622,"attempts":9334});
    blocked["error"] = json!({"code":"quality_blocked","issues":issues});
    let mut ready = Fixture::new(true).task;
    ready["progress"] = blocked["progress"].clone();
    ready["progress"]["percent"] = json!(100);
    ready["result"]["duration_ms"] = json!(25171200);
    for (wire, canonical, exceeded) in [
        ("64.00222778320311", "64.00222778320311", true),
        ("64.00222778320312", "64.00222778320312", true),
        ("6.400222778320312e1", "64.00222778320312", true),
        ("64.00222778320314", "64.00222778320314", false),
    ] {
        let limit: f64 = serde_json::from_str(wire).unwrap();
        let mut summary = json!({"total_chars":131072,"failed_chars":83889,"failed_segments":1678,
            "failed_char_percent":64.00222778320312});
        summary["max_failed_char_percent"] = serde_json::from_str(wire).unwrap();
        ready["result"]["quality"] = summary.clone();
        blocked["error"]["quality"] = summary;
        for explicit in [true, false] {
            let mut cfg = config();
            cfg.breaks.clear();
            cfg.readings.clear();
            cfg.max_failed_char_percent = explicit.then_some(limit);
            let encoded = serde_json::to_string(&cfg).unwrap();
            if explicit {
                let sent: Value = serde_json::from_str(&encoded).unwrap();
                assert_eq!(sent["max_failed_char_percent"].to_string(), canonical);
            }
            let s = Section::new(serde_json::from_str(&encoded).unwrap(), text.clone()).unwrap();
            assert_eq!(
                (
                    parse_for(&blocked, &s).is_ok(),
                    parse_for(&ready, &s).is_ok()
                ),
                (exceeded, !exceeded),
                "limit={wire} explicit={explicit}"
            );
        }
    }
}

#[test]
fn inherited_limits_accept_equality_and_handle_small_exponents() {
    let mut cfg = config();
    cfg.max_failed_char_percent = None;
    let s = Section::new(cfg, TEXT.into()).unwrap();
    for (wire, exceeded) in [
        ("0", true),
        ("5e-324", true),
        ("1e-6", true),
        ("1.2345678901234567e-5", true),
        ("12.499999999999998", true),
        ("1.25e1", false),
        ("12.500000000000002", false),
        ("100", false),
    ] {
        for warnings in [false, true] {
            let mut fixture = Fixture::new(warnings);
            let limit: Value = serde_json::from_str(wire).unwrap();
            fixture.task["result"]["quality"]["max_failed_char_percent"] = limit.clone();
            fixture.qa["summary"]["max_failed_char_percent"] = limit;
            assert_eq!(
                fixture.verify_for(&s).is_ok(),
                !warnings || !exceeded,
                "{wire}"
            );
        }
    }
}

// Raw loopback HTTP lets the same fixture exercise framing errors and EOF.
struct Reply {
    status: u16,
    headers: String,
    bytes: Vec<u8>,
}
impl Reply {
    fn new(status: u16, mime: &str, bytes: &[u8]) -> Self {
        Self {
            status,
            headers: format!(
                "Content-Type: {mime}\r\nContent-Length: {}\r\n",
                bytes.len()
            ),
            bytes: bytes.to_vec(),
        }
    }
    fn json(status: u16, v: &Value) -> Self {
        Self::new(
            status,
            "application/json; charset=utf-8",
            v.to_string().as_bytes(),
        )
    }
    fn with(mut self, header: &str) -> Self {
        self.headers.push_str(header);
        self.headers.push_str("\r\n");
        self
    }
}

struct Mock {
    client: Client,
    seen: Arc<Mutex<Vec<Request<Vec<u8>>>>>,
    handle: tokio::task::JoinHandle<()>,
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.handle.abort();
    }
}
impl Mock {
    async fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/mount/v1/", listener.local_addr().unwrap());
        let client = Client::new(&base, "127.0.0.1", "synthetic", None).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let capture = seen.clone();
        let handle = tokio::spawn(async move {
            let mut responses = replies.into_iter();
            loop {
                let (conn, _) = listener.accept().await.unwrap();
                let mut io = BufReader::new(conn);
                let mut lines = (&mut io).lines();
                let line = lines.next_line().await.unwrap().unwrap();
                let mut first = line.split_whitespace();
                let mut request = Request::builder()
                    .method(first.next().unwrap())
                    .uri(first.next().unwrap());
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line.is_empty() {
                        break;
                    }
                    let (key, value) = line.split_once(':').unwrap();
                    request = request.header(key, value.trim());
                }
                let n = request
                    .headers_ref()
                    .unwrap()
                    .get(CONTENT_LENGTH)
                    .map_or(0, |v| v.to_str().unwrap().parse().unwrap());
                let mut body = vec![0; n];
                io.read_exact(&mut body).await.unwrap();
                capture.lock().unwrap().push(request.body(body).unwrap());
                let r = responses
                    .next()
                    .unwrap_or_else(|| Reply::new(500, "text/plain", b"unexpected"));
                let head = format!(
                    "HTTP/1.1 {} mock\r\nConnection: close\r\n{}\r\n",
                    r.status, r.headers
                );
                io.write_all(head.as_bytes()).await.unwrap();
                if io.write_all(&r.bytes).await.is_ok() {
                    let _ = io.shutdown().await;
                }
            }
        });
        Self {
            client,
            seen,
            handle,
        }
    }
    fn take(&self) -> Vec<Request<Vec<u8>>> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

#[tokio::test]
async fn multipart_recovery_poll_and_explicit_delete() {
    let mut running = queued();
    running["status"] = json!("running");
    running["phase"] = json!("repairing");
    running["progress"]["percent"] = json!(82);
    let mock = Mock::new(vec![
        Reply::json(202, &queued()),
        Reply::json(200, &queued()),
        Reply::json(200, &running).with("Retry-After: 17"),
        Reply::new(204, "text/plain", b""),
    ])
    .await;
    let s = section();
    let wav = wav(16000, 48000);
    let key = Expected {
        request_sha256: None,
        ..expected()
    };
    let first = mock.client.submit(key, &s, &wav).await.unwrap();
    assert!(first.newly_accepted && matches!(first.state(), State::Queued));
    assert_eq!(first.retry_after, Duration::from_secs(3));
    assert_eq!(first.request_sha256(), HASH);
    let duplicate = mock.client.submit(expected(), &s, &wav).await.unwrap();
    assert!(!duplicate.newly_accepted);
    let poll = mock.client.query(expected(), &s).await.unwrap();
    assert_eq!(poll.phase, Phase::Repairing);
    assert_eq!(poll.progress().percent, 82);
    assert_eq!(poll.retry_after, Duration::from_secs(17));
    mock.client.delete(key.id).await.unwrap();
    let requests = mock.take();
    assert_eq!(requests.len(), 4);
    for (i, req) in requests.into_iter().enumerate() {
        let h = req.headers();
        assert!(h[AUTHORIZATION] == "Bearer synthetic" && !h.contains_key("x-tsf-replay"));
        assert_eq!(h[ACCEPT_ENCODING], "identity");
        if i >= 2 {
            assert_eq!(req.method(), if i == 2 { "GET" } else { "DELETE" });
            assert_eq!(req.uri().path(), format!("/mount/v1/tasks/{ID}"));
            assert!(!h.contains_key("idempotency-key"));
            continue;
        }
        assert_eq!(req.method(), "POST");
        assert_eq!(req.uri().path(), "/mount/v1/tasks");
        assert_eq!(h["idempotency-key"], ID);
        assert!(!h.contains_key(TRANSFER_ENCODING));
        assert_eq!(h[CONTENT_LENGTH], req.body().len().to_string());
        let mut form = Multipart::from_request(req.map(Body::from), &())
            .await
            .unwrap();
        for (name, filename, bytes) in [
            (
                "config",
                "config.json",
                serde_json::to_vec(&config()).unwrap(),
            ),
            (
                "text",
                "section.txt",
                format!("\u{feff}{TEXT}").into_bytes(),
            ),
            ("reference", "voice.wav", wav.clone()),
        ] {
            let part = form.next_field().await.unwrap().unwrap();
            assert_eq!(part.name(), Some(name));
            assert_eq!(part.file_name(), Some(filename));
            assert!(part.bytes().await.unwrap() == bytes);
        }
        assert!(form.next_field().await.unwrap().is_none());
    }
}

#[tokio::test]
async fn transport_rejects_redirect_replay_and_wrong_association() {
    for url in [
        "http://x.invalid",
        "http://x.invalid.evil",
        "file:///root",
        "https://u@x.invalid",
        "https://x.invalid/?q=1",
        "https://x.invalid/#fragment",
    ] {
        assert!(Client::new(url, "other.invalid", "synthetic", None).is_err());
    }
    assert_eq!(
        Client::new("https://x.invalid/v1/v1/", "", "synthetic", None)
            .unwrap()
            .base,
        "https://x.invalid/v1"
    );
    let s = section();
    for status in [
        301, 307, 400, 401, 403, 404, 409, 410, 413, 422, 429, 503, 507,
    ] {
        let mock = Mock::new(vec![Reply::new(status, "text/plain", b"untrusted")
            .with("Location: /elsewhere\r\nRetry-After: 5")])
        .await;
        let error = mock.client.query(expected(), &s).await.err().unwrap();
        assert_eq!(
            error,
            Error::Http {
                status,
                problem: None,
                retry_after: Duration::from_secs(5)
            }
        );
        assert_eq!(mock.take().len(), 1);
    }
    for (status, code, kind) in [
        (
            422,
            "invalid_section_or_reference",
            Some(Problem::InvalidSection),
        ),
        (409, "id_conflict", Some(Problem::IdConflict)),
        (409, "retry_unavailable", Some(Problem::RetryUnavailable)),
        (503, "model_not_installed", Some(Problem::ModelNotInstalled)),
        (503, "resource_damaged", Some(Problem::ResourceDamaged)),
        (503, "untrusted", None),
    ] {
        let mock = Mock::new(vec![Reply::json(status, &json!({"code":code}))]).await;
        let err = mock
            .client
            .submit(expected(), &s, &wav(16000, 48000))
            .await
            .err()
            .unwrap();
        assert_eq!(
            err,
            Error::Http {
                status,
                problem: kind,
                retry_after: Duration::from_secs(3)
            }
        );
    }
    for reply in [
        Reply::json(200, &queued()).with("X-TSF-Replay: 0"),
        Reply::json(202, &queued()),
        Reply::json(200, &queued()).with("X-TaleShelf-Speech-Factory: 0.5"),
    ] {
        let mock = Mock::new(vec![reply]).await;
        assert!(matches!(
            mock.client.query(expected(), &s).await,
            Err(Error::Protocol)
        ));
    }
    let mock = Mock::new(vec![Reply::json(200, &queued())]).await;
    let changed = "b".repeat(64);
    let other = Expected {
        request_sha256: Some(&changed),
        ..expected()
    };
    assert!(matches!(
        mock.client.query(other, &s).await,
        Err(Error::Protocol)
    ));
}

fn audio() -> Reply {
    Reply::new(200, "audio/mpeg", AUDIO)
}

#[tokio::test]
async fn stages_clean_and_warning_sections_and_seeds_utf16() {
    for warnings in [true, false] {
        let f = Fixture::new(warnings);
        let mock = Mock::new(vec![
            Reply::json(200, &f.task),
            audio(),
            Reply::json(200, &f.tl),
            Reply::json(200, &f.qa),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let s = section();
        let task = mock.client.query(expected(), &s).await.unwrap();
        for wrong in [
            Expected {
                id: uuid4(RID).unwrap(),
                ..expected()
            },
            Expected {
                request_sha256: None,
                ..expected()
            },
        ] {
            assert!(mock
                .client
                .receive(wrong, &s, &task, dir.path())
                .await
                .is_err());
        }
        let files = mock
            .client
            .receive(expected(), &s, &task, dir.path())
            .await
            .unwrap();
        assert_eq!(files.summary.failed_segments, u64::from(warnings));
        assert_eq!(
            files.verdict,
            if warnings {
                "passed_with_warnings"
            } else {
                "passed"
            }
        );
        if warnings {
            let warning = &files.warnings[0];
            assert_eq!(warning.chunk, 0);
            assert_eq!((warning.start_char, warning.end_char), (0, 4));
            assert_eq!((warning.start_utf16, warning.end_utf16), (0, 5));
            assert_eq!((warning.start_ms, warning.end_ms), (0, 500));
            assert_eq!(warning.chars, 1);
            assert_eq!(warning.reasons, vec!["pace"]);
            assert_eq!(warning.repair_round, 1);
        } else {
            assert!(files.warnings.is_empty());
        }
        assert_eq!(files.samples, 24001);
        assert_eq!(files.duration_ms, 1000);
        assert_eq!(files.timeline_json, f.tl.to_string());
        assert_eq!(files.quality_json, f.qa.to_string());
        assert_eq!(std::fs::read(&files.audio).unwrap(), AUDIO);
        let seed = crate::audio::alignment::seed(TEXT, &files.chunk_map);
        assert_eq!(seed.chunks.len(), 3);
        assert_eq!(seed.chunks[1].range, [5, 7]);
        assert_eq!(seed.chunks[1].start, seed.chunks[1].end);
        assert_eq!(seed.chunks[2].range, [7, 14]);
        drop(files);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let req = mock.take();
        assert_eq!(req.len(), 4);
        for (req, part) in req[1..].iter().zip(["audio", "timeline", "quality"]) {
            assert_eq!(req.method(), "GET");
            assert!(req.headers()[AUTHORIZATION] == "Bearer synthetic");
            assert_eq!(req.headers()[ACCEPT_ENCODING], "identity");
            assert_eq!(
                req.uri().to_string(),
                format!("/mount/v1/resources/{RID}?part={part}")
            );
        }
    }
}

#[tokio::test]
async fn rehashed_invalid_reports_are_never_staged() {
    for timeline in [true, false] {
        let mut f = Fixture::new(false);
        if timeline {
            positional(
                &mut f.tl["chunks"][0],
                "start_char end_char start_ms end_ms",
            );
        } else {
            f.qa["details"][0]["marks"] = json!(0);
            f.qa["explicit_marks"] = json!(0);
            f.qa["details"][0]["pause_ms"] = json!(0);
            f.qa["speech_samples"] = json!(24001);
        }
        assert_eq!(
            receive_rehashed(&mut f, &section()).await,
            if timeline {
                Err(Error::Protocol)
            } else {
                Err(Error::Integrity)
            }
        );
    }
}

async fn receive_rehashed(f: &mut Fixture, s: &Section) -> Result<(), Error> {
    f.task["result"]["parts"]["timeline"] = meta(f.tl.to_string().as_bytes());
    f.task["result"]["parts"]["quality"] = meta(f.qa.to_string().as_bytes());
    let mock = Mock::new(vec![
        Reply::json(200, &f.task),
        audio(),
        Reply::json(200, &f.tl),
        Reply::json(200, &f.qa),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let task = mock.client.query(expected(), s).await.unwrap();
    let result = mock
        .client
        .receive(expected(), s, &task, dir.path())
        .await
        .map(drop);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let requests = mock.take();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|r| r.method() == "GET"));
    result
}

#[tokio::test]
async fn rehashed_final_pause_requires_an_explicit_break() {
    let mut f = Fixture::new(false);
    f.qa["details"][1]["pause_ms"] = json!(123);
    f.qa["speech_samples"] = json!(18649);
    assert_eq!(
        receive_rehashed(&mut f, &section()).await,
        Err(Error::Integrity)
    );
    let mut cfg = config();
    cfg.breaks.push(Break {
        end_char: 13,
        pause_ms: 123,
    });
    let s = Section::new(cfg, TEXT.into()).unwrap();
    receive_rehashed(&mut f, &s).await.unwrap();
}

#[tokio::test]
async fn rehashed_warning_cannot_split_an_automatic_chapter_number() {
    let mut cfg = config();
    cfg.breaks.clear();
    cfg.readings.clear();
    cfg.max_failed_char_percent = Some(50.0);
    let s = Section::new(cfg, "第120章雨".into()).unwrap();
    for end in [1, 2, 3] {
        let mut f = Fixture::new(true);
        f.tl["text_sha256"] = json!(sha(s.text.as_bytes()));
        f.qa["text_sha256"] = f.tl["text_sha256"].clone();
        f.tl["chunks"] = json!([
            {"start_char":0,"end_char":end,"start_ms":0,"end_ms":500},
            {"start_char":end,"end_char":6,"start_ms":500,"end_ms":1000}
        ]);
        f.qa["details"][0]["warning"]["end_char"] = json!(end);
        f.qa["details"][0]["warning"]["chars"] = json!(end);
        f.qa["details"][0]["marks"] = json!(0);
        f.qa["explicit_marks"] = json!(0);
        f.qa["details"][0]["pause_ms"] = json!(0);
        f.qa["speech_samples"] = json!(24001);
        f.qa["details"][1]["chunk"] = json!(1);
        f.qa["summary"] = json!({"total_chars":6,"failed_chars":end,"failed_segments":1,
            "failed_char_percent":100.0*f64::from(end)/6.0,"max_failed_char_percent":50.0});
        f.task["result"]["quality"] = f.qa["summary"].clone();
        let expected = if end == 1 {
            Ok(())
        } else {
            Err(Error::Integrity)
        };
        assert_eq!(receive_rehashed(&mut f, &s).await, expected);
    }
}

#[tokio::test]
async fn interrupted_untrusted_or_corrupt_downloads_never_delete() {
    let f = Fixture::new(true);
    let mut cut = audio();
    cut.bytes.pop();
    let mut corrupt = audio();
    corrupt.bytes[0] ^= 1;
    let mut broken_qa = Reply::json(200, &f.qa);
    broken_qa.bytes[0] ^= 1;
    for replies in [
        vec![cut],
        vec![corrupt],
        vec![Reply::new(200, "audio/mpeg", b"short")],
        vec![Reply::new(206, "audio/mpeg", AUDIO)],
        vec![Reply::new(200, "text/plain", AUDIO)],
        vec![audio().with("X-TSF-Replay: 1")],
        vec![audio().with("Content-Encoding: gzip")],
        vec![audio().with("Content-Range: bytes 0-1/2")],
        vec![audio(), Reply::json(200, &f.tl), broken_qa],
    ] {
        let count = replies.len();
        let mock = Mock::new(replies).await;
        let dir = tempfile::tempdir().unwrap();
        let task = parse(&f.task).unwrap();
        assert!(mock
            .client
            .receive(expected(), &section(), &task, dir.path())
            .await
            .is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let calls = mock.take();
        assert_eq!(calls.len(), count);
        assert!(calls.iter().all(|req| req.method() == "GET"));
    }
}

#[test]
fn malformed_extra_roots_fail_closed() {
    for pem in [
        "",
        "invalid",
        "-----BEGIN CERTIFICATE-----\n!\n-----END CERTIFICATE-----",
        "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----",
    ] {
        assert!(matches!(
            Client::new("https://x.invalid", "", "synthetic", Some(pem.as_bytes())),
            Err(Error::Configuration)
        ));
    }
}

fn linux_public_roots() -> Vec<String> {
    // Isolated Linux test roots from the build image's public CA bundle.
    let bundle = std::fs::read_to_string("/etc/ssl/certs/ca-certificates.crt").unwrap();
    let begin = "-----BEGIN CERTIFICATE-----";
    let end = "-----END CERTIFICATE-----";
    let mut roots = Vec::new();
    let mut rest = bundle.as_str();
    while let Some((head, tail)) = rest.split_once(end) {
        let start = head.rfind(begin).unwrap();
        roots.push(format!("{}{end}", &head[start..]));
        rest = tail;
    }
    assert!(roots.len() >= 3);
    roots
}

fn pem_base64(pem: &str) -> String {
    pem.lines()
        .filter(|line| !line.starts_with("-----"))
        .collect()
}

fn pem_with_body(label: &str, body: &str, width: usize) -> String {
    let wrapped = body
        .as_bytes()
        .chunks(width)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    format!("-----BEGIN {label}-----\n{wrapped}\n-----END {label}-----")
}

fn pem_from_der(der: &[u8]) -> String {
    pem_with_body("CERTIFICATE", &STANDARD.encode(der), 64)
}

fn rewrap(pem: &str) -> String {
    pem_with_body("CERTIFICATE", &pem_base64(pem), 48)
}

fn corrupt_root(pem: &str) -> String {
    let mut der = STANDARD.decode(pem_base64(pem)).unwrap();
    der[0] ^= 0xff;
    pem_from_der(&der)
}

fn truncate_root(pem: &str) -> String {
    let body = pem_base64(pem);
    let len = (body.len() / 2) / 4 * 4;
    pem_with_body("CERTIFICATE", &body[..len], 64)
}

fn without_end(pem: &str) -> String {
    pem.strip_suffix("-----END CERTIFICATE-----")
        .unwrap()
        .to_string()
}

#[test]
fn extra_root_requires_one_complete_certificate() {
    // Use the first public root in the Linux build image's CA bundle.
    let pem = linux_public_roots().remove(0);
    let end = "-----END CERTIFICATE-----";
    let client = |s: &str| Client::new("https://x.invalid", "", "synthetic", Some(s.as_bytes()));
    for valid in [
        pem.clone(),
        format!("{pem}\n"),
        format!("{pem}\n").replace('\n', "\r\n"),
    ] {
        assert!(client(&valid).is_ok());
    }
    for invalid in [
        format!("junk\n{pem}"),
        format!("{pem}\njunk"),
        format!("{pem}junk\n{end}"),
        format!("{pem}\n{end}"),
        format!("{pem}\n{pem}\n"),
        pem.replacen('\n', "", 1),
        pem.replace(&format!("\n{end}"), end),
    ] {
        assert!(matches!(client(&invalid), Err(Error::Configuration)));
    }
}

#[test]
fn extra_roots_accept_one_or_two_distinct_certificates() {
    let roots = linux_public_roots();
    let (first, second) = (&roots[0], &roots[1]);
    let client = |s: &str| Client::new("https://x.invalid", "", "synthetic", Some(s.as_bytes()));
    for valid in [
        first.clone(),
        format!("{first}\n"),
        first.replace('\n', "\r\n"),
        format!("{first}\n").replace('\n', "\r\n"),
        format!("{first}\n{second}"),
        format!("{second}\n{first}"),
        format!("{first}\n{second}\n"),
        format!("{second}\n{first}\n"),
        format!("{first}\n\n{second}"),
        format!("{first}\n\n\n{second}\n"),
        format!("{first}\n \t \n{second}\n"),
        format!("{first}\n{second}\n").replace('\n', "\r\n"),
        format!("{first}\n\n{second}\n").replace('\n', "\r\n"),
    ] {
        assert!(client(&valid).is_ok());
    }
}

#[test]
fn extra_roots_reject_malformed_or_ambiguous_bundles() {
    let roots = linux_public_roots();
    let (first, second, third) = (&roots[0], &roots[1], &roots[2]);
    let client = |s: &str| Client::new("https://x.invalid", "", "synthetic", Some(s.as_bytes()));
    let empty = "-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----".to_string();
    let empty_with_blank = "-----BEGIN CERTIFICATE-----\n\n-----END CERTIFICATE-----".to_string();
    for (case, invalid) in [
        ("duplicate", format!("{first}\n{first}")),
        ("duplicate trailing newline", format!("{first}\n{first}\n")),
        (
            "duplicate der different wrapping",
            format!("{first}\n{}\n", rewrap(first)),
        ),
        ("duplicate second", format!("{second}\n{first}\n{second}\n")),
        ("three blocks", format!("{first}\n{second}\n{third}")),
        (
            "non certificate first label",
            format!(
                "{}\n{second}",
                pem_with_body("X509 CERTIFICATE", &pem_base64(first), 64)
            ),
        ),
        (
            "non certificate second label",
            format!(
                "{first}\n{}",
                pem_with_body("CERTIFICATE REQUEST", &pem_base64(second), 64)
            ),
        ),
        ("empty block", empty.clone()),
        ("empty block with blank", empty_with_blank),
        ("empty second block", format!("{first}\n{empty}")),
        ("empty first block", format!("{empty}\n{second}")),
        (
            "bad base64 second",
            format!("{first}\n{}", pem_with_body("CERTIFICATE", "!!!!", 64)),
        ),
        (
            "bad base64 first",
            format!("{}\n{second}", pem_with_body("CERTIFICATE", "AA=A", 64)),
        ),
        (
            "corrupt first certificate",
            format!("{}\n{second}", corrupt_root(first)),
        ),
        (
            "corrupt second certificate",
            format!("{first}\n{}", corrupt_root(second)),
        ),
        (
            "truncated first certificate",
            format!("{}\n{second}", truncate_root(first)),
        ),
        (
            "truncated second certificate",
            format!("{first}\n{}", truncate_root(second)),
        ),
        (
            "missing end first",
            format!("{}\n{second}", without_end(first)),
        ),
        (
            "missing end second",
            format!("{first}\n{}", without_end(second)),
        ),
        ("leading garbage", format!("junk\n{first}\n{second}")),
        ("garbage between blocks", format!("{first}\njunk\n{second}")),
        ("trailing garbage", format!("{first}\n{second}\njunk")),
        (
            "consecutive end",
            format!("{first}\n{second}\n-----END CERTIFICATE-----"),
        ),
        ("trailing blank line", format!("{first}\n{second}\n\n")),
        ("leading blank line", format!("\n{first}\n{second}")),
    ] {
        assert!(
            matches!(client(&invalid), Err(Error::Configuration)),
            "{case} should be rejected"
        );
    }
}

#[test]
fn single_batch_restored_recording_covers_replaced_children() {
    let mut f = Fixture::new(false);
    let mut cfg = config();
    cfg.max_failed_char_percent = None;
    let s = Section::new(cfg, TEXT.into()).unwrap();
    let q = &mut f.qa;
    q.as_object_mut().unwrap().remove("units");
    q["earlier_rounds"] = json!([{"segments":2,"attempts":3,"approved":1}]);
    q["reused"] = json!(0);
    q["attempts"] = json!(5);
    q["retakes"] = json!(3);
    q["verdict"] = json!("passed_with_warnings");
    q["details"][1]["from_prior"] = json!(false);
    q["details"][1]["warning"] = json!({"start_char":6,"end_char":13,"start_ms":500,"end_ms":1000,
        "repair_round":0,"chars":7,"reasons":["signal"],"restored":{"segments":2,"reused":1}});
    q["summary"] = json!({"total_chars":8,"failed_chars":7,"failed_segments":1,"failed_char_percent":87.5,"max_failed_char_percent":87.5});
    f.task["result"]["quality"] = q["summary"].clone();
    f.task["progress"]["attempts"] = json!(5);
    f.task["progress"]["approved"] = json!(1);
    let task = Task::parse(
        f.task.to_string().as_bytes(),
        expected(),
        &s,
        Duration::ZERO,
        false,
    )
    .unwrap();
    let State::Succeeded(success) = task.state() else {
        panic!()
    };
    let verify = |q: &Value| {
        reports::verify(
            &s,
            &task,
            &success.manifest,
            &f.tl.to_string(),
            &q.to_string(),
        )
    };
    assert!(verify(q).is_ok());
    q["details"][1]["warning"]["restored"]["reused"] = json!(0);
    assert!(verify(q).is_err());
    q["details"][1]["warning"]["restored"]["reused"] = json!(1);
    let mut cfg = config();
    cfg.max_failed_char_percent = None;
    cfg.readings.push(Reading {
        start_char: 6,
        end_char: 13,
        spoken: "霁雨风云夜星月".into(),
        phonetic: None,
    });
    let indivisible = Section::new(cfg, TEXT.into()).unwrap();
    assert!(matches!(f.verify_for(&indivisible), Err(Error::Integrity)));
}

#[tokio::test]
async fn success_above_receive_limits_never_starts_a_download() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Mock::new(Vec::new()).await;
    for (part, limit) in [
        ("audio", 32u64 << 30),
        ("timeline", 32u64 << 20),
        ("quality", 64u64 << 20),
    ] {
        let mut result = Fixture::new(false).task;
        result["result"]["parts"][part]["bytes"] = json!(limit);
        let task = parse(&result).unwrap();
        let State::Succeeded(success) = task.state() else {
            panic!()
        };
        assert!(!success.exceeds_local_limit());
        result["result"]["parts"][part]["bytes"] = json!(limit + 1);
        let task = parse(&result).unwrap();
        assert!(matches!(
            mock.client
                .receive(expected(), &section(), &task, dir.path())
                .await,
            Err(Error::TooLarge)
        ));
    }
    assert!(mock.take().is_empty());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn receive_space_precheck_counts_double_audio_and_rejects_overflow() {
    use super::task::{Part, Parts};
    let part = |bytes| Part {
        bytes,
        sha256: "a".repeat(64),
    };
    let parts = Parts {
        audio: part(10),
        timeline: part(3),
        quality: part(2),
    };
    assert_eq!(parts.required_space().unwrap(), 25);
    let huge = Parts {
        audio: part((u64::MAX / 2) + 10),
        timeline: part(1),
        quality: part(1),
    };
    assert!(matches!(huge.required_space(), Err(Error::Protocol)));
    let mut over = Parts {
        audio: part(32u64 << 30),
        timeline: part(32u64 << 20),
        quality: part(64u64 << 20),
    };
    assert_eq!(
        over.required_space().unwrap(),
        2 * (32u64 << 30) + (32u64 << 20) + (64u64 << 20)
    );
    over.audio.bytes += 1;
    assert!(matches!(over.required_space(), Err(Error::TooLarge)));
}

#[tokio::test]
async fn bounds_task_json_separately_from_streamed_sections() {
    let mock = Mock::new(vec![Reply::new(
        200,
        "application/json",
        &vec![b' '; (4 << 20) + 1],
    )])
    .await;
    assert!(matches!(
        mock.client.query(expected(), &section()).await,
        Err(Error::TooLarge)
    ));

    let mut f = Fixture::new(false);
    let audio = vec![1; (16 << 20) + 1];
    let metadata = meta(&audio);
    f.tl["audio_sha256"] = metadata["sha256"].clone();
    f.qa["audio_sha256"] = metadata["sha256"].clone();
    f.task["result"]["parts"] = json!({"audio":metadata,"timeline":meta(f.tl.to_string().as_bytes()),"quality":meta(f.qa.to_string().as_bytes())});
    let mock = Mock::new(vec![
        Reply::new(200, "audio/mpeg", &audio),
        Reply::json(200, &f.tl),
        Reply::json(200, &f.qa),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let task = parse(&f.task).unwrap();
    let staged = mock
        .client
        .receive(expected(), &section(), &task, dir.path())
        .await
        .unwrap();
    assert_eq!(staged.audio.metadata().unwrap().len(), audio.len() as u64);
}

#[tokio::test]
async fn probe_requires_one_exact_version_on_missing_fresh_task() {
    let header = "X-TaleShelf-Speech-Factory: 0.6";
    let reply = |status| Reply::new(status, "text/plain", b"ignored");
    let mock = Mock::new(vec![
        reply(404).with(header),
        reply(404),
        reply(404).with("X-TaleShelf-Speech-Factory: 0.5"),
        reply(404).with(header).with(header),
        reply(404).with(header).with("X-TSF-Replay: 1"),
        reply(200).with(header),
        reply(401).with(header),
        reply(410).with(header),
        reply(302).with(header).with("Location: /redirect"),
        reply(404).with(header),
    ])
    .await;
    mock.client.probe().await.unwrap();
    for _ in 0..8 {
        assert!(mock.client.probe().await.is_err());
    }
    mock.client.probe().await.unwrap();
    let requests = mock.take();
    assert_eq!(requests.len(), 10);
    let mut ids = std::collections::HashSet::new();
    for r in requests {
        assert_eq!(r.method(), "GET");
        assert!(r.body().is_empty());
        assert!(r.headers()[AUTHORIZATION] == "Bearer synthetic");
        let id = r.uri().path().strip_prefix("/mount/v1/tasks/").unwrap();
        assert!(ids.insert(uuid4(id).unwrap()));
    }
}

#[test]
fn factory_origins_and_static_options() {
    use crate::tts::{registry, schema, ProviderKind};
    assert!(registry::adapter_with_enabled(ProviderKind::Factory, true).is_none());
    for url in [
        "https://SERVICE:443",
        "https://service/",
        "https://service/v1",
        "https://service/v1/",
    ] {
        assert_eq!(provider::origin(url, "").unwrap(), "https://service");
    }
    for url in [
        "http://service",
        "https://service/a/../v1",
        "https://service/v1/v1",
        "https://service/foo",
        "https://service?key",
        "https://@service",
        "https://user@service",
        "https://service#x",
        "https://service\\foo",
        "https://service//",
        "https://service/v1//",
        "https:///service",
        "file:///x",
    ] {
        assert!(provider::origin(url, "service.other,sub.service").is_err());
    }
    assert!(provider::origin("http://service:8080/v1", "other, SERVICE").is_ok());
    let options = provider::options();
    for value in [
        json!({"speed":0.8,"max_failed_char_percent":0}),
        json!({"speed":1.3,"max_failed_char_percent":100}),
        json!({"speed":0.888,"max_failed_char_percent":0.125}),
    ] {
        assert!(schema::validate(&options, &value).is_ok());
    }
    for value in [
        json!({"speed":0.799}),
        json!({"speed":1.31}),
        json!({"speed":"1"}),
        json!({"max_failed_char_percent":null}),
        json!({"max_failed_char_percent":-0.01}),
        json!({"max_failed_char_percent":100.01}),
        json!({"seed":1}),
    ] {
        assert!(schema::validate(&options, &value).is_err());
    }
    assert_eq!(
        Value::Object(schema::validate(&options, &json!({})).unwrap()),
        json!({"speed":1.0})
    );
}

#[tokio::test]
async fn private_read_pins_owner_grant_model_version_and_content() {
    use crate::{db, files::Files, tts::catalog};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    let files = Files::open(&dir.path().join("media")).unwrap();
    let mut c = pool.acquire().await.unwrap();
    sqlx::raw_sql("
        INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms)
            VALUES('a','a','a','a','unused','user',1,1),('b','b','b','b','unused','admin',1,1);
        INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms)
            VALUES('p','factory','source','https://example.invalid',zeroblob(32),1,100,300,1,1);
    ").execute(&mut *c).await.unwrap();
    catalog::upsert(&mut c, "p", provider::catalog())
        .await
        .unwrap();
    let models: Vec<String> = sqlx::query_scalar("SELECT id FROM tts_models ORDER BY sort_order")
        .fetch_all(&mut *c)
        .await
        .unwrap();
    let bytes = wav(44100, 3 * 44100);
    let rel = "reference_voices/a/v.wav";
    files.write_atomic(rel, &bytes).unwrap();
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,file_path,byte_size,file_sha256,duration_ms,transcript,created_at_ms,updated_at_ms) VALUES('v','a','private',?,?,?,3000,?,1,1)")
        .bind(rel).bind(bytes.len() as i64).bind(format!("{:x}",Sha256::digest(&bytes))).bind("𠀀".repeat(2000)).execute(&mut *c).await.unwrap();
    let model = &models[0];
    assert!(provider::read(&mut c, &files, "a", model, "v", 1, None)
        .await
        .is_err());
    sqlx::query("UPDATE tts_models SET clone_enabled=1,default_options_json=?")
        .bind(json!({"speed":1.2,"max_failed_char_percent":2.25}).to_string())
        .execute(&mut *c)
        .await
        .unwrap();
    for id in &models {
        let data = provider::read(&mut c, &files, "a", id, "v", 1, None)
            .await
            .unwrap();
        assert_eq!(data.speed, 1.2);
        assert_eq!(data.max_failed_char_percent, Some(2.25));
        assert!(data.wav == bytes);
        assert!(provider::read(&mut c, &files, "b", id, "v", 1, None)
            .await
            .is_err());
        assert!(provider::read(&mut c, &files, "a", id, "v", 2, None)
            .await
            .is_err());
        let selection: crate::tts::queue::Generate =
            serde_json::from_value(json!({"model_id":id,"reference_voice_id":"v"})).unwrap();
        assert!(selection.resolve(&mut c, None).await.is_err());
    }
    let saved = provider::read(&mut c, &files, "a", model, "v", 1, None)
        .await
        .unwrap()
        .binding;
    assert!(
        provider::read(&mut c, &files, "a", model, "v", 1, Some(&saved))
            .await
            .is_ok()
    );
    assert!(
        provider::read(&mut c, &files, "a", &models[1], "v", 1, Some(&saved))
            .await
            .is_err()
    );
    for change in [
        "UPDATE users SET active=0",
        "UPDATE tts_providers SET version=2",
        "UPDATE tts_providers SET enabled=0",
        "UPDATE tts_providers SET kind='voicestudio'",
        "UPDATE tts_models SET clone_enabled=0",
        "UPDATE tts_models SET present=0",
        "UPDATE reference_voices SET transcript='  '",
        "UPDATE reference_voices SET language='en'",
        "UPDATE reference_voices SET transcript='改'",
        "UPDATE reference_voices SET version=2",
        "UPDATE reference_voices SET duration_ms=30001",
        "DELETE FROM reference_voices",
    ] {
        sqlx::query("SAVEPOINT change")
            .execute(&mut *c)
            .await
            .unwrap();
        sqlx::query(change).execute(&mut *c).await.unwrap();
        assert!(
            provider::read(&mut c, &files, "a", model, "v", 1, Some(&saved))
                .await
                .is_err()
        );
        sqlx::raw_sql("ROLLBACK TO change; RELEASE change")
            .execute(&mut *c)
            .await
            .unwrap();
    }
    let mut changed = bytes;
    changed[44] ^= 2;
    std::fs::write(files.resolve(rel).unwrap(), changed).unwrap();
    assert!(provider::read(&mut c, &files, "a", model, "v", 1, None)
        .await
        .is_err());
}

#[test]
fn factory_fingerprint_distinguishes_inherited_threshold_and_python_exponents() {
    let mut c = config();
    c.retry_of = None;
    c.readings[0].phonetic = None;
    let mut hashes = std::collections::HashSet::new();
    for (limit, decimal) in [
        (None, ""),
        (Some(0.0), "0.0"),
        (Some(1.23e-5), "1.23e-05"),
        (Some(1e-10), "1e-10"),
    ] {
        c.max_failed_char_percent = limit;
        let section = Section::new(c, TEXT.into()).unwrap();
        let mut spec = serde_json::to_value(&section.config).unwrap();
        spec["text"] = json!(TEXT);
        spec["retry_of"] = Value::Null;
        spec["readings"][0]["phonetic"] = Value::Null;
        if limit.is_some() {
            spec["max_failed_char_percent"] = json!("LIMIT");
        }
        let wire = json!({"reference_file_sha256":sha(b"wav"),"spec":spec})
            .to_string()
            .replace("\"LIMIT\"", decimal);
        let hash = section.fingerprint(b"wav");
        assert_eq!(hash, sha(wire.as_bytes()));
        assert!(hashes.insert(hash));
        c = section.config;
    }
}

#[test]
fn factory_upload_counts_the_extra_bom_in_the_byte_limit() {
    // Exercise the protocol boundary directly. Library revisions have a
    // separate, smaller character cap. The source itself is exactly 16 MiB.
    let text = format!("\u{feff}{} ", "甲".repeat((input::INPUT_LIMIT - 4) / 3));
    assert_eq!(text.len(), input::INPUT_LIMIT);
    assert!(matches!(
        Section::new(config(), text),
        Err(Error::InvalidInput)
    ));
}

#[tokio::test]
async fn interrupted_json_upload_response_is_uncertain() {
    let mock = Mock::new(vec![Reply::new(202, "application/json", b"{")]).await;
    assert!(matches!(
        mock.client
            .submit(expected(), &section(), &wav(16000, 48000))
            .await,
        Err(Error::Transport)
    ));
}

#[tokio::test]
async fn streamed_task_limits_and_cleanup_identity_are_checked_through_eof() {
    let mut task = queued();
    task["phase"] = json!("failed");
    task["status"] = json!("failed");
    task["error"] = json!({"code":"audio_unavailable","issues":[{"start_char":0,"end_char":1,"reasons":["no_audio"]}]});
    let mut replies = Vec::new();
    for (key, value) in [
        ("task_id", json!(RID)),
        ("request_sha256", json!("b".repeat(64))),
    ] {
        let mut other = task.clone();
        other[key] = value;
        // Even when the identity field comes after a large prefix, a
        // mismatching task must never authorize a tombstone.
        let mut bytes = vec![b' '; (4 << 20) + 1];
        bytes.extend_from_slice(other.to_string().as_bytes());
        replies.push(Reply::new(200, "application/json", &bytes));
    }
    let duplicate = format!(r#"{{"task_id":"{ID}",{}"#, &task.to_string()[1..]);
    replies.push(Reply::new(200, "application/json", duplicate.as_bytes()));
    for reasons in [
        json!([{"no_audio":null}]),
        json!(vec!["signal"; 17]),
        json!(["x".repeat(2048)]),
    ] {
        task["error"]["issues"][0]["reasons"] = reasons;
        replies.push(Reply::json(200, &task));
    }
    let mock = Mock::new(replies).await;
    let check = || mock.client.can_delete(expected().id, HASH);
    for _ in 0..2 {
        assert!(matches!(check().await, Ok(DeleteCheck::Conflict)));
    }
    for _ in 0..3 {
        assert!(matches!(check().await, Err(Error::Protocol)));
    }
    assert!(matches!(check().await, Err(Error::TooLarge)));
    assert!(mock.take().iter().all(|r| r.method() == "GET"));
}

#[test]
fn oversized_initial_config_reports_too_large_instead_of_invalid() {
    let cfg = Config {
        revision_id: "too-large".into(),
        model: input::Model::Qwen3Tts,
        speed: 1.0,
        reference_text: "甲乙".into(),
        readings: vec![Reading {
            start_char: 0,
            end_char: 1,
            spoken: "甲".repeat(5_600_000),
            phonetic: None,
        }],
        breaks: vec![],
        max_failed_char_percent: None,
        retry_of: None,
    };
    assert!(matches!(
        Section::new(cfg, "甲".into()),
        Err(Error::TooLarge)
    ));
}

#[test]
fn failure_preview_ranges_are_sorted_and_bounded_to_eight() {
    let mut cfg = Config {
        revision_id: "preview".into(),
        model: input::Model::Qwen3Tts,
        speed: 1.0,
        reference_text: "甲乙".into(),
        readings: vec![],
        breaks: vec![],
        max_failed_char_percent: Some(50.0),
        retry_of: None,
    };
    cfg.max_failed_char_percent = Some(50.0);
    let s = Section::new(cfg, "甲".repeat(20)).unwrap();
    let order = [10usize, 0, 5, 2, 7, 3, 8, 1, 9, 4, 6];
    let issues: Vec<Value> = order
        .iter()
        .map(|i| json!({"start_char":i,"end_char":i+1,"reasons":["signal"]}))
        .collect();
    let quality = json!({
        "total_chars":20,"failed_chars":11,"failed_segments":11,
        "failed_char_percent":55.0,"max_failed_char_percent":50.0
    });
    let mut task = queued();
    task["status"] = json!("failed");
    task["phase"] = json!("failed");
    task["progress"] = json!({"percent":60,"approved":9,"total":20,"attempts":20});
    task["error"] = json!({
        "code":"quality_blocked","issues":issues,"quality":quality,"reuse_until_ms":null
    });
    let parsed = Task::parse(
        task.to_string().as_bytes(),
        expected(),
        &s,
        Duration::ZERO,
        false,
    )
    .unwrap();
    let State::Failed(failure) = parsed.state() else {
        panic!("expected failure state");
    };
    let preview: Value = serde_json::from_str(&failure.preview()).unwrap();
    assert_eq!(preview["issue_count"], 11);
    let starts: Vec<i64> = preview["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["start_char"].as_i64().unwrap())
        .collect();
    assert_eq!(starts, vec![0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn warning_utf16_offsets_advance_linearly_across_zero_duration_chunks() {
    let text = "甲\n😀乙";
    let cfg = Config {
        revision_id: "utf16".into(),
        model: input::Model::Qwen3Tts,
        speed: 1.0,
        reference_text: "甲乙".into(),
        readings: vec![],
        breaks: vec![],
        max_failed_char_percent: Some(100.0),
        retry_of: None,
    };
    let s = Section::new(cfg, text.into()).unwrap();
    let link = json!({
        "version":1,"task_id":ID,"revision_id":"utf16","request_sha256":HASH,
        "audio_sha256":sha(AUDIO),"text_sha256":sha(text.as_bytes())
    });
    let mut tl = link.clone();
    let chunks = json!([
        {"start_char":0,"end_char":1,"start_ms":0,"end_ms":500},
        {"start_char":1,"end_char":3,"start_ms":500,"end_ms":500},
        {"start_char":3,"end_char":4,"start_ms":500,"end_ms":1000}
    ]);
    tl.as_object_mut().unwrap().extend(
        json!({
            "granularity":"chunk","offset_unit":"unicode_codepoint","time_unit":"millisecond",
            "sample_rate":24000,"samples":24000,"duration_ms":1000,"chunks":chunks
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let summary = json!({
        "total_chars":2,"failed_chars":1,"failed_segments":1,
        "failed_char_percent":50.0,"max_failed_char_percent":100.0
    });
    let mut qa = link;
    qa.as_object_mut().unwrap().extend(
        json!({
            "policy":"section-zh-v4","summary":summary,
            "verdict":"passed_with_warnings","model":"qwen3-tts","speed":1.0,
            "asr":"SenseVoice","phones":"HanziFlow","scope":"post_speed_pcm",
            "segments":2,"attempts":2,"retakes":0,"earlier_rounds":[],
            "reused":0,"explicit_marks":0,"unaligned_unmarked":0,"speech_samples":24000,
            "details":[
                {"chunk":0,"attempt":1,"aligned":true,"marks":0,"homophones":0,"pause_ms":0},
                {"chunk":2,"attempt":1,"aligned":true,"marks":0,"homophones":0,"pause_ms":0,
                 "warning":{"start_char":3,"end_char":4,"start_ms":500,"end_ms":1000,
                    "reasons":["pace"],"chars":1,"repair_round":0}}
            ]
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let task = json!({
        "task_id":ID,"request_sha256":HASH,"status":"succeeded","phase":"ready",
        "progress":{"percent":100,"approved":1,"total":2,"attempts":2},
        "error":null,"resource_id":RID,
        "result":{"duration_ms":1000,"quality":summary,"parts":{
            "audio":meta(AUDIO),
            "timeline":meta(tl.to_string().as_bytes()),
            "quality":meta(qa.to_string().as_bytes())
        }}
    });
    let task = Task::parse(
        task.to_string().as_bytes(),
        expected(),
        &s,
        Duration::ZERO,
        false,
    )
    .unwrap();
    let State::Succeeded(success) = task.state() else {
        panic!("expected success");
    };
    let checked = reports::verify(
        &s,
        &task,
        &success.manifest,
        &tl.to_string(),
        &qa.to_string(),
    )
    .unwrap();
    assert_eq!(checked.warnings.len(), 1);
    assert_eq!(
        (
            checked.warnings[0].start_utf16,
            checked.warnings[0].end_utf16
        ),
        (4, 5)
    );
}

fn mixed_config(model: Model, max_failed_char_percent: Option<f64>) -> Config {
    Config {
        revision_id: "test-01.2".into(),
        model,
        speed: 1.125,
        reference_text: "甲乙".into(),
        readings: vec![],
        breaks: vec![],
        max_failed_char_percent,
        retry_of: None,
    }
}

fn is_han(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
}

fn is_latin(c: char) -> bool {
    input::counted(c) && !is_han(c)
}

fn latin_end_chars(chars: &[char], start: usize) -> usize {
    let mut j = start + 1;
    while j < chars.len() {
        let c = chars[j];
        if is_latin(c) {
            j += 1;
            continue;
        }
        let nxt = chars.get(j + 1).copied();
        let prev = chars[j - 1];
        if ".'’-_&@/‐‑‒–—―－".contains(c) && nxt.is_some_and(is_latin) {
            j += 2;
            continue;
        }
        if matches!(c, ',' | ':') && prev.is_numeric() && nxt.is_some_and(|n| n.is_numeric()) {
            j += 2;
            continue;
        }
        if matches!(c, '+' | '#') && (input::counted(prev) || matches!(prev, '+' | '#')) {
            j += 1;
            continue;
        }
        if c == '%' && prev.is_numeric() {
            j += 1;
            continue;
        }
        break;
    }
    j
}

fn mixed_counts(text: &str) -> (u64, u64) {
    let chars: Vec<char> = text.chars().collect();
    let (mut tokens, mut letters) = (0u64, 0u64);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() && i > 0 && chars[i - 1] == '第' {
            let mut run = 0;
            while i + run < chars.len() && chars[i + run].is_ascii_digit() {
                run += 1;
            }
            if run <= 4
                && chars
                    .get(i + run)
                    .is_some_and(|c| "章节回卷部篇".contains(*c))
            {
                tokens += 1;
                letters += run as u64;
                i += run;
                continue;
            }
        }
        if is_latin(c) {
            let end = latin_end_chars(&chars, i);
            tokens += 1;
            letters += chars[i..end].iter().filter(|c| input::counted(**c)).count() as u64;
            i = end;
            continue;
        } else if is_han(c) {
            tokens += 1;
            letters += u64::from(input::counted(c));
        }
        i += 1;
    }
    (tokens, letters)
}

fn diagnostic(config: Config, text: &str) -> input::Diagnostic {
    match Section::new_detailed(config, text.into()) {
        Err(input::InputError::Invalid(diagnostic)) => diagnostic,
        Err(input::InputError::TooLarge) => panic!("expected invalid input"),
        Ok(_) => panic!("expected rejected input"),
    }
}

#[test]
fn breeze_checks_natural_speech_and_reference_without_rejecting_phonetic_hints() {
    let breeze = || mixed_config(Model::BreezeTts2, None);
    assert_eq!(json!(Model::BreezeTts2), "breeze-tts-2");
    assert!(serde_json::from_str::<Model>(r#""breeze""#).is_err());
    for token in ["[S1]", "[laugh]", "<ins_bos>", "<end_of_turn>", "<A_3>"] {
        let text = format!("😀甲{token}乙");
        let d = diagnostic(breeze(), &text);
        assert_eq!((d.kind, d.start_char), ("text_reserved_marker", Some(2)));
        let mut cfg = breeze();
        cfg.reference_text = text.clone();
        let d = diagnostic(cfg, "甲");
        assert_eq!(
            (d.kind, d.start_char),
            ("reference_reserved_marker", Some(2))
        );
        for model in [Model::Qwen3Tts, Model::CosyVoice3] {
            assert!(model.transcript_error(&text).is_none());
        }
    }
    let reading = |spoken: &str| Reading {
        start_char: 1,
        end_char: 2,
        spoken: spoken.into(),
        phonetic: None,
    };
    let mut cfg = breeze();
    cfg.readings.push(reading("字<ins_bos>"));
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.reading_index),
        ("reading_spoken_reserved", Some(0))
    );
    let mut cfg = breeze();
    cfg.readings.push(reading("ins_bos"));
    let d = diagnostic(cfg, "<甲>");
    assert_eq!((d.start_char, d.end_char), (Some(0), Some(3)));
    let mut cfg = breeze();
    cfg.readings.push(Reading {
        end_char: 10,
        phonetic: Some("[z][ì]".into()),
        ..reading("字")
    });
    assert!(Section::new(cfg, "甲<ins_bos>乙".into()).is_ok());
    assert!(Section::new(breeze(), "甲<中文>乙 <A-B> <café> < 2 >".into()).is_ok());
    let mut cfg = breeze();
    cfg.breaks.push(Break {
        end_char: 2,
        pause_ms: 100,
    });
    assert!(Section::new(cfg, "甲<bos>乙".into()).is_ok());
}

#[test]
fn unannotated_mixed_text_keeps_original_and_counts_ascii_alnum() {
    let text = super::testdata::long_mixed();
    assert_eq!(text.chars().count(), super::testdata::LONG_CHARS);
    assert_eq!(
        super::testdata::line_of(&text, super::testdata::KID_START),
        super::testdata::KID_LINE
    );
    assert_eq!(
        text.chars()
            .skip(super::testdata::KID_START)
            .take(3)
            .collect::<String>(),
        "kid"
    );
    for model in [Model::Qwen3Tts, Model::CosyVoice3, Model::BreezeTts2] {
        let section = Section::new(mixed_config(model, None), text.clone()).unwrap();
        assert_eq!(section.text(), text);
        assert_eq!(section.source_chars(), 4731);
        assert_eq!(section.config.revision_id, "test-01.2");
        assert!(section.config.readings.is_empty());
        assert!(section.config.breaks.is_empty());
        let chars: Vec<char> = text.chars().collect();
        let mut source = section.source();
        let (mut tokens, mut letters) = (0u64, 0u64);
        for (start, end) in super::testdata::long_lines(&text) {
            assert_eq!(source.end, start);
            let span = source.take_until(end).unwrap();
            assert_eq!(source.end, end);
            let (expected_tokens, expected_letters) =
                mixed_counts(&chars[start..end].iter().collect::<String>());
            assert_eq!(
                (span.tokens, span.letters, span.symbols),
                (expected_tokens, expected_letters, 0)
            );
            tokens += span.tokens;
            letters += span.letters;
        }
        assert_eq!(source.end, section.chars);
        assert_eq!(
            letters as usize,
            text.chars().filter(|c| input::counted(*c)).count()
        );
        assert_eq!(tokens, mixed_counts(&text).0);
    }
}

#[test]
fn ascii_digits_words_and_ordinals_have_predictable_tokens() {
    for (text, tokens, letters) in [
        ("kid", 1, 3),
        ("2026 6:05", 2, 7),
        ("A.I. USB Qwen3-TTS", 3, 13),
        ("第12章", 3, 4),
        ("第12345章", 3, 7),
        ("chapters: 2026 年 6 月 5 日 6:05", 8, 20),
        ("café ＡＢ１２", 2, 8),
        ("state-of-the-art well—known", 2, 22),
        (
            "3.14 7.3kg 1,000 6:05 50% C++ C# A/B R&D don't e-mail user@example.com",
            12,
            45,
        ),
    ] {
        let section = Section::new(mixed_config(Model::Qwen3Tts, None), text.into()).unwrap();
        let span = section.source().take_until(section.chars).unwrap();
        assert_eq!((span.tokens, span.letters), (tokens, letters), "{text}");
    }
    // Existing manual Han readings still override a mixed range as one token.
    let mut cfg = mixed_config(Model::Qwen3Tts, None);
    cfg.readings = vec![Reading {
        start_char: 0,
        end_char: 3,
        spoken: "一百二十".into(),
        phonetic: None,
    }];
    let section = Section::new(cfg, "120雨".into()).unwrap();
    let span = section.source().take_until(section.chars).unwrap();
    assert_eq!((span.tokens, span.letters), (2, 4));
}

#[test]
fn imported_symbols_are_safe_for_all_models_without_changing_offsets() {
    use super::symbols::for_import;
    for (original, expected, count) in [
        ("甲[乙]丙[]", "甲【乙】丙【】", 4),
        ("😀]<|甲|><|><||>[", "😀】<｜甲｜><｜><｜｜>【", 7),
        ("甲\t乙\n丙\r丁\u{7}戊\0己", "甲\t乙\n丙\r丁 戊 己", 2),
        (
            "甲【】［］〈〉 A|B < C > D",
            "甲【】［］〈〉 A|B < C > D",
            0,
        ),
    ] {
        let (clean, changed) = for_import(original);
        assert_eq!(clean, expected);
        assert_eq!(changed, count);
        assert_eq!(clean.chars().count(), original.chars().count());
        assert_eq!(for_import(&clean).1, 0);
        for model in [Model::Qwen3Tts, Model::CosyVoice3, Model::BreezeTts2] {
            assert!(Section::new_detailed(mixed_config(model, None), clean.to_string()).is_ok());
        }
    }
    for c in '\0'..=' ' {
        let text = format!("甲{c}乙");
        let (clean, count) = for_import(&text);
        let rejected = !matches!(c, ' ' | '\t' | '\n' | '\r');
        assert_eq!(count, usize::from(rejected));
        assert_eq!(clean, if rejected { "甲 乙" } else { &text });
    }
}

#[test]
fn rejected_text_readings_and_pauses_return_safe_specific_diagnostics() {
    let base = || mixed_config(Model::Qwen3Tts, None);
    let cases = [
        ("甲乙\u{7}丙", "text_control_character", Some((2, 3))),
        ("甲乙<|丙", "text_reserved_marker", Some((2, 4))),
        ("甲乙[丙", "text_reserved_marker", Some((2, 3))),
        ("……", "text_no_speech", Some((0, 2))),
        ("  ", "text_empty", None),
    ];
    for (text, kind, range) in cases {
        let d = diagnostic(base(), text);
        assert_eq!(d.kind, kind, "{text:?}");
        assert_eq!(d.field, "text");
        assert_eq!(
            (d.start_char, d.end_char),
            match range {
                Some((a, b)) => (Some(a), Some(b)),
                None => (None, None),
            }
        );
        let json = d.json(Some("section-1"), Some("revision-1"));
        assert_eq!(json["kind"], kind);
        assert_eq!(json["section_id"], "section-1");
        assert_eq!(json["revision_id"], "revision-1");
        assert!(!json.to_string().contains("甲乙") && !json.to_string().contains('\u{7}'));
    }

    let reading = |spoken: &str, phonetic: Option<&str>| {
        let mut cfg = base();
        cfg.readings = vec![Reading {
            start_char: 0,
            end_char: 1,
            spoken: spoken.into(),
            phonetic: phonetic.map(str::to_owned),
        }];
        cfg
    };
    for (spoken, phonetic, kind) in [
        ("", None, "reading_spoken_empty"),
        ("……", None, "reading_spoken_no_speech"),
        ("甲[", None, "reading_spoken_forbidden"),
        ("甲\n", None, "reading_spoken_forbidden"),
        ("甲\u{7}", None, "reading_spoken_control"),
        ("甲<|", None, "reading_spoken_reserved"),
        ("甲", Some("[x]"), "reading_phonetic_format"),
        ("kid", Some("[k][i][d]"), "reading_phonetic_format"),
        ("甲A", Some("乙A"), "reading_phonetic_format"),
        ("甲", Some(""), "reading_phonetic_empty"),
        ("甲", Some("\u{7}"), "reading_phonetic_control"),
    ] {
        let d = diagnostic(reading(spoken, phonetic), "甲乙");
        assert_eq!(d.kind, kind, "{spoken:?} {phonetic:?}");
        assert_eq!(d.field, "readings");
        assert_eq!(d.reading_index, Some(0));
        assert_eq!((d.start_char, d.end_char), (Some(0), Some(1)));
    }
    // Manual readings may directly read ordinary English, digits or mixed text;
    // phonetic marks only replace Han characters.
    for (text, spoken, phonetic) in [
        ("kid", "kid", None),
        ("kid", "KID", Some("KID")),
        ("2026", "2026", None),
        ("甲乙", "甲A", None),
        ("甲乙", "甲A", Some("甲A")),
        ("甲乙", "孩子", Some("[h][ái][z][i]")),
        ("café", "café", None),
    ] {
        let mut cfg = base();
        cfg.readings = vec![Reading {
            start_char: 0,
            end_char: 1,
            spoken: spoken.into(),
            phonetic: phonetic.map(str::to_owned),
        }];
        assert!(
            Section::new_detailed(cfg, text.into()).is_ok(),
            "{text:?} {spoken:?} {phonetic:?}"
        );
    }
    let mut cfg = base();
    cfg.readings = vec![Reading {
        start_char: 1,
        end_char: 3,
        spoken: "乙".into(),
        phonetic: None,
    }];
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.field, d.reading_index, d.start_char, d.end_char),
        (
            "reading_out_of_range",
            "readings",
            Some(0),
            Some(1),
            Some(3)
        )
    );
    let mut cfg = base();
    cfg.readings = vec![
        Reading {
            start_char: 0,
            end_char: 2,
            spoken: "甲乙".into(),
            phonetic: None,
        },
        Reading {
            start_char: 1,
            end_char: 2,
            spoken: "乙".into(),
            phonetic: None,
        },
    ];
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.field, d.reading_index, d.start_char, d.end_char),
        ("reading_overlap", "readings", Some(1), Some(1), Some(2))
    );
    let mut cfg = base();
    cfg.readings = vec![Reading {
        start_char: 0,
        end_char: 3,
        spoken: "甲".into(),
        phonetic: None,
    }];
    let d = diagnostic(cfg, "甲\n乙");
    assert_eq!(
        (d.kind, d.reading_index, d.start_char, d.end_char),
        ("reading_multiline", Some(0), Some(0), Some(3))
    );
    let mut cfg = base();
    cfg.readings = vec![Reading {
        start_char: 1,
        end_char: 2,
        spoken: "星".into(),
        phonetic: None,
    }];
    let d = diagnostic(cfg, "甲 乙");
    assert_eq!(
        (d.kind, d.reading_index, d.start_char, d.end_char),
        ("reading_blank", Some(0), Some(1), Some(2))
    );

    let mut cfg = base();
    cfg.breaks = vec![Break {
        end_char: 0,
        pause_ms: 100,
    }];
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.field, d.start_char, d.end_char, d.break_index),
        ("break_out_of_range", "breaks", Some(0), Some(0), Some(0))
    );
    let mut cfg = base();
    cfg.breaks = vec![Break {
        end_char: 1,
        pause_ms: 3001,
    }];
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.field, d.end_char, d.break_index),
        ("break_pause_invalid", "breaks", Some(1), Some(0))
    );
    let mut cfg = base();
    cfg.breaks = vec![
        Break {
            end_char: 1,
            pause_ms: 100,
        },
        Break {
            end_char: 1,
            pause_ms: 200,
        },
    ];
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.field, d.end_char, d.break_index),
        ("break_duplicate", "breaks", Some(1), Some(1))
    );
    let mut cfg = base();
    cfg.readings = vec![Reading {
        start_char: 0,
        end_char: 2,
        spoken: "甲乙".into(),
        phonetic: None,
    }];
    cfg.breaks = vec![Break {
        end_char: 1,
        pause_ms: 100,
    }];
    let d = diagnostic(cfg, "甲乙丙");
    assert_eq!(
        (
            d.kind,
            d.field,
            d.reading_index,
            d.break_index,
            d.start_char,
            d.end_char
        ),
        (
            "break_inside_reading",
            "breaks",
            Some(0),
            Some(0),
            Some(0),
            Some(2)
        )
    );
    let mut cfg = base();
    cfg.breaks = vec![Break {
        end_char: 2,
        pause_ms: 100,
    }];
    let d = diagnostic(cfg, "第12章");
    assert_eq!(
        (d.kind, d.field, d.break_index, d.start_char, d.end_char),
        ("break_inside_ordinal", "breaks", Some(0), Some(1), Some(3))
    );
    let mut cfg = base();
    cfg.breaks = vec![Break {
        end_char: 4,
        pause_ms: 100,
    }];
    let d = diagnostic(cfg, "录入：kid");
    assert_eq!(
        (d.kind, d.field, d.break_index, d.start_char, d.end_char),
        ("break_inside_word", "breaks", Some(0), Some(3), Some(6))
    );
    let mut cfg = base();
    cfg.breaks = vec![Break {
        end_char: 3,
        pause_ms: 100,
    }];
    let d = diagnostic(cfg, "café");
    assert_eq!(
        (d.kind, d.field, d.break_index, d.start_char, d.end_char),
        ("break_inside_word", "breaks", Some(0), Some(0), Some(4))
    );
    // A reading can cut a run; breaks are allowed on its edge.
    let mut cfg = base();
    cfg.readings = vec![Reading {
        start_char: 6,
        end_char: 8,
        spoken: "欧夫".into(),
        phonetic: None,
    }];
    cfg.breaks = vec![Break {
        end_char: 8,
        pause_ms: 100,
    }];
    let s = Section::new(cfg, "state-of-the-art".into()).unwrap();
    let mut source = s.source();
    let span = source.take_until(8).unwrap();
    assert_eq!((span.tokens, span.letters), (2, 7));
    let span = source.take_until(s.chars).unwrap();
    assert_eq!((span.tokens, span.letters), (1, 6));
    let mut cfg = base();
    cfg.reference_text = "甲\u{7}".into();
    let d = diagnostic(cfg, "甲乙");
    assert_eq!(
        (d.kind, d.field, d.start_char, d.end_char),
        (
            "reference_control_character",
            "reference_text",
            Some(1),
            Some(2)
        )
    );
    let mut cfg = base();
    cfg.speed = 1.5;
    let d = diagnostic(cfg, "甲乙");
    assert_eq!((d.kind, d.field), ("config_speed_invalid", "config"));
    for (name, model, accepted, rejected) in [
        ("cosyvoice3", Model::CosyVoice3, 88, 89),
        ("qwen3-tts", Model::Qwen3Tts, 90, 91),
        ("breeze-tts-2", Model::BreezeTts2, 90, 91),
    ] {
        for (length, ok) in [(accepted, true), (rejected, false)] {
            let mut cfg = mixed_config(model, None);
            cfg.readings = vec![Reading {
                start_char: 0,
                end_char: 1,
                spoken: "甲".repeat(length),
                phonetic: None,
            }];
            let result = Section::new_detailed(cfg, "甲乙".into());
            assert_eq!(result.is_ok(), ok, "{name} {length}");
            if let Err(input::InputError::Invalid(d)) = result {
                assert_eq!(
                    (d.kind, d.field, d.reading_index),
                    ("reading_too_long", "readings", Some(0))
                );
            }
            // Unannotated continuous non-Han letters/digits have the same
            // model limit and report the exact run range.
            let mut cfg = mixed_config(model, None);
            cfg.readings.clear();
            let text = "café"
                .repeat(length)
                .chars()
                .take(length)
                .collect::<String>();
            let result = Section::new_detailed(cfg, text);
            assert_eq!(result.is_ok(), ok, "{name} run {length}");
            if let Err(input::InputError::Invalid(d)) = result {
                assert_eq!(
                    (d.kind, d.field, d.start_char, d.end_char),
                    ("reading_too_long", "text", Some(0), Some(length))
                );
            }
        }
    }
    // Reading boundaries split an overlong run into allowed pieces.
    let mut cfg = base();
    cfg.readings = vec![Reading {
        start_char: 40,
        end_char: 41,
        spoken: "甲".into(),
        phonetic: None,
    }];
    assert!(Section::new_detailed(cfg, "c".repeat(80)).is_ok());
}

fn mixed_documents(warnings: bool) -> (String, String, Section) {
    let text = "甲乙\n录入：kid，USB 2026。\n第12章 😀";
    let section = Section::new(mixed_config(Model::Qwen3Tts, Some(30.0)), text.into()).unwrap();
    let chunks = [
        (0usize, 3usize, 220u64, true),
        (3, 6, 0, true),
        (6, 9, 0, false),
        (9, 20, 220, false),
        (20, 26, 0, true),
    ];
    let total_chars = 18u64;
    let failed_chars = if warnings { 4u64 } else { 0 };
    let failed_segments = u64::from(warnings);
    let failed_char_percent = if warnings {
        (100 * failed_chars) as f64 / total_chars as f64
    } else {
        0.0
    };
    let summary = json!({
        "total_chars": total_chars,
        "failed_chars": failed_chars,
        "failed_segments": failed_segments,
        "failed_char_percent": failed_char_percent,
        "max_failed_char_percent": 30.0,
    });
    let link = json!({
        "version":1,"task_id":ID,"revision_id":"test-01.2","request_sha256":HASH,
        "audio_sha256":sha(AUDIO),"text_sha256":sha(text.as_bytes())
    });
    let mut timeline = link.clone();
    let mut tl_chunks = Vec::new();
    for (index, (start, end, _, _)) in chunks.iter().enumerate() {
        let start_ms = index as u64 * 500;
        tl_chunks.push(json!({
            "start_char":start,"end_char":end,"start_ms":start_ms,"end_ms":start_ms + 500
        }));
    }
    timeline.as_object_mut().unwrap().extend(
        json!({
            "granularity":"chunk","offset_unit":"unicode_codepoint","time_unit":"millisecond",
            "sample_rate":24000,"samples":60000,"duration_ms":2500,"chunks":tl_chunks
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let aligned_false = chunks.iter().filter(|(_, _, _, aligned)| !aligned).count() as u64;
    let mut details = Vec::new();
    for (index, (start, end, pause, aligned)) in chunks.iter().enumerate() {
        let start_ms = index as u64 * 500;
        let mut detail = json!({
            "chunk":index,"attempt":1,"aligned":aligned,"marks":0,"homophones":0,
            "particles":0,"pause_ms":pause
        });
        if warnings && index == 4 {
            detail["warning"] = json!({
                "start_char":start,"end_char":end,"start_ms":start_ms,"end_ms":start_ms + 500,
                "reasons":["pace"],"chars":4,"repair_round":0
            });
        }
        details.push(detail);
    }
    let mut quality = link;
    quality.as_object_mut().unwrap().extend(
        json!({
            "policy":"section-zh-v4","summary":summary,
            "verdict":if warnings {"passed_with_warnings"} else {"passed"},
            "model":"qwen3-tts","speed":1.125,
            "asr":"SenseVoice","phones":"HanziFlow","scope":"post_speed_pcm",
            "segments":5,"attempts":5,"retakes":0,"earlier_rounds":[],
            "reused":0,"explicit_marks":0,"unaligned_unmarked":aligned_false,
            "speech_samples":49440,"details":details
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    (timeline.to_string(), quality.to_string(), section)
}

fn mixed_task(docs: &(String, String, Section), warnings: bool) -> Value {
    let summary: Value = serde_json::from_str::<Value>(&docs.1).unwrap()["summary"].clone();
    json!({
        "task_id":ID,"request_sha256":HASH,"status":"succeeded","phase":"ready",
        "progress":{"percent":100,"approved":if warnings {4} else {5},"total":5,"attempts":5},
        "error":null,"resource_id":RID,
        "result":{"duration_ms":2500,"quality":summary,"parts":{
            "audio":meta(AUDIO),
            "timeline":meta(docs.0.as_bytes()),
            "quality":meta(docs.1.as_bytes())
        }}
    })
}

#[test]
fn mixed_success_and_warning_reports_verify_source_counts_and_utf16_coordinates() {
    for warnings in [false, true] {
        let docs = mixed_documents(warnings);
        let task = mixed_task(&docs, warnings);
        let parsed = parse_for(&task, &docs.2).unwrap();
        let State::Succeeded(success) = parsed.state() else {
            panic!("expected success");
        };
        let checked =
            reports::verify(&docs.2, &parsed, &success.manifest, &docs.0, &docs.1).unwrap();
        assert_eq!(checked.summary.total_chars, 18);
        assert_eq!(checked.summary.failed_chars, if warnings { 4 } else { 0 });
        if warnings {
            assert_eq!(checked.warnings.len(), 1);
            let warning = &checked.warnings[0];
            assert_eq!((warning.start_char, warning.end_char), (20, 26));
            assert_eq!((warning.start_utf16, warning.end_utf16), (20, 27));
            assert_eq!(warning.chars, 4);
        } else {
            assert!(checked.warnings.is_empty());
        }
    }
    // The protocol still rejects a report that undercounts the ASCII letters.
    let docs = mixed_documents(false);
    let mut task = mixed_task(&docs, false);
    task["result"]["quality"]["total_chars"] = json!(16);
    let parsed = parse_for(&task, &docs.2).unwrap();
    let State::Succeeded(success) = parsed.state() else {
        panic!("expected success");
    };
    let mut quality: Value = serde_json::from_str(&docs.1).unwrap();
    quality["summary"]["total_chars"] = json!(16);
    assert!(reports::verify(
        &docs.2,
        &parsed,
        &success.manifest,
        &docs.0,
        &quality.to_string(),
    )
    .is_err());
    // A misaligned chunk around "kid" is also rejected.
    let mut timeline: Value = serde_json::from_str(&docs.0).unwrap();
    timeline["chunks"][2]["end_char"] = json!(10);
    let parsed = parse_for(&mixed_task(&docs, false), &docs.2).unwrap();
    let State::Succeeded(success) = parsed.state() else {
        panic!("expected success");
    };
    assert!(reports::verify(
        &docs.2,
        &parsed,
        &success.manifest,
        &timeline.to_string(),
        &docs.1,
    )
    .is_err());
}

#[test]
fn non_ascii_latin_counts_and_mixed_alignment_are_verified() {
    let text = "café\n录入：kid";
    let section = Section::new(mixed_config(Model::Qwen3Tts, Some(20.0)), text.into()).unwrap();
    let link = json!({
        "version":1,"task_id":ID,"revision_id":"test-01.2","request_sha256":HASH,
        "audio_sha256":sha(AUDIO),"text_sha256":sha(text.as_bytes())
    });
    let mut timeline = link.clone();
    timeline.as_object_mut().unwrap().extend(
        json!({
            "granularity":"chunk","offset_unit":"unicode_codepoint","time_unit":"millisecond",
            "sample_rate":24000,"samples":24000,"duration_ms":1000,
            "chunks":[
                {"start_char":0,"end_char":5,"start_ms":0,"end_ms":500},
                {"start_char":5,"end_char":11,"start_ms":500,"end_ms":1000}
            ]
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let summary = json!({
        "total_chars":9,"failed_chars":0,"failed_segments":0,
        "failed_char_percent":0.0,"max_failed_char_percent":20.0
    });
    let mut quality = link;
    quality.as_object_mut().unwrap().extend(
        json!({
            "policy":"section-zh-v4","summary":summary,
            "verdict":"passed","model":"qwen3-tts","speed":1.125,
            "asr":"SenseVoice","phones":"HanziFlow","scope":"post_speed_pcm",
            "segments":2,"attempts":2,"retakes":0,"earlier_rounds":[],
            "reused":0,"explicit_marks":0,"unaligned_unmarked":2,
            "speech_samples":18720,
            "details":[
                {"chunk":0,"attempt":1,"aligned":false,"marks":0,"homophones":0,"particles":0,"pause_ms":220},
                {"chunk":1,"attempt":1,"aligned":false,"marks":0,"homophones":0,"particles":0,"pause_ms":0}
            ]
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let task = json!({
        "task_id":ID,"request_sha256":HASH,"status":"succeeded","phase":"ready",
        "progress":{"percent":100,"approved":2,"total":2,"attempts":2},
        "error":null,"resource_id":RID,
        "result":{"duration_ms":1000,"quality":summary,"parts":{
            "audio":meta(AUDIO),
            "timeline":meta(timeline.to_string().as_bytes()),
            "quality":meta(quality.to_string().as_bytes())
        }}
    });
    let parsed = parse_for(&task, &section).unwrap();
    let State::Succeeded(success) = parsed.state() else {
        panic!("expected success");
    };
    let checked = reports::verify(
        &section,
        &parsed,
        &success.manifest,
        &timeline.to_string(),
        &quality.to_string(),
    )
    .unwrap();
    assert_eq!(checked.summary.total_chars, 9);
    // A mixed chunk containing non-Han speech cannot claim HanziFlow alignment.
    let mut bad = quality.clone();
    bad["details"][0]["aligned"] = json!(true);
    assert!(reports::verify(
        &section,
        &parsed,
        &success.manifest,
        &timeline.to_string(),
        &bad.to_string(),
    )
    .is_err());
}

#[test]
fn mixed_failure_report_keeps_kid_range_and_source_count() {
    let text = "前文\n录入：kid";
    let section = Section::new(mixed_config(Model::Qwen3Tts, Some(10.0)), text.into()).unwrap();
    let mut task = queued();
    task["status"] = json!("failed");
    task["phase"] = json!("failed");
    task["progress"] = json!({"percent":50,"approved":1,"total":2,"attempts":10});
    task["error"] = json!({
        "code":"quality_blocked",
        "issues":[{"start_char":3,"end_char":9,"reasons":["transcript"]}],
        "reuse_until_ms":null,
        "quality":{
            "total_chars":7,"failed_chars":5,"failed_segments":1,
            "failed_char_percent":500.0/7.0,"max_failed_char_percent":10.0
        }
    });
    let parsed = parse_for(&task, &section).unwrap();
    let State::Failed(failure) = parsed.state() else {
        panic!("expected failed");
    };
    let preview: Value = serde_json::from_str(&failure.preview()).unwrap();
    assert_eq!(preview["issues"][0]["start_char"], 3);
    assert_eq!(preview["issues"][0]["end_char"], 9);
    assert_eq!(preview["quality"]["total_chars"], 7);
    task["error"]["quality"]["total_chars"] = json!(6);
    task["error"]["quality"]["failed_char_percent"] = json!(500.0 / 6.0);
    assert!(parse_for(&task, &section).is_err());
}
