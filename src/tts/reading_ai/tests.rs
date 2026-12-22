use super::*;
use crate::tts::planner::script;

tokio::task_local! {
    pub(crate) static RING: std::path::PathBuf;
    pub(crate) static SERVER: std::net::SocketAddr;
}

pub(crate) const SIX: &str = r#"{"readings":[{"phrase":"银行","character":"行","pinyin":"hang2"},{"phrase":"行李","character":"行","pinyin":"xing2"},{"phrase":"重新","character":"重","pinyin":"chong2"},{"phrase":"重量","character":"重","pinyin":"zhong4"},{"phrase":"长大","character":"长","pinyin":"zhang3"},{"phrase":"音乐","character":"乐","pinyin":"yue4"}]}"#;

fn sample() -> profile::Profile {
    profile::Profile {
        service: "openai".into(),
        base_url: "https://api.openai.com/v1".into(),
        repair_limit: 0,
        name: "Example".into(),
        id: "id".into(),
        model: "model-name".into(),
        version: 3,
        shared: false,
        enabled: true,
        timeout_seconds: 30,
        max_output_tokens: 900,
        has_api_key: false,
    }
}

#[test]
fn model_and_key_fields_are_bounded() {
    for m in [
        "gpt-5.4-mini",
        "ft:gpt-4.1:domain:name:abc",
        "gpt-5.4-2026-03-05",
    ] {
        assert!(profile::valid_model(m));
    }
    for m in [
        "sk-invalid",
        "a b",
        "a/b",
        "",
        "https://example.invalid",
        &"a".repeat(257),
    ] {
        assert!(!profile::valid_model(m));
    }
    for k in ["", "line\nbreak", "x y", "测试", &"a".repeat(4097)] {
        assert!(!profile::valid_key(k));
    }
}
#[test]
fn official_request_is_structured_with_no_expected_answer() {
    let p = sample();
    let basic = chat::request_body(&p, "我的银行。", false);
    assert_eq!(basic["max_completion_tokens"], 900);
    assert_eq!(basic["store"], false);
    assert!(basic.get("tools").is_none());
    let data: Value =
        serde_json::from_str(basic["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(data["text"], "我的银行。");
    assert!(data.get("targets").is_none());
    assert!(data["readings_map"]["行"]
        .as_array()
        .unwrap()
        .contains(&json!("hang2")));
    assert!(data["readings_map"].get("的").is_none());
    let body = chat::request_body(&p, hints::PROBE, true);
    assert_eq!(body["stream"], false);
    assert_eq!(body["response_format"]["type"], "json_schema");
    let format = &body["response_format"]["json_schema"];
    assert_eq!(format["strict"], true);
    assert_eq!(
        format["schema"]["properties"]["readings"]["items"]["required"],
        json!(["phrase", "character", "pinyin"])
    );
    let probe: Value =
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(probe["targets"].as_array().unwrap().len(), 6);
    assert_eq!(
        probe["targets"][0],
        json!({"phrase":"银行","character":"行"})
    );
    assert!(probe.get("expected").is_none());
}

#[test]
fn qwen_only_accepts_one_unambiguous_dictionary_polyphone_for_the_alternative() {
    use script::Pronunciation::QwenRetake;
    let text = "劝他投降，粮价下降。";
    let item = json!({"phrase":"投降","character":"降","pinyin":"xiang2"});
    let rule = hints::correction(&item, text, "", QwenRetake).unwrap();
    assert_eq!(rule, "投降 - xiang2");
    assert_eq!(
        QwenRetake.preferred(&rule),
        script::Pronunciation::QwenHomophone
    );
    assert_eq!(QwenRetake.preferred("谁知 shei2 -"), QwenRetake);
    assert_eq!(QwenRetake.preferred("银行 yin2 hang2"), QwenRetake);
    assert_eq!(
        script::Pronunciation::Cosy.preferred(&rule),
        script::Pronunciation::Cosy
    );
    assert!(script::same_target(text, &rule, "他投降 - - xiang2"));
    assert!(!script::same_target(text, &rule, "下降 - xiang2"));
    assert!(!script::same_target(text, &rule, "投降 - jiang4"));
    let rendered = script::Script::render(text, Some(QwenRetake), Some(&rule)).unwrap();
    assert_eq!(
        rendered.packet(0, text.chars().count()),
        Some("劝他投xiáng，粮价下降。")
    );
    for word in [
        "xiáng",
        "xxiang2",
        "xiang2#",
        "[x][iáng]",
        "jiang5",
        "jiang4 extra",
    ] {
        let mut bad = item.clone();
        bad["pinyin"] = json!(word);
        assert!(hints::correction(&bad, text, "", QwenRetake).is_none());
    }
    for msg in [
        "他要投降又不投降。",
        "他要投降A。",
        "他要投降\u{fe00}。",
        "粮价下降。",
    ] {
        assert!(hints::correction(&item, msg, "", QwenRetake).is_none());
    }
    let single = json!({"phrase":"门口","character":"门","pinyin":"men2"});
    assert!(hints::correction(&single, "站在门口。", "", QwenRetake).is_none());
}

#[test]
fn qwen_particle_hints_require_an_unambiguous_medial_neutral_syllable() {
    use script::Pronunciation::{QwenParticle, QwenRetake};
    for (text, phrase, letter, expected) in [
        ("她悄悄地走过草地。", "悄悄地", "地", "她悄悄的走过草地。"),
        ("窗外雨下得很大。", "下得很大", "得", "窗外雨下的很大。"),
    ] {
        let item = json!({"phrase":phrase,"character":letter,"pinyin":"de5"});
        let rule = hints::correction(&item, text, "", QwenRetake).unwrap();
        assert_eq!(QwenRetake.preferred(&rule), QwenParticle);
        let rendered = script::Script::render(text, Some(QwenParticle), Some(&rule)).unwrap();
        assert_eq!(rendered.packet(0, text.chars().count()), Some(expected));
        assert!(script::Script::render(text, Some(QwenRetake), Some(&rule)).is_none());
    }
    for (text, phrase, letter) in [
        ("地图挂在墙上。", "地图", "地"),
        ("山下那片空地。", "空地", "地"),
        ("慢慢地，天黑了。", "慢慢地", "地"),
        ("慢慢地走，慢慢地走。", "慢慢地", "地"),
        ("轻轻地A。", "轻轻地", "地"),
        ("轻轻地\u{fe00}说。", "轻轻地", "地"),
        ("这是他的书。", "他的书", "的"),
        ("说得", "说得", "得"),
    ] {
        let item = json!({"phrase":phrase,"character":letter,"pinyin":"de5"});
        assert!(
            hints::correction(&item, text, "", QwenRetake).is_none(),
            "{text}"
        );
    }
    for rule in [
        "地名 di4 -",
        "得到 de2 -",
        "走得 dei3 -",
        "唱歌 de5 -",
        "他的 - de5",
    ] {
        assert_ne!(QwenRetake.preferred(rule), QwenParticle);
        assert!(script::Script::render("原文", Some(QwenParticle), Some(rule)).is_none());
    }
}

#[test]
fn luna_limits_thinking_to_keep_room_for_annotations() {
    let mut profile = sample();
    profile.model = "gpt-6-luna".into();
    let request = chat::request_body(&profile, hints::PROBE, false);
    assert_eq!(request["reasoning_effort"], "none");
    profile.model = "gpt-5.4-mini".into();
    assert!(chat::request_body(&profile, hints::PROBE, false)
        .get("reasoning_effort")
        .is_none());
}

#[test]
fn combine_compatible_contexts_but_drop_disagreement_at_the_same_occurrence() {
    let data = json!({"readings":[
        {"phrase":"楼上空调","character":"空","pinyin":"kong1"},
        {"phrase":"空调正响","character":"调","pinyin":"tiao2"},
        {"phrase":"在银行","character":"行","pinyin":"hang2"},
        {"phrase":"银行边","character":"行","pinyin":"xing2"}
    ]})
    .to_string();
    let (h, skipped) = hints::decode(&data, "他在银行边，楼上空调正响。", "").unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].line, "楼上空调正响 - - kong1 tiao2 - -");
    assert_eq!(skipped, 2);
    assert!(
        hints::decode(&data, "他在银行边，楼上空调正响。", "空调 - -")
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn cosy_keeps_neutral_particles_in_context_without_erasing_other_readings() {
    use script::Pronunciation::Cosy;
    let text = "提着行李，别着急。";
    let light = json!({"phrase":"提着行李","character":"着","pinyin":"zhe5"});
    let voiced = json!({"phrase":"着急","character":"着","pinyin":"zhao2"});
    let answer = json!({"readings":[light, voiced,
        {"phrase":"提着行李","character":"行","pinyin":"xing2"}]});
    let (hints, skipped) = hints::decode(&answer.to_string(), text, "").unwrap();
    assert_eq!(skipped, 1);
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0].line, "提着行李 - - xing2 -");
    assert_eq!(hints[1].line, "着急 zhao2 -");
    assert!(hints::correction(&light, text, "", Cosy).is_none());
    assert_eq!(
        hints::correction(&voiced, text, "", Cosy).as_deref(),
        Some("着急 zhao2 -")
    );
    let conflict = json!({"readings":[light,
        {"phrase":"提着","character":"着","pinyin":"zhao2"}]});
    let (hints, skipped) = hints::decode(&conflict.to_string(), text, "").unwrap();
    assert!(hints.is_empty());
    assert_eq!(skipped, 2);
}

