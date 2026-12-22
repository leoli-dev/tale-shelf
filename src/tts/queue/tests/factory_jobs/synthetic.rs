//! 供发布测试复用的语音工厂合成样例成品。
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::process::Command;

pub(super) const TEXT: &str = "甲乙丙丁";

pub(super) fn readings() -> Value {
    json!([{"start_char":0,"end_char":1,"spoken":"甲"}])
}

pub(super) fn breaks() -> Value {
    json!([{"end_char":3,"pause_ms":200}])
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// 使用与正式环境同系列的 FFmpeg 编码器生成真实的 24 kHz 单声道 MP3。
pub(super) fn mp3(samples: u64) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let pcm = dir.path().join("input.pcm");
    let mut bytes = Vec::with_capacity(samples as usize * 2);
    for i in 0..samples {
        let value = ((i as f64 * 0.08).sin() * 10_000.0) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(&pcm, bytes).unwrap();
    let out = dir.path().join("section.mp3");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin", "-v", "error", "-y", "-f", "s16le", "-ar", "24000", "-ac", "1", "-i",
        ])
        .arg(&pcm)
        .args([
            "-map_metadata",
            "-1",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "96k",
            "-write_xing",
            "1",
        ])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::read(out).unwrap()
}

pub(super) struct Documents {
    pub timeline: String,
    pub quality: String,
    pub summary: Value,
}

/// 供测试显式构造样例。`spec` 为上传时的配置快照。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_documents(
    task_id: &str,
    request_sha: &str,
    spec: &Value,
    text: &str,
    audio_sha: &str,
    warnings: bool,
) -> Documents {
    build_documents_for_samples(
        task_id,
        request_sha,
        spec,
        text,
        audio_sha,
        warnings,
        24_000,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_documents_for_samples(
    task_id: &str,
    request_sha: &str,
    spec: &Value,
    text: &str,
    audio_sha: &str,
    warnings: bool,
    samples: u64,
) -> Documents {
    let duration_ms = samples / 24;
    let revision = spec["revision_id"].as_str().unwrap();
    let model = spec["model"].as_str().unwrap();
    let speed = spec["speed"].as_f64().unwrap();
    let configured = spec.get("max_failed_char_percent").and_then(Value::as_f64);
    let max_failed = configured.unwrap_or(if warnings { 80.0 } else { 10.0 });
    let text_sha = sha(text.as_bytes());
    let timeline = json!({
        "version":1,"task_id":task_id,"revision_id":revision,
        "request_sha256":request_sha,"text_sha256":text_sha,"audio_sha256":audio_sha,
        "granularity":"chunk","offset_unit":"unicode_codepoint","time_unit":"millisecond",
        "sample_rate":24000,"samples":samples,"duration_ms":duration_ms,
        "chunks":[
            {"start_char":0,"end_char":3,"start_ms":0,"end_ms":500},
            {"start_char":3,"end_char":4,"start_ms":500,"end_ms":duration_ms}
        ]
    });
    let failed_chars = if warnings { 3 } else { 0 };
    let failed_segments = if warnings { 1 } else { 0 };
    let failed_percent = if warnings { 75.0 } else { 0.0 };
    let has_break = spec["breaks"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    let pause = if has_break { 200i64 } else { 0 };
    let speech_samples = samples - 24 * pause as u64;
    let summary = json!({
        "total_chars":4,"failed_chars":failed_chars,
        "failed_segments":failed_segments,
        "failed_char_percent":failed_percent,
        "max_failed_char_percent":max_failed
    });
    let mut first = json!({
        "chunk":0,"attempt":1,"aligned":true,"marks":0,"alternate":false,
        "from_prior":false,"homophones":0,"particles":0,"pause_ms":pause
    });
    if warnings {
        first["warning"] = json!({
            "start_char":0,"end_char":3,"start_ms":0,"end_ms":500,
            "reasons":["pace"],"chars":3,"repair_round":0
        });
    }
    let quality = json!({
        "version":1,"task_id":task_id,"revision_id":revision,
        "request_sha256":request_sha,"text_sha256":text_sha,"audio_sha256":audio_sha,
        "policy":"section-zh-v4",
        "verdict":if warnings {"passed_with_warnings"} else {"passed"},
        "summary":summary,"model":model,"speed":speed,
        "asr":"SenseVoice","phones":"HanziFlow","scope":"post_speed_pcm",
        "segments":2,"attempts":2,"retakes":0,"earlier_rounds":[],
        "reused":0,"explicit_marks":0,"unaligned_unmarked":0,
        "speech_samples":speech_samples,
        "details":[
            first,
            {"chunk":1,"attempt":1,"aligned":true,"marks":0,"alternate":false,
             "from_prior":false,"homophones":0,"particles":0,"pause_ms":0}
        ]
    });
    Documents {
        timeline: timeline.to_string(),
        quality: quality.to_string(),
        summary,
    }
}

pub(super) fn ready(
    queued: Value,
    upload: &Value,
    text: &str,
    mp3: &[u8],
    warnings: bool,
) -> (Value, Documents) {
    ready_for_samples(queued, upload, text, mp3, warnings, 24_000)
}

pub(super) fn ready_for_samples(
    mut queued: Value,
    upload: &Value,
    text: &str,
    mp3: &[u8],
    warnings: bool,
    samples: u64,
) -> (Value, Documents) {
    let spec = &upload["spec"];
    let audio_sha = sha(mp3);
    let task_id = queued["task_id"].as_str().unwrap().to_owned();
    let request_sha = queued["request_sha256"].as_str().unwrap().to_owned();
    let docs = build_documents_for_samples(
        &task_id,
        &request_sha,
        spec,
        text,
        &audio_sha,
        warnings,
        samples,
    );
    let resource = uuid::Uuid::new_v4().to_string();
    let failed = if warnings { 1 } else { 0 };
    queued["status"] = json!("succeeded");
    queued["phase"] = json!("ready");
    queued["resource_id"] = json!(resource);
    queued["progress"] = json!({"percent":100,"approved":2-failed,"total":2,"attempts":2});
    queued["result"] = json!({
        "duration_ms":samples / 24,
        "quality":docs.summary,
        "parts":{
            "audio":{"bytes":mp3.len(),"sha256":audio_sha},
            "timeline":{"bytes":docs.timeline.len(),"sha256":sha(docs.timeline.as_bytes())},
            "quality":{"bytes":docs.quality.len(),"sha256":sha(docs.quality.as_bytes())}
        }
    });
    (queued, docs)
}
