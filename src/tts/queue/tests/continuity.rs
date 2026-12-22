//! 连续性反例与回归测试。约 4731 字的编号中文样本依次经过分块器、
//! `Worker::execute` 和 `VoiceStudioAdapter`（语速 0.9，默认每块 240 字）。覆盖重试、
//! 暂停和恢复，用分块频率标记核验合并后 PCM 的频率与边界，再验证 HTTP 范围读取。
mod automatic;
mod markers;
mod replay;

use super::*;
use axum::{
    extract::State,
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use std::sync::{Arc, Mutex as StdMutex};
use tokio::process::Command;

fn synthetic_long_chinese() -> String {
    let mut text = String::new();
    let mut seq = 1usize;
    let push = |text: &mut String, seq: &mut usize, body: &str| {
        text.push_str(&format!("【段{:02}】{body}", *seq));
        *seq += 1;
    };
    // Multi-paragraph sections with Chinese & ASCII quotes and closing quotes.
    for i in 0..8 {
        push(
            &mut text,
            &mut seq,
            &format!(
                "清晨的港口雾气未散，值班员在记录簿上写下第{}条巡检注记。她说：“所有灯塔编号必须按顺序核对，不能漏掉任何一格！”旁边助手回应：「明白，我们刚核完『东堤三号』的备用电源。」\n\n",
                i + 1
            ),
        );
    }
    // Long sentence > 240 chars with commas only (forces comma-level split).
    let mut comma_long = String::from("长句测试开始，");
    for i in 1..=26 {
        comma_long.push_str(&format!("第{i:02}节测试字句保持连贯不断，"));
    }
    comma_long.push_str("直到句末才落下句号。\n");
    push(&mut text, &mut seq, &comma_long);
    // Long uninterrupted span > 240 chars without any punctuation (forces hard limit split).
    let mut unpunctuated = String::new();
    for i in 1..=28 {
        unpunctuated.push_str(&format!("无标点连续序号{i:02}测试字"));
    }
    unpunctuated.push_str("。\n\n");
    push(&mut text, &mut seq, &unpunctuated);
    // Quoted dialogue with ASCII and full-width closing punctuation.
    for i in 0..10 {
        push(
            &mut text,
            &mut seq,
            &format!(
                "“第{}组试验样本进入校验阶段。”工程师抬头问道：\"请确认尾音与停顿没有错位？\"记录屏显示正常（状态码零），于是继续下一段朗读。\n",
                i + 1
            ),
        );
    }
    // Pad with numbered paragraphs to land near ~4731 chars (~22 chunks at 240 chars).
    while text.chars().count() < 4700 {
        push(
            &mut text,
            &mut seq,
            "合成测试正文继续推进，山谷间的风声掠过木桥与石阶，远处的钟声按固定节拍回响，每句话都带着清晰的序号与句号。\n\n",
        );
    }
    // Short tail (< 20 chars) after the final paragraph break.
    text.push_str("【尾声】合成收尾。");
    text
}

pub(super) async fn sine_mp3(frequency: f64, duration_s: f64) -> Vec<u8> {
    let out = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={frequency:.1}:sample_rate=24000:duration={duration_s:.3}"),
            "-ac",
            "1",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "64k",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "ffmpeg sine_mp3 failed");
    out.stdout
}

async fn decode_pcm_24k_mono(mp3: &[u8]) -> Vec<i16> {
    use tokio::io::AsyncWriteExt;
    let mut child = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "mp3",
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-ar",
            "24000",
            "-ac",
            "1",
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let bytes = mp3.to_vec();
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(&bytes).await;
        let _ = stdin.shutdown().await;
    });
    let out = child.wait_with_output().await.unwrap();
    writer.await.unwrap();
    assert!(out.status.success(), "ffmpeg decode_pcm failed");
    out.stdout
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// 在 24 kHz 采样率下用 Goertzel 算法检测单频功率。
fn goertzel_power(samples: &[i16], target_hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * target_hz / 24_000.0;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s0 = f64::from(x) + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0)
}

fn detected_chunk_index(samples: &[i16], freqs: &[f64]) -> usize {
    freqs
        .iter()
        .enumerate()
        .max_by(|(_, fa), (_, fb)| {
            goertzel_power(samples, **fa)
                .partial_cmp(&goertzel_power(samples, **fb))
                .unwrap()
        })
        .map(|(i, _)| i)
        .unwrap()
}