#[test]
fn risky_neutral_tokens_are_skipped_only_for_ai_cosy_rules() {
    use script::Pronunciation::Cosy;
    for (phrase, c, pinyin, tokens) in [
        ("抱着", '着', "zhe5", "[zh][e]"),
        ("跑得", '得', "de5", "[d][e]"),
        ("悄悄地", '地', "de5", "[d][e]"),
        ("门口的", '的', "de5", "[d][e]"),
        ("亮了", '了', "le5", "[l][e]"),
    ] {
        let item = json!({"phrase":phrase,"character":c,"pinyin":pinyin});
        let plan = json!({"protect":[],"break_after":[],"readings":[item]}).to_string();
        let (_, rules) = phrasing::parse(phrase, &plan, Some("")).unwrap();
        assert!(rules.is_empty());
        assert!(hints::correction(&item, phrase, "", Cosy).is_none());
        let n = phrase.chars().count();
        let line = format!("{phrase} {}{pinyin}", "- ".repeat(n - 1));
        let manual = script::Script::build(phrase, Some(&line)).unwrap();
        assert_eq!(manual.packet(n - 1, n), Some(tokens));
    }
}

#[test]
fn dictionary_to_cosy_round_trip() {
    let (items, skipped) = hints::decode(SIX, hints::PROBE, "").unwrap();
    assert_eq!(skipped, 0, "{items:?}");
    assert_eq!(items.len(), 6);
    for c in json!(hints::check(&items)).as_array().unwrap() {
        assert_eq!(c["expected"], c["actual"], "{c}");
    }
    let lines = items
        .iter()
        .map(|h| h.line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let script = script::Script::build(hints::PROBE, Some(&lines)).unwrap();
    assert_eq!(script.packet(0, 2), Some("银[h][áng]"));
    let (hints, skipped) = hints::decode(
        r#"{"readings":[{"phrase":"行长","character":"行","pinyin":"hang2"},{"phrase":"行长","character":"长","pinyin":"zhang3"},{"phrase":"行长","character":"行","pinyin":"hang2"},{"phrase":"行李","character":"行","pinyin":"xing2"}]}"#,
        "😀行长的行李，行长又看了一眼。",
        "",
    )
    .unwrap();
    assert_eq!(skipped, 1);
    assert_eq!(hints[0].line, "行长 hang2 zhang3");
    assert_eq!(hints[0].occurrences, 2);
    assert_eq!(hints[1].line, "行李 xing2 -");
}

#[test]
fn filters_bad_words_control_sequences_conflicts_and_manual_ranges() {
    let answer = json!({
      "readings": [
        {
          "phrase": "降魏",
          "character": "降",
          "pinyin": "jiang4"
        },
        {
          "phrase": "在银行",
          "character": "行",
          "pinyin": "xing2"
        },
        {
          "phrase": "银行",
          "character": "行",
          "pinyin": "hang2"
        },
        {
          "phrase": "行李",
          "character": "行",
          "pinyin": "xing2"
        },
        {
          "phrase": "行李",
          "character": "行",
          "pinyin": "hang2"
        },
        {
          "phrase": "归降",
          "character": "降",
          "pinyin": "xiang2"
        },
        {
          "phrase": "下降",
          "character": "降",
          "pinyin": "xiang2\n"
        },
        {
          "phrase": "银行",
          "character": "行",
          "pinyin": "[h][áng]"
        },
        {
          "phrase": "不存在",
          "character": "字",
          "pinyin": "zi4"
        },
        {
          "phrase": "小巷",
          "character": "行",
          "pinyin": "hang2"
        },
        {
          "phrase": "银",
          "character": "行",
          "pinyin": "hang2"
        },
        {
          "phrase": "数字",
          "character": "数",
          "pinyin": "hao3"
        },
        {
          "phrase": "看看",
          "character": "看",
          "pinyin": "kan4"
        },
        {
          "phrase": "音乐",
          "character": "乐",
          "pinyin": "yue4"
        },
        {
          "phrase": "数了数",
          "character": "数",
          "pinyin": "shu3"
        },
        {
          "phrase": "下降",
          "character": "降",
          "pinyin": "jiang4 extra"
        },
        {
          "word": "bad"
        }
      ]
    });
    let text = "他无降魏之心，守将归降。在银行的行李里看看数字和音乐\u{fe00}，在小巷数了数，下降。";
    let (h, skipped) = hints::decode(&answer.to_string(), text, "银行 - hang2").unwrap();
    assert_eq!(h.len(), 1, "{h:?}");
    assert_eq!(h[0].line, "归降 - xiang2");
    assert_eq!(skipped, answer["readings"].as_array().unwrap().len() - 1);
    for bad in [
        r#"{"readings":[],"text":"rewrite"}"#,
        r#"{"readings":null}"#,
        "[]",
        "bad",
        "{\"readings\":[]}hint",
    ] {
        assert!(hints::decode(bad, text, "").is_none(), "{bad}");
    }
    assert!(hints::decode(&json!({"readings":vec!["";97]}).to_string(), text, "").is_none());
    let fenced = format!("\x60\x60\x60json\n{SIX}\n\x60\x60\x60");
    assert_eq!(hints::decode(&fenced, hints::PROBE, "").unwrap().0.len(), 6);
}

#[test]
fn focus_cues_respect_unicode_and_reach_both_ends() {
    let cues = |text: &str| hints::focus(text, &hints::choices(text, false));
    assert_eq!(
        cues("行，行。😀银行。银行。行李。"),
        vec!["银【行】", "【行】李"]
    );
    let text = (0..96)
        .map(|i| format!("{}行。", char::from_u32(0x4e00 + i).unwrap()))
        .collect::<String>();
    let list = cues(&text);
    assert_eq!(list.len(), 32);
    assert_eq!(list[0], "一【行】");
    assert_eq!(list[31], "也【行】");
}

#[test]
fn word_capacity_is_shared_with_manual_rules() {
    let manual = (0..31)
        .map(|i| format!("{} -", char::from_u32(0x5200 + i).unwrap()))
        .collect::<Vec<_>>()
        .join("\n");
    let (h, skipped) = hints::decode(SIX, hints::PROBE, &manual).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(skipped, 5);
    assert!(script::valid(&format!("{manual}\n{}", h[0].line)));
}

#[test]
fn response_is_bounded_and_never_relays_provider_output() {
    let p = sample();
    let good = json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","tool_calls":[],"content":SIX,"reasoning_content":"sensitive"}}],"internal":"sensitive","usage":{"prompt_tokens":401,"completion_tokens":null,"total_tokens":-1}});
    let r = chat::decode(&good, &p, hints::PROBE, "", None, 654)
        .ok()
        .unwrap();
    let view = json!(r);
    assert_eq!(
        view["usage"],
        json!({"prompt_tokens":401,"completion_tokens":null,"total_tokens":null})
    );
    assert!(!view.to_string().contains("sensitive"));
    assert_eq!(view["checks"].as_array().unwrap().len(), 6);
    for (ptr, value) in [
        ("/choices/0/finish_reason", json!("length")),
        ("/choices/0/message/role", json!("system")),
        ("/choices/0/message/tool_calls", json!([{}])),
        ("/choices/0/message/content", json!(["wrong"])),
        ("/choices/0/message/content", json!("bad")),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(ptr).unwrap() = value;
        assert!(chat::decode(&bad, &p, hints::PROBE, "", None, 0).is_err());
    }
}

#[test]
fn concurrent_calls_from_the_same_user_are_not_duplicated() {
    let slot = Slot::take("slot-user".into()).ok().unwrap();
    assert!(Slot::take("slot-user".into()).is_err());
    drop(slot);
    assert!(Slot::take("slot-user".into()).is_ok());
}

#[test]
fn compatible_chat_keeps_the_schema_instructions_without_vendor_options_or_credentials() {
    let mut profile = sample();
    profile.model = "gpt-6-luna".into();
    let original = chat::request_body(&profile, "银行开门。", false);
    assert_eq!(chat::compatible(original.clone(), "openai"), original);
    for service in ["deepseek", "local"] {
        let out = chat::compatible(original.clone(), service);
        for k in [
            "store",
            "reasoning_effort",
            "max_completion_tokens",
            "api_key",
        ] {
            assert!(out.get(k).is_none());
        }
        assert_eq!(out["messages"][1], original["messages"][1]);
        let system = out["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("JSON Schema") && system.contains("readings"));
        assert_eq!(out["max_tokens"], 900);
        if service == "deepseek" {
            assert_eq!(out["response_format"], json!({"type":"json_object"}));
        } else {
            assert!(out.get("response_format").is_none());
        }
    }
    for (vendor, base) in [
        ("openai", "https://api.openai.com/v1"),
        ("deepseek", "https://api.deepseek.com"),
    ] {
        assert_eq!(profile::service_base(vendor, None).unwrap(), base);
        assert!(profile::service_base(vendor, Some("https://example.invalid/v1")).is_err());
    }
}

#[test]
fn window_hints_combine_complementary_readings_of_repeated_phrases() {
    let text = "王行长，行长。";
    let mut lines = ["行长 hang2 -", "行长 - zhang3"].map(str::to_owned);
    for _ in 0..2 {
        assert_eq!(
            hints::merge_windows(text, "", &lines).unwrap(),
            ["行长 hang2 zhang3"]
        );
        assert!(hints::merge_windows(text, "行 xing2", &lines)
            .unwrap()
            .is_empty());
        lines.reverse();
    }
    let mut conflict = ["行长 hang2 -", "行长 xing2 zhang3", "王行长 - hang2 -"].map(str::to_owned);
    for _ in 0..2 {
        assert!(hints::merge_windows(text, "", &conflict)
            .unwrap()
            .is_empty());
        conflict.reverse();
    }
    assert!(hints::merge_windows(text, "", &["行长 hang2 -\n王行长 - - -".into()]).is_none());
}

#[test]
fn window_hints_reconcile_repeats_conflicts_and_manual_priority_globally() {
    let words = "他在银行边，听音乐。银行门口，重新出发，听音乐。";
    let lines = [
        "在银行 - - hang2",
        "银行边 - xing2 -",
        "音乐 - yue4",
        "音乐 - yue4",
        "重新 chong2 -",
    ]
    .map(str::to_owned);
    assert_eq!(
        hints::merge_windows(words, "重新 - -", &lines).unwrap(),
        ["音乐 - yue4"]
    );
    let manual = (0..31)
        .map(|i| format!("{} -", char::from_u32(0x5200 + i).unwrap()))
        .collect::<Vec<_>>()
        .join("\n");
    let merged = hints::merge_windows(words, &manual, &lines).unwrap();
    assert_eq!(merged.len(), 1);
    assert!(script::valid(&format!("{manual}\n{}", merged[0])));
    let manual = format!("春{}-", " ".repeat(2046));
    assert!(hints::merge_windows(words, &manual, &lines)
        .unwrap()
        .is_empty());
}
