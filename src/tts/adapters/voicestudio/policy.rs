//! 兼容 OpenAI 的语音接口本地请求策略。限制参考 VoiceStudio 0.6.0 的实现，
//! 当前引擎是否采纳参数仍需实际验证。
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Engine {
    Omni,
    Cosy,
    Qwen,
    Moss,
    Vox,
    Index,
    Sidecar,
    Kitten,
    Mlx,
    Other,
}
use Engine::*;

pub(crate) fn engine(key: &str) -> Engine {
    match key {
        "omnivoice" => Omni,
        "cosyvoice" => Cosy,
        "qwen3-tts" => Qwen,
        "moss-tts-nano" => Moss,
        "voxcpm2" => Vox,
        "indextts2" => Index,
        "omnivoice-subprocess" => Sidecar,
        "kittentts" => Kitten,
        "mlx-audio" => Mlx,
        _ => Other,
    }
}
pub(crate) fn native(kind: &str, key: &str) -> bool {
    kind == "voicestudio" && engine(key) == Omni
}

impl Engine {
    pub(crate) fn cloning(self) -> bool {
        matches!(self, Omni | Cosy | Qwen | Moss | Vox | Index | Sidecar)
    }
    pub(crate) fn transcript(self) -> bool {
        self == Qwen
    }
    pub(crate) fn voice_mode(self) -> &'static str {
        match self {
            Kitten => "fixed",
            Moss | Index | Qwen => "reference",
            _ => "any",
        }
    }
    fn notice(self) -> &'static str {
        match self {
            Omni => "原生版可请求语速、语言、步数和种子。留空不发送步数或种子。克隆可配逐字稿，不使用自由指令。",
            Cosy => "填写指令会切换推理分支，使用参考音但跳过逐字稿。留空可配合逐字稿克隆。语言和语速效果待验证。",
            Qwen => "Base 按 1 倍速请求。请选有准确逐字稿的参考档案，共享档案需在来源端核对。无自由指令。",
            Moss => "必须选择参考音。语言仅用于试听文本与分句，不传给引擎。历史实现忽略语速、指令、语言和种子。",
            Vox => "块首半角括注可能被当作控制语，遇到时将停止生成。指令会改变克隆模式，可能不再用逐字稿续写。语速、语言效果待验证。",
            Index => "需参考音。版本可能是 2 或 2.5，未确认。无韩语选项，日语需核对版本。语速可能换算成目标时长或被忽略，建议 1 倍。情绪提示效果待验证。",
            Sidecar => "独立子进程。语言、语速、指令及参考音转发待验证，不开放原生步数或种子。",
            Kitten => "仅英语，使用引擎固定声音。可请求语速，不支持参考档案或指令。",
            Mlx => "语言、语速、指令和声音模式取决于权重。显示的是兼容请求选项，切换权重后请重新验证。未开放个人克隆。",
            Other => "未知引擎沿用兼容请求选项，语言、语速、指令和声音模式待验证。未开放个人克隆。"
        }
    }
}

pub(crate) fn annotate(v: &mut Value, kind: &str, key: &str) {
    if kind == "voicestudio" {
        let e = engine(key);
        v["studio_policy"] = json!({"notice":e.notice(),"voice":e.voice_mode(),"language":if e==Moss{"metadata"}else{"request"},"upstream_confirmed":false});
    }
}
pub(crate) fn voice_allowed(kind: &str, key: &str, voice: &str) -> bool {
    if kind != "voicestudio" {
        return true;
    }
    match engine(key).voice_mode() {
        "fixed" => voice == "default",
        "reference" => {
            !voice.trim().is_empty()
                && !["default", "alloy"]
                    .iter()
                    .any(|v| voice.trim().eq_ignore_ascii_case(v))
        }
        _ => true,
    }
}

pub(crate) const VOX_ERROR: &str =
    "VoxCPM2 可能将分块开头的半角括注当作指令。请换用其他模型，原文未修改。";