#[derive(Default)]
struct MockVsState {
    requests: Vec<Value>,
    succeeded_inputs: Vec<String>,
    raw_chunk_samples: Vec<usize>,
    fail_once_at_success_count: Option<usize>,
    failed_once: bool,
    pause_tx: Option<tokio::sync::oneshot::Sender<()>>,
    pause_at_success_count: Option<usize>,
    resume_rx: Option<tokio::sync::oneshot::Receiver<()>>,
}

fn ensure_test_keyring() -> crate::crypto::MasterKeyRing {
    if let Ok(existing) = std::env::var("TALESHELF_MASTER_KEYRING_PATH") {
        if let Ok(ring) = crate::crypto::MasterKeyRing::load(std::path::Path::new(&existing)) {
            return ring;
        }
    }
    let dir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    let path = dir.path().join("continuity-ring");
    std::fs::write(
        &path,
        json!({"schema_version":1,"active_version":1,"keys":{"1":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","2":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="}}).to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::env::set_var("TALESHELF_MASTER_KEYRING_PATH", &path);
    crate::crypto::MasterKeyRing::load(&path).unwrap()
}

#[tokio::test]
async fn voicestudio_long_chinese_continuity_order_boundaries_retry_pause_and_range() {
    let text = synthetic_long_chinese();
    let total_chars = text.chars().count();
    assert!(
        (4650..=4900).contains(&total_chars),
        "unexpected synthetic length: {total_chars}"
    );

    // 1. Verify chunker partition invariants at VoiceStudio default (240 chars, CountRule::Chars).
    let default_chunk_chars = tts::adapters::voicestudio::VoiceStudioAdapter
        .info()
        .default_chunk_chars as usize;
    assert_eq!(default_chunk_chars, 240);
    let spans = tts::chunker::chunk(&text, default_chunk_chars, &tts::CountRule::Chars).unwrap();
    assert!(
        spans.len() >= 20,
        "expected >=20 chunks for ~4731 chars, got {}",
        spans.len()
    );
    let chars: Vec<char> = text.chars().collect();
    let mut cursor = 0usize;
    let mut rebuilt = String::new();
    let mut expected_trimmed = Vec::new();
    for &(a, b) in &spans {
        assert_eq!(a, cursor, "gap or overlap in chunk spans");
        assert!(b > a, "empty chunk span");
        let slice: String = chars[a..b].iter().collect();
        assert!(
            tts::chunker::count(&slice, &tts::CountRule::Chars) <= default_chunk_chars,
            "chunk exceeds 240 chars"
        );
        rebuilt.push_str(&slice);
        if !slice.trim().is_empty() {
            expected_trimmed.push(slice.trim().to_owned());
        }
        cursor = b;
    }
    assert_eq!(cursor, total_chars);
    assert_eq!(rebuilt, text, "chunker altered or dropped characters");
    assert_eq!(expected_trimmed.len(), spans.len());
    assert!(
        expected_trimmed
            .last()
            .unwrap()
            .contains("【尾声】合成收尾。"),
        "short tail missing"
    );

    // Pre-generate distinct frequency-tagged MP3s (260 Hz, 340 Hz, ..., step 80 Hz)
    // so every chunk carries a unique acoustic signature verifiable after FFmpeg merge.
    let freqs: Vec<f64> = (0..spans.len()).map(|i| 260.0 + i as f64 * 80.0).collect();
    let mut chunk_mp3s = Vec::with_capacity(spans.len());
    let mut expected_raw_samples = Vec::with_capacity(spans.len());
    for (i, &freq) in freqs.iter().enumerate() {
        // Vary chunk durations slightly (0.18s..0.28s) so boundary alignment is non-uniform too.
        let dur = 0.18 + (i % 5) as f64 * 0.025;
        let mp3 = sine_mp3(freq, dur).await;
        let pcm = decode_pcm_24k_mono(&mp3).await;
        assert_eq!(
            detected_chunk_index(&pcm[480..pcm.len().saturating_sub(480)], &freqs),
            i,
            "raw chunk {i} frequency mismatch"
        );
        expected_raw_samples.push(pcm.len());
        chunk_mp3s.push(mp3);
    }

    // 2. Stand up an isolated loopback mock VoiceStudio HTTP server.
    let (pause_tx, pause_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    let state = Arc::new(StdMutex::new(MockVsState {
        fail_once_at_success_count: Some(7),
        pause_at_success_count: Some(14),
        pause_tx: Some(pause_tx),
        resume_rx: Some(resume_rx),
        ..Default::default()
    }));
    let mp3_bank = Arc::new(chunk_mp3s);
    let raw_samples_bank = Arc::new(expected_raw_samples);
    let app = Router::new()
        .route(
            "/v1/audio/speech",
            post({
                let mp3_bank = mp3_bank.clone();
                let raw_samples_bank = raw_samples_bank.clone();
                move |State(st): State<Arc<StdMutex<MockVsState>>>, Json(body): Json<Value>| {
                    let mp3_bank = mp3_bank.clone();
                    let raw_samples_bank = raw_samples_bank.clone();
                    async move {
                        let (should_fail, hold_rx, ordinal) = {
                            let mut g = st.lock().unwrap();
                            g.requests.push(body.clone());
                            let done = g.succeeded_inputs.len();
                            if g.fail_once_at_success_count == Some(done) && !g.failed_once {
                                g.failed_once = true;
                                (true, None, done)
                            } else if g.pause_at_success_count == Some(done) {
                                g.pause_at_success_count = None;
                                if let Some(tx) = g.pause_tx.take() {
                                    let _ = tx.send(());
                                }
                                let rx = g.resume_rx.take();
                                (false, rx, done)
                            } else {
                                (false, None, done)
                            }
                        };
                        if let Some(rx) = hold_rx {
                            let _ = rx.await;
                        }
                        if should_fail {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({"error":{"message":"synthetic transient 500"}})),
                            )
                                .into_response();
                        }
                        {
                            let mut g = st.lock().unwrap();
                            g.succeeded_inputs
                                .push(body["input"].as_str().unwrap().to_owned());
                            g.raw_chunk_samples.push(raw_samples_bank[ordinal]);
                        }
                        (
                            StatusCode::OK,
                            [("content-type", "audio/mpeg")],
                            mp3_bank[ordinal].clone(),
                        )
                            .into_response()
                    }
                }
            }),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // 3. Configure a VoiceStudio provider + OmniVoice model + 0.9x speed preset in Fixture.
    let (f, section, job_id) = studio_job(&base_url, &text, "default", false, 60).await;

    // First run hits injected 500 on chunk 7 -> retry_wait.
    f.run(&job_id).await;
    assert_eq!(f.status(&job_id).await, "retry_wait");
    let chunks_done_after_fail: i64 =
        sqlx::query_scalar("SELECT chunks_done FROM tts_jobs WHERE id=?")
            .bind(&job_id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(chunks_done_after_fail, 7);

    // Advance retry timer and resume; while chunk 14 is in flight, issue pause control.
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&job_id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(job_id.as_str()));
    let w = f.w.clone();
    let jid = job_id.clone();
    let run_until_pause = tokio::spawn(async move { w.execute(&jid).await.unwrap() });
    pause_rx.await.unwrap();
    f.control(&job_id, "pause").await;
    let _ = resume_tx.send(());
    run_until_pause.await.unwrap();
    assert_eq!(f.status(&job_id).await, "paused");
    let chunks_done_after_pause: i64 =
        sqlx::query_scalar("SELECT chunks_done FROM tts_jobs WHERE id=?")
            .bind(&job_id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    assert_eq!(chunks_done_after_pause, 15);

    // Resume and complete remaining chunks through final merge + publication.
    f.control(&job_id, "resume").await;
    f.run(&job_id).await;
    assert_eq!(f.status(&job_id).await, "completed");

    // 4. Verify VoiceStudio wire requests: exact parameters, coverage, order, retry, no reuse.
    let (requests, succeeded_inputs, raw_samples) = {
        let g = state.lock().unwrap();
        (
            g.requests.clone(),
            g.succeeded_inputs.clone(),
            g.raw_chunk_samples.clone(),
        )
    };
    assert_eq!(
        requests.len(),
        spans.len() + 1,
        "expected exactly one retried request on chunk 7"
    );
    assert_eq!(requests[7]["input"], expected_trimmed[7]);
    assert_eq!(requests[8]["input"], expected_trimmed[7]);
    assert_eq!(succeeded_inputs, expected_trimmed);
    for (idx, req) in requests.iter().enumerate() {
        assert_eq!(req["model"], "omnivoice", "request {idx} model");
        assert_eq!(req["voice"], "default", "request {idx} voice");
        assert_eq!(req["response_format"], "mp3", "request {idx} format");
        assert_eq!(req["speed"], 0.9, "request {idx} speed");
        assert_eq!(req["language"], "zh", "request {idx} language");
        assert!(req.get("instructions").is_none());
    }

    // 5. Decode final merged MP3 and verify EVERY chunk's unique frequency & boundary order.
    let rendition = sqlx::query("SELECT id,file_path,byte_size,duration_ms,chunk_map_json FROM audio_renditions WHERE section_id=?")
        .bind(&section)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let file_path: String = rendition.get("file_path");
    let rendition_id: String = rendition.get("id");
    let map: Vec<Value> = serde_json::from_str(rendition.get("chunk_map_json")).unwrap();
    assert_eq!(map.len(), spans.len());
    let merged_bytes = std::fs::read(f.w.files.resolve(&file_path).unwrap()).unwrap();
    assert_eq!(
        merged_bytes.len() as i64,
        rendition.get::<i64, _>("byte_size")
    );
    let merged_pcm = decode_pcm_24k_mono(&merged_bytes).await;
    let sum_raw_samples: usize = raw_samples.iter().sum();
    // Single MP3 re-encode adds at most one MP3 frame (~1152 samples / 48 ms) of codec padding.
    assert!(
        (merged_pcm.len() as isize - sum_raw_samples as isize).abs() <= 2400,
        "merged sample count {} diverged from raw sum {}",
        merged_pcm.len(),
        sum_raw_samples
    );

    let mut sample_cursor = 0usize;
    let mut char_cursor = 0i64;
    let mut ms_cursor = 0i64;
    for (i, entry) in map.iter().enumerate() {
        let start_char = entry["start_char"].as_i64().unwrap();
        let end_char = entry["end_char"].as_i64().unwrap();
        let start_ms = entry["start_ms"].as_i64().unwrap();
        let end_ms = entry["end_ms"].as_i64().unwrap();
        assert_eq!(start_char, char_cursor);
        assert_eq!(end_char, spans[i].1 as i64);
        assert_eq!(start_ms, ms_cursor);
        assert!(end_ms > start_ms);
        char_cursor = end_char;
        ms_cursor = end_ms;

        let chunk_len = raw_samples[i];
        // Sample the interior of chunk i (trimming 30ms = 720 samples from each edge
        // to stay well clear of MP3 filterbank transition).
        let win_start = (sample_cursor + 720).min(merged_pcm.len());
        let win_end = (sample_cursor + chunk_len.saturating_sub(720)).min(merged_pcm.len());
        assert!(win_end > win_start + 1000, "window too short for chunk {i}");
        let detected = detected_chunk_index(&merged_pcm[win_start..win_end], &freqs);
        assert_eq!(
            detected, i,
            "chunk {i} boundary mismatch in merged MP3: expected freq {} Hz (chunk {i}), detected chunk {detected} ({} Hz)",
            freqs[i], freqs[detected]
        );
        sample_cursor += chunk_len;
    }
    assert_eq!(char_cursor, total_chars as i64);

    // 6. Verify HTTP Range serving across boundaries returns exact byte slices.
    let size = merged_bytes.len();
    for (start, end) in [
        (0usize, 1023usize),
        (size / 3, size / 3 + 4095),
        (size - 2048, size - 1),
    ] {
        let file = tokio::fs::File::open(f.w.files.resolve(&file_path).unwrap())
            .await
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::RANGE,
            format!("bytes={start}-{end}").parse().unwrap(),
        );
        headers.insert(
            axum::http::header::IF_RANGE,
            format!("\"{rendition_id}\"").parse().unwrap(),
        );
        let resp: Response = crate::audio::serve::opened(file, &rendition_id, headers, Method::GET)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers()[axum::http::header::CONTENT_RANGE],
            format!("bytes {start}-{end}/{size}")
        );
        let body = axum::body::to_bytes(resp.into_body(), size).await.unwrap();
        assert_eq!(&body[..], &merged_bytes[start..=end]);
    }

    server.abort();
}

async fn studio_job(
    base_url: &str,
    text: &str,
    voice: &str,
    reference: bool,
    timeout_s: i64,
) -> (Fixture, String, String) {
    studio_model_job(base_url, text, voice, reference, timeout_s, "omnivoice").await
}

pub(super) async fn studio_model_job(
    base_url: &str,
    text: &str,
    voice: &str,
    reference: bool,
    timeout_s: i64,
    model: &str,
) -> (Fixture, String, String) {
    let ring = ensure_test_keyring();
    let f = Fixture::new().await;
    let vs_provider = uuid::Uuid::new_v4().to_string();
    let envelope = tts::secrets::encrypt(
        &ring,
        uuid::Uuid::parse_str(&vs_provider).unwrap(),
        "voicestudio",
        "synthetic-vs-secret",
    )
    .unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,settings_json,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'voicestudio','合成VS',?,?,'{}',1,240,?,1,1)")
        .bind(&vs_provider)
        .bind(base_url)
        .bind(&envelope)
        .bind(timeout_s)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let omni_id = uuid::Uuid::new_v4().to_string();
    let schema = tts::adapters::voicestudio::options(model);
    let caps = tts::Capabilities {
        max_input_chars: 4000,
        count_rule: tts::CountRule::Chars,
        timestamps: tts::TimestampKind::None,
        languages: vec!["zh".into(), "en".into(), "ja".into(), "ko".into()],
    };
    sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,enabled,capabilities_json,option_schema_json,default_options_json,default_voice_key,created_at_ms,updated_at_ms) VALUES(?,?,?,'OmniVoice',1,?,?,?,'default',1,1)")
        .bind(&omni_id)
        .bind(&vs_provider).bind(model)
        .bind(serde_json::to_string(&caps).unwrap())
        .bind(serde_json::to_string(&schema).unwrap())
        .bind(r#"{"speed":1.0,"language":"zh","instructions":""}"#)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,present,updated_at_ms) VALUES(? ,?,'',?,'引擎默认声音','builtin',1,1)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&vs_provider)
        .bind(voice)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let preset_id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) VALUES(?,? ,?,?,?,'Omni 0.9',1,1,1)")
        .bind(&preset_id)
        .bind(&vs_provider).bind(model)
        .bind(voice)
        .bind(if matches!(model,"qwen3-tts"|"moss-tts-nano"){r#"{"language":"zh"}"#}else{r#"{"speed":0.9,"language":"zh","instructions":""}"#})
        .execute(&f.w.pool)
        .await
        .unwrap();

    let reference_voice_id = if reference {
        Some(f.add_reference(5000, "合成参考", "测试").await)
    } else {
        None
    };
    let section = f.section(text).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let job_id = admit(
        &mut tx,
        &f.user,
        &section,
        Generate {
            expected_version: None,
            preset_id: Some(preset_id),
            model_id: String::new(),
            voice_key: String::new(),
            options: json!({}),
            options_supplied: false,
            reference_voice_id,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    (f, section, job_id)
}

#[tokio::test]
async fn partial_speech_prefix_is_not_a_complete_block() {
    let whole = sine_mp3(440., 1.).await;
    // Pipe output has a leading ID3 tag and fixed 192-byte frames at 64 kbps/24 kHz.
    let end = whole.len() - 16 * 192;
    let prefix = whole[..end].to_vec();
    assert!(!decode_pcm_24k_mono(&prefix).await.is_empty());
    let range = format!("bytes 0-{}/{}", end - 1, whole.len());
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move || async move {
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    ("content-type", "audio/mpeg".to_owned()),
                    ("content-range", range),
                ],
                prefix,
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (f, _, id) = studio_job(&url, "完整句子。", "default", false, 10).await;
    f.run(&id).await;
    server.abort();
    let result: (String, i64, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT status,chunks_done,error_code,result_rendition_id FROM tts_jobs WHERE id=?",
    )
    .bind(id)
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(
        result,
        ("retry_wait".into(), 0, Some("BAD_RESPONSE".into()), None)
    );
}