pub(crate) fn inline_control(text: &str) -> bool {
    text.trim_start()
        .strip_prefix('(')
        .and_then(|s| s.split_once(')'))
        .is_some_and(|(prefix, _)| !prefix.contains('('))
}
pub(crate) fn unsafe_ranges(text: &str, ranges: impl IntoIterator<Item = (usize, usize)>) -> bool {
    let chars: Vec<_> = text.chars().collect();
    ranges
        .into_iter()
        .any(|(a, b)| inline_control(&chars[a..b].iter().collect::<String>()))
}

pub(crate) fn options(key: &str) -> OptionSchema {
    frozen_schema(key, false)
}
pub(crate) fn frozen_schema(key: &str, legacy: bool) -> OptionSchema {
    let model = engine(key);
    let mut choices = vec![
        ("zh", "中文"),
        ("en", "英语"),
        ("ja", "日语"),
        ("ko", "韩语"),
    ];
    if model == Qwen {
        choices.extend([
            ("de", "德语"),
            ("fr", "法语"),
            ("es", "西班牙语"),
            ("it", "意大利语"),
            ("pt", "葡萄牙语"),
            ("ru", "俄语"),
        ]);
    }
    if !legacy {
        match model {
            Kitten => choices = vec![("en", "英语")],
            Index => choices.retain(|(code, _)| *code != "ko"),
            _ => {}
        }
    }
    let default = choices[0].0;
    let choices: Vec<_> = choices
        .into_iter()
        .map(|(value, label)| json!({ "value":value,"label":label }))
        .collect();
    let mut fields = vec![];
    if legacy || !matches!(model, Moss | Qwen) {
        fields.push(json!({"key":"speed","label":"语速","type":"number","min":0.5,"max":2.0,"step":0.05,"default":1.0}));
    }
    let label = if !legacy && model == Moss {
        "试听与分句语言"
    } else {
        "生成语言"
    };
    fields.push(
        json!({"key":"language","label":label,"type":"enum","default":default,"choices":choices}),
    );
    if legacy || !matches!(model, Omni | Moss | Qwen | Kitten) {
        fields.push(json!({"key":"instructions","label":"风格说明（部分引擎支持）","type":"string","max_length":500,"default":""}));
    }
    if model == Omni {
        fields.push(json!({"key":"num_step","label":"推理步数","type":"integer","min":1,"max":128,"step":1,"default":null}));
        fields.push(json!({"key":"seed","label":"随机种子","type":"integer","min":0,"max":i32::MAX,"step":1,"default":null}));
    }
    serde_json::from_value(json!({"fields":fields})).expect("static VoiceStudio options")
}

// Only neutral defaults from the former universal schema are interchangeable
// with omission. Preserve other saved choices until an explicit migration.
pub(crate) fn stored(kind: &str, key: &str, mut raw: Value) -> Value {
    if kind == "voicestudio" {
        let e = engine(key);
        if let Some(o) = raw.as_object_mut() {
            if matches!(e, Omni | Moss | Qwen | Kitten) && o.get("instructions") == Some(&json!(""))
            {
                o.remove("instructions");
            }
            if matches!(e, Moss | Qwen)
                && o.get("speed")
                    .is_some_and(|v| crate::tts::queue::identity::same_options(v, &json!(1)))
            {
                o.remove("speed");
            }
        }
    }
    raw
}
pub(crate) fn defaults(key: &str, raw: Value) -> Value {
    let schema = options(key);
    let mut out = Map::new();
    for f in schema.fields {
        let v = raw
            .get(&f.key)
            .filter(|v| {
                !matches!(f.kind, schema::FieldType::Enum)
                    || f.choices.iter().any(|c| c.value == **v)
            })
            .unwrap_or(&f.default);
        if !v.is_null() {
            out.insert(f.key, v.clone());
        }
    }
    Value::Object(out)
}
