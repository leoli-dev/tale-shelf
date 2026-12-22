//! 覆盖双账号隔离、上传与音频边界、转写可用性及接口样例导出。
use super::*;

const USER_PASSWORD: &str = "synthetic-user-password";

/// 生成内容固定的单声道 PCM WAV，不依赖外部媒体工具。
fn wav_bytes(sample_rate: u32, seconds: f64) -> Vec<u8> {
    let samples = (sample_rate as f64 * seconds) as usize;
    let mut data = Vec::with_capacity(samples * 2);
    for i in 0..samples {
        let value = ((i as f64 * 0.05).sin() * 12_000.0) as i16;
        data.extend_from_slice(&value.to_le_bytes());
    }
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

fn multipart_body(
    file_name: &str,
    content_type: &str,
    bytes: &[u8],
    name: &str,
    language: &str,
    transcript: Option<&str>,
) -> Vec<u8> {
    let mut out =
        format!("--synthetic\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\n{name}\r\n")
            .into_bytes();
    out.extend_from_slice(
        format!("--synthetic\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{language}\r\n")
            .as_bytes(),
    );
    if let Some(transcript) = transcript {
        out.extend_from_slice(
            format!("--synthetic\r\nContent-Disposition: form-data; name=\"transcript\"\r\n\r\n{transcript}\r\n")
                .as_bytes(),
        );
    }
    out.extend_from_slice(
        format!(
            "--synthetic\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\r\n--synthetic--\r\n");
    out
}

async fn upload(
    f: &Fixture,
    cookie: &str,
    csrf: &str,
    body: Vec<u8>,
) -> (StatusCode, Value, Vec<(String, String)>) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/reference-voices")
        .header("origin", "https://localhost")
        .header("content-type", "multipart/form-data; boundary=synthetic")
        .header("cookie", cookie)
        .header("x-csrf-token", csrf)
        .body(Body::from(body))
        .unwrap();
    let response = f.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_owned()))
        .collect();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body, headers)
}

pub(super) async fn second_user(f: &Fixture, cookie: &str, csrf: &str) -> (Value, String) {
    let (status, user, _) = f
        .call(
            "POST",
            "/admin/users",
            cookie,
            csrf,
            None,
            json!({"username":"partner","display_name":"家人","role":"user","password":USER_PASSWORD}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(user["id"].as_str().unwrap())
        .execute(&f.pool)
        .await
        .unwrap();
    f.login("partner", USER_PASSWORD).await
}

/// 模拟语音来源，准备一书、一章、一节和一个可用预设，与队列接口样例一致。
async fn generation_setup(f: &Fixture, cookie: &str, csrf: &str) -> (String, String, Value) {
    sqlx::query("INSERT OR IGNORE INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('synthetic-provider','fake','合成来源','internal:',2,100,60,1,1)")
        .execute(&f.pool)
        .await
        .unwrap();
    let mut tx = f.pool.begin().await.unwrap();
    crate::tts::catalog::upsert(
        &mut tx,
        "synthetic-provider",
        crate::tts::adapters::fake::catalog(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("UPDATE tts_models SET enabled=1")
        .execute(&f.pool)
        .await
        .unwrap();
    let model: String = sqlx::query_scalar("SELECT id FROM tts_models LIMIT 1")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let (_, book, _) = f
        .call(
            "POST",
            "/books",
            cookie,
            csrf,
            None,
            json!({"title":"合成书"}),
        )
        .await;
    let book = book["id"].as_str().unwrap().to_owned();
    let (_, chapter, _) = f
        .call(
            "POST",
            &format!("/books/{book}/chapters"),
            cookie,
            csrf,
            Some("\"1\""),
            json!({"title":"合成章"}),
        )
        .await;
    let chapter = chapter["chapters"][0]["id"].as_str().unwrap().to_owned();
    let (_, section, _) = f
        .call(
            "POST",
            &format!("/chapters/{chapter}/sections"),
            cookie,
            csrf,
            Some("\"1\""),
            json!({"title":"合成节","text":"合成正文"}),
        )
        .await;
    let section = section["id"].as_str().unwrap().to_owned();
    let selection = super::section_audio::fixture_selection(f, &model, "fake-low", json!({})).await;
    (book, section, selection)
}

async fn fetch_audio(
    f: &Fixture,
    cookie: &str,
    id: &str,
    range: Option<&str>,
    method: &str,
) -> (StatusCode, Vec<(String, String)>, usize) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/v1/reference-voices/{id}/audio"))
        .header("origin", "https://localhost")
        .header("cookie", cookie);
    if let Some(range) = range {
        request = request.header("range", range);
    }
    let response = f
        .app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_owned()))
        .collect();
    let bytes = to_bytes(response.into_body(), 8 << 20).await.unwrap().len();
    (status, headers, bytes)
}

fn ffmpeg_convert(source: &[u8], codec: &[&str], out_name: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.wav");
    std::fs::write(&input, source).unwrap();
    let output = dir.path().join(out_name);
    let status = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(&input)
        .args(codec)
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg {out_name}");
    std::fs::read(&output).unwrap()
}

pub(super) async fn seed_voice(f: &Fixture, cookie: &str, csrf: &str, name: &str) -> Value {
    let (status, voice, _) = upload(
        f,
        cookie,
        csrf,
        multipart_body(
            "voice.wav",
            "audio/wav",
            &wav_bytes(24000, 3.5),
            name,
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{voice}");
    voice
}

/// 仅含视频的容器必须在转码前被音频探测拒绝。
fn video_only_bytes() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("video.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=64x64:rate=10",
            "-c:v",
            "mpeg4",
            "-an",
        ])
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg video fixture");
    std::fs::read(&output).unwrap()
}

#[tokio::test]
async fn reference_voice_two_account_isolation_matrix() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let voice = seed_voice(&f, &cookie, csrf, "管理员的声音").await;
    let id = voice["id"].as_str().unwrap().to_owned();
    let (b_session, b_cookie) = second_user(&f, &cookie, csrf).await;
    let b_csrf = b_session["csrf_token"].as_str().unwrap();
    // The other account sees an empty private library.
    let (status, list, _) = f
        .call("GET", "/reference-voices", &b_cookie, "", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 0);
    // Every owner-scoped operation on the foreign voice is a plain 404.
    for (method, path) in [
        ("GET", format!("/reference-voices/{id}")),
        ("PATCH", format!("/reference-voices/{id}")),
        ("DELETE", format!("/reference-voices/{id}")),
        ("GET", format!("/reference-voices/{id}/audio")),
        ("HEAD", format!("/reference-voices/{id}/audio")),
        ("POST", format!("/reference-voices/{id}/transcribe")),
    ] {
        let body = if method == "PATCH" {
            json!({"name":"窃取"})
        } else {
            Value::Null
        };
        let (status, _, _) = f.call(method, &path, &b_cookie, b_csrf, None, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    // Anonymous callers cannot even reach the ownership check.
    for (method, path) in [
        ("GET", "/reference-voices".to_owned()),
        ("GET", format!("/reference-voices/{id}")),
        ("GET", format!("/reference-voices/{id}/audio")),
        ("POST", format!("/reference-voices/{id}/transcribe")),
        ("DELETE", format!("/reference-voices/{id}")),
    ] {
        let (status, _, _) = f.call(method, &path, "", "", None, Value::Null).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    let (status, _, _) = upload(
        &f,
        "",
        "",
        multipart_body("a.wav", "audio/wav", b"x", "匿名", "zh", None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Generation admission: the foreign reference is indistinguishable from
    // a missing one, for the account that actually owns the section.
    let (b_book, b_section, selection) = generation_setup(&f, &b_cookie, b_csrf).await;
    let model:String=sqlx::query_scalar("SELECT m.id FROM tts_models m JOIN tts_presets t USING(provider_id,model_key) WHERE t.id=?").bind(selection["preset_id"].as_str()).fetch_one(&f.pool).await.unwrap();
    let personal = json!({"model_id":model,"reference_voice_id":id});
    let (status, _) = super::queue_contracts::call(
        &f,
        &b_cookie,
        b_csrf,
        "POST",
        &format!("/sections/{b_section}/generate"),
        Some("personal-isolation"),
        personal.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = f
        .call(
            "PUT",
            &format!("/books/{b_book}/tts-defaults"),
            &b_cookie,
            b_csrf,
            None,
            personal.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = f
        .call(
            "PATCH",
            &format!("/admin/tts/models/{model}"),
            &b_cookie,
            b_csrf,
            None,
            json!({"clone_enabled":true}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut generate = selection.clone();
    generate["reference_voice_id"] = json!(id);
    let (status, body) = super::queue_contracts::call(
        &f,
        &b_cookie,
        b_csrf,
        "POST",
        &format!("/sections/{b_section}/generate"),
        Some("isolation-generate"),
        generate,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body, _) = f
        .call(
            "PUT",
            &format!("/books/{b_book}/tts-defaults"),
            &b_cookie,
            b_csrf,
            None,
            json!({"preset_id":selection["preset_id"],"reference_voice_id":id}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body, _) = f
        .call(
            "POST",
            &format!("/books/{b_book}/generate-batch/preview"),
            &b_cookie,
            b_csrf,
            None,
            json!({"scope":{"kind":"book"},"skip_existing":true,"preset_id":selection["preset_id"],"reference_voice_id":id}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // The formal batch submission rejects the foreign reference the same way.
    let (status, body) = super::queue_contracts::call(
        &f,
        &b_cookie,
        b_csrf,
        "POST",
        &format!("/books/{b_book}/generate-batch"),
        Some("isolation-batch-submit"),
        json!({"scope":{"kind":"book"},"skip_existing":true,"preset_id":selection["preset_id"],"reference_voice_id":id}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // The owner generates with their own reference and snapshots the name.
    let (_book, section, selection) = generation_setup(&f, &cookie, csrf).await;
    let mut generate = selection;
    generate["reference_voice_id"] = json!(id);
    let (status, job) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("owner-generate"),
        generate,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let (reference_id, reference_name): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT reference_voice_id,reference_voice_name FROM tts_jobs WHERE id=?")
            .bind(job["id"].as_str().unwrap())
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(reference_id.as_deref(), Some(id.as_str()));
    assert_eq!(reference_name.as_deref(), Some("管理员的声音"));
}

#[tokio::test]
async fn reference_voice_upload_and_audio_boundaries() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    // Duration and corruption boundaries carry Chinese reasons.
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "short.wav",
            "audio/wav",
            &wav_bytes(24000, 1.5),
            "太短",
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "REFERENCE_AUDIO_TOO_SHORT");
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "broken.wav",
            "audio/wav",
            b"this is definitely not audio data",
            "损坏",
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "REFERENCE_AUDIO_INVALID");
    // Oversized uploads are rejected before any decoding completes.
    let oversized = vec![0u8; 51 * 1024 * 1024];
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body("big.wav", "audio/wav", &oversized, "超大", "zh", None),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "REFERENCE_AUDIO_TOO_LARGE");
    // Every declared container normalizes to private mono PCM WAV.
    let source = wav_bytes(24000, 4.0);
    let mut ids = Vec::new();
    for (file_name, content_type, bytes, name) in [
        ("plain.wav", "audio/wav", source.clone(), "声音WAV"),
        (
            "lossy.mp3",
            "audio/mpeg",
            ffmpeg_convert(&source, &["-c:a", "libmp3lame", "-b:a", "64k"], "out.mp3"),
            "声音MP3",
        ),
        (
            "lossy.m4a",
            "audio/mp4",
            ffmpeg_convert(&source, &["-c:a", "aac"], "out.m4a"),
            "声音M4A",
        ),
        (
            "lossless.flac",
            "audio/flac",
            ffmpeg_convert(&source, &["-c:a", "flac"], "out.flac"),
            "声音FLAC",
        ),
    ] {
        let (status, voice, _) = upload(
            &f,
            &cookie,
            csrf,
            multipart_body(file_name, content_type, &bytes, name, "zh", None),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{file_name}: {voice}");
        let duration = voice["duration_ms"].as_i64().unwrap();
        assert!((3500..4600).contains(&duration), "{file_name}: {duration}");
        assert!(!voice["has_transcript"].as_bool().unwrap());
        assert_eq!(
            voice["minimax_eligible"].as_bool().unwrap(),
            duration >= 10_000
        );
        assert_eq!(voice["version"].as_i64().unwrap(), 1);
        assert_eq!(voice["language"], "zh");
        ids.push(voice["id"].as_str().unwrap().to_owned());
    }
    // Per-owner names are unique case-insensitively.
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body("again.wav", "audio/wav", &source, "声音wav", "zh", None),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "REFERENCE_VOICE_NAME_TAKEN");
    // Preconditions guard edits.
    let first_name = ids[0].clone();
    let (status, body, _) = f
        .call(
            "PATCH",
            &format!("/reference-voices/{first_name}"),
            &cookie,
            csrf,
            None,
            json!({"transcript":"手动参考文本"}),
        )
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(body["error"]["code"], "PRECONDITION_REQUIRED");
    let (status, body, _) = f
        .call(
            "PATCH",
            &format!("/reference-voices/{first_name}"),
            &cookie,
            csrf,
            Some("\"99\""),
            json!({"transcript":"手动参考文本"}),
        )
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(body["error"]["code"], "VERSION_MISMATCH");
    let (status, updated, _) = f
        .call(
            "PATCH",
            &format!("/reference-voices/{first_name}"),
            &cookie,
            csrf,
            Some("\"1\""),
            json!({"transcript":"手动参考文本"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["version"].as_i64().unwrap(), 2);
    assert_eq!(updated["transcript"], "手动参考文本");
    assert!(updated["has_transcript"].as_bool().unwrap());
    // Private Range preview semantics.
    let id = ids[1].clone();
    let (status, headers, bytes) = fetch_audio(&f, &cookie, &id, None, "GET").await;
    assert_eq!(status, StatusCode::OK);
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(header("accept-ranges"), Some("bytes"));
    assert_eq!(header("cache-control"), Some("private, no-store"));
    assert_eq!(header("vary"), Some("Cookie"));
    assert_eq!(header("content-type"), Some("audio/wav"));
    assert_eq!(header("etag"), Some(format!("\"{id}\"").as_str()));
    assert_eq!(
        header("content-length").map(|value| value.parse::<usize>().unwrap()),
        Some(bytes)
    );
    let (status, headers, bytes) = fetch_audio(&f, &cookie, &id, Some("bytes=0-99"), "GET").await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(bytes, 100);
    assert!(headers
        .iter()
        .any(|(key, value)| key == "content-range" && value.starts_with("bytes 0-99/")));
    let (status, _, bytes) = fetch_audio(&f, &cookie, &id, None, "HEAD").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, 0);
    // Deletion: a queued job blocks without ?force, then reclaims the file.
    let (_book, section, selection) = generation_setup(&f, &cookie, csrf).await;
    let mut generate = selection;
    generate["reference_voice_id"] = json!(id);
    let (status, _) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("in-use-generate"),
        generate,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body, _) = f
        .call(
            "DELETE",
            &format!("/reference-voices/{id}"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "REFERENCE_VOICE_IN_USE");
    assert_eq!(body["error"]["affected_jobs"], 1);
    let (status, _, _) = f
        .call(
            "DELETE",
            &format!("/reference-voices/{id}?force=true"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let reference_id: Option<String> = sqlx::query_scalar(
        "SELECT reference_voice_id FROM tts_jobs WHERE reference_voice_name IS NOT NULL",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(reference_id, None);
    // The delete trigger reserved the WAV for exclusive delayed reclamation.
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM file_deletions WHERE rel_path LIKE 'reference_voices/%'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(queued, 1);
    // A reference-free deletion also queues exactly its own file.
    let keep = ids[2].clone();
    let (status, _, _) = f
        .call(
            "DELETE",
            &format!("/reference-voices/{keep}"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM file_deletions WHERE rel_path LIKE 'reference_voices/%'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(queued, 2);
}

/// 正式识别引擎拒绝解析到本地地址的端点，因此这里检查服务可用条件。
/// `reference_voices` 的单元测试通过注入替身覆盖单段转写草稿，
/// 浏览器测试使用模拟识别服务覆盖完整流程。
#[tokio::test]
async fn reference_voice_transcription_availability_and_draft_only() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let id = seed_voice(&f, &cookie, csrf, "转写声音").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // STT disabled: an explicit, actionable 503 without any network attempt.
    let (status, body, _) = f
        .call(
            "POST",
            &format!("/reference-voices/{id}/transcribe"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "STT_UNAVAILABLE");
    // A configured but offline endpoint still attempts one live, bounded
    // request; the connection failure maps to the same actionable 503 so a
    // recovered node self-heals without admin intervention.
    sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://synthetic.invalid/v1/audio/transcriptions',model='fixture',health_status='offline'")
        .execute(&f.pool)
        .await
        .unwrap();
    let (status, body, _) = f
        .call(
            "POST",
            &format!("/reference-voices/{id}/transcribe"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "STT_UNAVAILABLE");
    // A pinned auth failure short-circuits without any network attempt.
    sqlx::query("UPDATE stt_settings SET health_status='auth_failed'")
        .execute(&f.pool)
        .await
        .unwrap();
    let (status, body, _) = f
        .call(
            "POST",
            &format!("/reference-voices/{id}/transcribe"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "STT_UNAVAILABLE");
    // The availability gate mirrors the transcribe short-circuit exactly.
    let (status, body, _) = f
        .call(
            "GET",
            "/reference-voices/transcribe-availability",
            &cookie,
            "",
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"available": false}));
    // Failed or draft-only transcription never persists anything.
    let transcript: String =
        sqlx::query_scalar("SELECT transcript FROM reference_voices WHERE id=?")
            .bind(&id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(transcript, "");
}

#[tokio::test]
async fn export_contract_fixtures_reference_voices() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let id = seed_voice(&f, &cookie, csrf, "契约声音").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/reference-voices/{id}");
    let mut wires = Vec::new();
    let header_map = |headers: Vec<(String, String)>| -> Value {
        json!(headers
            .into_iter()
            .map(|(key, value)| (key.to_lowercase(), value))
            .collect::<std::collections::BTreeMap<String, String>>())
    };
    // List and read.
    let (status, list, _) = f
        .call("GET", "/reference-voices", &cookie, "", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    wires.push(json!({"path":"/reference-voices","method":"get","status":200,"request":{"body":null,"multipart":false},"response":{"body":list,"headers":{"content-type":"application/json"}}}));
    let (status, voice, etag) = {
        let request = Request::builder()
            .method("GET")
            .uri(format!("/api/v1{path}"))
            .header("origin", "https://localhost")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap();
        let response = f.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let etag = response
            .headers()
            .get("etag")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        (
            status,
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            etag,
        )
    };
    assert_eq!(status, StatusCode::OK);
    wires.push(json!({"path":"/reference-voices/{id}","method":"get","status":200,"request":{"body":null,"multipart":false},"response":{"body":voice,"headers":{"content-type":"application/json","etag":etag}}}));
    // Upload contract: multipart in, full DTO out.
    let second = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "second.wav",
            "audio/wav",
            &wav_bytes(44100, 12.0),
            "契约声音二",
            "en",
            Some("contract transcript"),
        ),
    )
    .await;
    assert_eq!(second.0, StatusCode::CREATED);
    let second_id = second.1["id"].as_str().unwrap().to_owned();
    wires.push(json!({"path":"/reference-voices","method":"post","status":201,"request":{"body":null,"multipart":true},"response":{"body":second.1,"headers":header_map(second.2)}}));
    // Preconditions on PATCH.
    let edit = json!({"transcript":"contract transcript"});
    let (status, body, _) = f
        .call("PATCH", &path, &cookie, csrf, None, edit.clone())
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);
    wires.push(json!({"path":"/reference-voices/{id}","method":"patch","status":428,"request":{"body":edit,"if_match":null,"multipart":false},"response":{"body":body,"headers":{"content-type":"application/json"}}}));
    let (status, body, _) = f
        .call("PATCH", &path, &cookie, csrf, Some("\"99\""), edit.clone())
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    wires.push(json!({"path":"/reference-voices/{id}","method":"patch","status":412,"request":{"body":edit,"if_match":"\"99\"","multipart":false},"response":{"body":body,"headers":{"content-type":"application/json"}}}));
    let (status, patched, _) = f
        .call(
            "PATCH",
            &path,
            &cookie,
            csrf,
            Some("\"1\""),
            json!({"transcript":"更新后的参考文本"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    wires.push(json!({"path":"/reference-voices/{id}","method":"patch","status":200,"request":{"body":{"transcript":"更新后的参考文本"},"if_match":"\"1\"","multipart":false},"response":{"body":patched,"headers":{"content-type":"application/json","etag":"\"2\""}}}));
    // Binary preview: full, ranged and HEAD representations.
    let (status, headers, bytes) = fetch_audio(&f, &cookie, &id, None, "GET").await;
    assert_eq!(status, StatusCode::OK);
    wires.push(json!({"path":"/reference-voices/{id}/audio","method":"get","status":200,"binary":true,"bytes":bytes,"request":{"body":null,"multipart":false},"response":{"body":null,"headers":header_map(headers)}}));
    let (status, headers, bytes) = fetch_audio(&f, &cookie, &id, Some("bytes=0-99"), "GET").await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    wires.push(json!({"path":"/reference-voices/{id}/audio","method":"get","status":206,"binary":true,"bytes":bytes,"request":{"body":null,"multipart":false,"range":"bytes=0-99"},"response":{"body":null,"headers":header_map(headers)}}));
    let (status, headers, head_bytes) = fetch_audio(&f, &cookie, &id, None, "HEAD").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(head_bytes, 0);
    wires.push(json!({"path":"/reference-voices/{id}/audio","method":"head","status":200,"binary":true,"bytes":0,"request":{"body":null,"multipart":false},"response":{"body":null,"headers":header_map(headers)}}));
    // Transcription: the CI rust group can only reach the availability gate
    // (the production engine refuses local-address endpoints); the 503 wire is
    // real, the success draft is covered by unit tests and browser acceptance.
    let (status, body, _) = f
        .call(
            "POST",
            &format!("/reference-voices/{id}/transcribe"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    wires.push(json!({"path":"/reference-voices/{id}/transcribe","method":"post","status":503,"request":{"body":null,"multipart":false},"response":{"body":body,"headers":{"content-type":"application/json"}}}));
    // Isolation and deletion guards.
    let (_b_session, b_cookie) = second_user(&f, &cookie, csrf).await;
    let (status, body, _) = f.call("GET", &path, &b_cookie, "", None, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    wires.push(json!({"path":"/reference-voices/{id}","method":"get","status":404,"request":{"body":null,"multipart":false},"response":{"body":body,"headers":{"content-type":"application/json"}}}));
    // A queued job blocks deletion with the affected count, then force wins.
    let (_book, section, selection) = generation_setup(&f, &cookie, csrf).await;
    let mut generate = selection;
    generate["reference_voice_id"] = json!(second_id);
    let (status, _) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("fixture-in-use"),
        generate,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body, _) = f
        .call(
            "DELETE",
            &format!("/reference-voices/{second_id}"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    wires.push(json!({"path":"/reference-voices/{id}","method":"delete","status":409,"request":{"body":null,"multipart":false},"response":{"body":body,"headers":{"content-type":"application/json"}}}));
    let (status, _, _) = f
        .call(
            "DELETE",
            &format!("/reference-voices/{second_id}?force=true"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    wires.push(json!({"path":"/reference-voices/{id}","method":"delete","status":204,"request":{"body":null,"multipart":false},"response":{"body":null,"headers":{"content-type":null}}}));
    // Availability gate: STT is not configured in this fixture, so the
    // boolean is false; the contract loop requires a real success wire for
    // every reference-voice operation.
    let (status, body, _) = f
        .call(
            "GET",
            "/reference-voices/transcribe-availability",
            &cookie,
            "",
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"available": false}));
    wires.push(json!({"path":"/reference-voices/transcribe-availability","method":"get","status":200,"request":{"body":null,"multipart":false},"response":{"body":body,"headers":{"content-type":"application/json"}}}));
    if let Ok(base) = std::env::var("TALESHELF_DTO_FIXTURES") {
        let base = std::path::Path::new(&base);
        std::fs::write(
            base.with_file_name("reference-voice-dto.json"),
            serde_json::to_vec_pretty(&json!({
                "ReferenceVoice":voice,
                "ReferenceVoiceList":{"items":[voice,second.1]},
                "ReferenceVoiceEdit":{"name":"契约声音","language":"en","transcript":"contract transcript"},
                "ReferenceVoiceTranscript":{"transcript":"北京今天的天气很好","latency_ms":0},
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            base.with_file_name("reference-voice-wire.json"),
            serde_json::to_vec_pretty(&wires).unwrap(),
        )
        .unwrap();
    }
}

/// 任务去重须区分参考声音。同一预设下，默认声音、参考声音 A 和 B 应能分别生成，
/// 完全重复的请求仍去重。批量预览及执行按参考声音判断 `already_queued`，包括正确比较空值。
/// 按 OpenAPI 约定，显式 `null` 与省略字段效果相同。
#[tokio::test]
async fn reference_voice_generation_identity_tracks_reference() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let (_book, section, selection) = generation_setup(&f, &cookie, csrf).await;
    let preset = selection["preset_id"].as_str().unwrap().to_owned();
    let voice_a = seed_voice(&f, &cookie, csrf, "身份声音甲").await;
    let voice_b = seed_voice(&f, &cookie, csrf, "身份声音乙").await;
    let voice_c = seed_voice(&f, &cookie, csrf, "身份声音丙").await;
    let a = voice_a["id"].as_str().unwrap();
    let b = voice_b["id"].as_str().unwrap();
    let c = voice_c["id"].as_str().unwrap();

    async fn submit(
        f: &Fixture,
        cookie: &str,
        csrf: &str,
        section: &str,
        preset: &str,
        key: &str,
        reference: Value,
    ) -> (StatusCode, Value) {
        let mut body = json!({"preset_id":preset});
        if !reference.is_null() {
            body["reference_voice_id"] = reference;
        }
        super::queue_contracts::call(
            f,
            cookie,
            csrf,
            "POST",
            &format!("/sections/{section}/generate"),
            Some(key),
            body,
        )
        .await
    }

    // Three different references under one preset: all distinct, none 409.
    let (status, body) = submit(
        &f,
        &cookie,
        csrf,
        &section,
        &preset,
        "identity-plain",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = submit(&f, &cookie, csrf, &section, &preset, "identity-a", json!(a)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = submit(&f, &cookie, csrf, &section, &preset, "identity-b", json!(b)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // An exact repeat (same reference, same preset) is still deduplicated…
    let (status, body) = submit(
        &f,
        &cookie,
        csrf,
        &section,
        &preset,
        "identity-b-again",
        json!(b),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "JOB_EXISTS");
    // …and so is the NULL-reference generation (IS NULL comparison).
    let (status, body) = submit(
        &f,
        &cookie,
        csrf,
        &section,
        &preset,
        "identity-plain-again",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "JOB_EXISTS");

    // Batch preview scopes already_queued per reference.
    async fn preview(
        f: &Fixture,
        cookie: &str,
        csrf: &str,
        book: &str,
        preset: &str,
        reference: Value,
    ) -> Value {
        let mut body = json!({"scope":{"kind":"book"},"skip_existing":true,"preset_id":preset});
        if !reference.is_null() {
            body["reference_voice_id"] = reference;
        }
        let (status, body, _) = f
            .call(
                "POST",
                &format!("/books/{book}/generate-batch/preview"),
                cookie,
                csrf,
                None,
                body,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
    let book: String =
        sqlx::query_scalar("SELECT b.id FROM sections s JOIN chapters ch ON ch.id=s.chapter_id JOIN books b ON b.id=ch.book_id WHERE s.id=?")
            .bind(&section)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let queued_b = preview(&f, &cookie, csrf, &book, &preset, json!(b)).await;
    assert_eq!(queued_b["already_queued"], 1, "{queued_b}");
    assert_eq!(queued_b["will_queue"], 0, "{queued_b}");
    let queued_a = preview(&f, &cookie, csrf, &book, &preset, json!(a)).await;
    assert_eq!(queued_a["already_queued"], 1, "{queued_a}");
    let queued_plain = preview(&f, &cookie, csrf, &book, &preset, Value::Null).await;
    assert_eq!(queued_plain["already_queued"], 1, "{queued_plain}");
    let fresh_c = preview(&f, &cookie, csrf, &book, &preset, json!(c)).await;
    assert_eq!(fresh_c["already_queued"], 0, "{fresh_c}");
    assert_eq!(fresh_c["will_queue"], 1, "{fresh_c}");

    // Explicit null is accepted and behaves like an omitted field: the
    // NULL-identity generation above already exists, so this is a 409 rather
    // than a validation error.
    let (status, body) = submit(
        &f,
        &cookie,
        csrf,
        &section,
        &preset,
        "identity-null",
        json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "JOB_EXISTS");
    // …and the book defaults accept an explicit null as "no reference".
    let (status, body, _) = f
        .call(
            "PUT",
            &format!("/books/{book}/tts-defaults"),
            &cookie,
            csrf,
            None,
            json!({"preset_id":preset,"reference_voice_id":null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["reference_voice_id"].is_null(), "{body}");
}

/// 容器探测和转码后的 WAV 时长检查都应拒绝超过 300 秒的录音。拒绝仅含视频的容器，
/// 允许普通短录音上传。
#[tokio::test]
async fn reference_voice_upload_duration_and_video_boundaries() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();

    // Container duration beyond the 305 s probe gate: rejected before ffmpeg.
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "long.wav",
            "audio/wav",
            &wav_bytes(24000, 306.0),
            "超长甲",
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "REFERENCE_AUDIO_TOO_LONG");

    // Between the probe gate and the hard limit: transcoded, then rejected by
    // the normalized WAV duration.
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "long.wav",
            "audio/wav",
            &wav_bytes(24000, 301.0),
            "超长乙",
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "REFERENCE_AUDIO_TOO_LONG");

    // Video-only container: no audio stream to select.
    let (status, body, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "video.mp4",
            "video/mp4",
            &video_only_bytes(),
            "纯视频",
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "REFERENCE_AUDIO_INVALID");

    // Control: an ordinary clip in range still succeeds.
    let (status, voice, _) = upload(
        &f,
        &cookie,
        csrf,
        multipart_body(
            "ok.wav",
            "audio/wav",
            &wav_bytes(24000, 3.5),
            "边界对照",
            "zh",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{voice}");
}

/// 完成任务时向 `audio_renditions` 写入参考声音标识与名称快照。强制删除声音后，
/// 外键通过 `ON DELETE SET NULL` 置空，保留名称。
#[tokio::test]
async fn reference_voice_publication_snapshot_and_delete_preservation() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let (_book, section, selection) = generation_setup(&f, &cookie, csrf).await;
    let voice = seed_voice(&f, &cookie, csrf, "快照声音").await;
    let id = voice["id"].as_str().unwrap().to_owned();
    let mut generate = selection;
    generate["reference_voice_id"] = json!(id);
    let (status, job) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("publication-snapshot"),
        generate,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let job_id = job["id"].as_str().unwrap().to_owned();

    let mut tts = crate::tts::worker::Worker::new(f.pool.clone(), f.files.clone());
    tts.fake_enabled = true;
    assert_eq!(tts.claim().await.unwrap().as_deref(), Some(job_id.as_str()));
    tts.execute(&job_id).await.unwrap();

    let (rendition_id, snapshot_id, snapshot_name): (String, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT a.id,a.reference_voice_id,a.reference_voice_name FROM audio_renditions a JOIN tts_jobs j ON j.result_rendition_id=a.id WHERE j.id=?",
        )
        .bind(&job_id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(snapshot_id.as_deref(), Some(id.as_str()));
    assert_eq!(snapshot_name.as_deref(), Some("快照声音"));

    // Forced deletion clears the foreign-key columns but keeps the name.
    let (status, _, _) = f
        .call(
            "DELETE",
            &format!("/reference-voices/{id}?force=true"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (kept_id, kept_name): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT reference_voice_id,reference_voice_name FROM audio_renditions WHERE id=?",
    )
    .bind(&rendition_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(kept_id.is_none(), "{kept_id:?}");
    assert_eq!(kept_name.as_deref(), Some("快照声音"));
    let (job_kept_id, job_kept_name): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT reference_voice_id,reference_voice_name FROM tts_jobs WHERE id=?")
            .bind(&job_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert!(job_kept_id.is_none(), "{job_kept_id:?}");
    assert_eq!(job_kept_name.as_deref(), Some("快照声音"));
    sqlx::query("UPDATE audio_renditions SET voice_display_name='旧预设' WHERE id=?")
        .bind(&rendition_id)
        .execute(&f.pool)
        .await
        .unwrap();
    let (_, audio, _) = f
        .call(
            "GET",
            &format!("/sections/{section}/audio"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(audio["items"][0]["voice_display_name"], "快照声音");
    assert!(audio["items"][0]["preset_name"].is_null());
    let (_, history, _) = f
        .call(
            "GET",
            &format!("/jobs/{job_id}"),
            &cookie,
            csrf,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(history["voice_display_name"], "快照声音");
    assert!(history["preset_name"].is_null());
}

/// `PUT /books/{id}/tts-defaults` 省略 `reference_voice_id` 时保留原值，
/// 显式传 `null` 时清除。生成接口中这两种写法都表示不使用参考声音。
#[tokio::test]
async fn book_tts_defaults_reference_presence_semantics() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let (book, _section, selection) = generation_setup(&f, &cookie, csrf).await;
    let voice_id = seed_voice(&f, &cookie, csrf, "默认参考声音").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/books/{book}/tts-defaults");
    // An explicit value stores the reference.
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":selection["preset_id"],"reference_voice_id":voice_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reference_voice_id"], voice_id);
    // Omission keeps the stored reference (this used to clear it).
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":selection["preset_id"]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reference_voice_id"], voice_id, "{body}");
    // An explicit null clears it…
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":selection["preset_id"],"reference_voice_id":null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["reference_voice_id"].is_null(), "{body}");
    // …and a later omission stays cleared.
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":selection["preset_id"]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["reference_voice_id"].is_null(), "{body}");
    // The generation endpoint still collapses both to "no reference": an
    // omitted field and an explicit null produce the same job identity.
    let omitted = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{_section}/generate"),
        Some("defaults-presence-omitted"),
        json!({"preset_id":selection["preset_id"]}),
    )
    .await;
    assert_eq!(omitted.0, StatusCode::CREATED, "{:?}", omitted.1);
    let nulled = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{_section}/generate"),
        Some("defaults-presence-nulled"),
        json!({"preset_id":selection["preset_id"],"reference_voice_id":null}),
    )
    .await;
    assert_eq!(nulled.0, StatusCode::CONFLICT, "{:?}", nulled.1);
    assert_eq!(nulled.1["error"]["code"], "JOB_EXISTS");
}

/// 空字符串违反 `reference_voice_id` 的 `minLength: 1` 约束，
/// 各生成入口在反序列化时即返回 422。非空但未知的标识仍统一返回 404，避免泄露资源归属。
#[tokio::test]
async fn empty_reference_voice_id_is_a_validation_error() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let (book, section, selection) = generation_setup(&f, &cookie, csrf).await;
    let preset = selection["preset_id"].as_str().unwrap();
    // Single-section generation.
    let (status, body) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("empty-ref-generate"),
        json!({"preset_id":preset,"reference_voice_id":""}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_FAILED", "{body}");
    // Book defaults.
    let (status, body, _) = f
        .call(
            "PUT",
            &format!("/books/{book}/tts-defaults"),
            &cookie,
            csrf,
            None,
            json!({"preset_id":preset,"reference_voice_id":""}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_FAILED", "{body}");
    // Batch preview (the batch input funnels through the same gate).
    let (status, body) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/books/{book}/generate-batch/preview"),
        None,
        json!({"scope":{"kind":"book"},"skip_existing":true,"preset_id":preset,"reference_voice_id":""}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_FAILED", "{body}");
    // A non-empty unknown id still reports the indistinguishable 404.
    let (status, body) = super::queue_contracts::call(
        &f,
        &cookie,
        csrf,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("unknown-ref-generate"),
        json!({"preset_id":preset,"reference_voice_id":"00000000-0000-0000-0000-000000000000"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// 切换预设时，省略 `reference_voice_id` 会保留原参考声音，仍需按新来源校验。
/// 若切换到不支持克隆的 xAI，应返回 422。必须明确传 `null` 清除原值，或选择兼容来源。
#[tokio::test]
async fn omitted_reference_is_rejected_when_switching_to_an_unsupported_source() {
    let f = Fixture::new().await;
    let (admin, cookie) = f.login("admin", PASSWORD).await;
    let csrf = admin["csrf_token"].as_str().unwrap();
    let (book, _section, selection) = generation_setup(&f, &cookie, csrf).await;
    let voice_id = seed_voice(&f, &cookie, csrf, "可克隆参考").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/books/{book}/tts-defaults");
    // Store the reference under the supported (fake) default preset.
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":selection["preset_id"],"reference_voice_id":voice_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reference_voice_id"], voice_id);
    // Stand up an xAI source, which declares no clone support.
    let provider = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'xai','合成来源','https://synthetic.invalid',1,100,60,1,1)")
        .bind(&provider)
        .execute(&f.pool)
        .await
        .unwrap();
    let model = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,enabled,capabilities_json,option_schema_json,default_options_json,present,created_at_ms,updated_at_ms) VALUES(?,?,'synthetic-model','合成模型',1,?,?,?,1,1,1)")
        .bind(&model)
        .bind(&provider)
        .bind(r#"{"max_input_chars":5000,"count_rule":"chars","timestamps":"none","languages":["zh"]}"#)
        .bind(r#"{"fields":[]}"#)
        .bind("{}")
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,present,updated_at_ms) VALUES(?,?,'','synthetic-voice','合成声音','builtin',1,1)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&provider)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) VALUES(?,?,?,'synthetic-voice','{}',?,1,1,1)")
        .bind(&model)
        .bind(&provider)
        .bind("synthetic-model")
        .bind("T16预设xAI")
        .execute(&f.pool)
        .await
        .unwrap();
    // Omitting the reference keeps the stored one, which xAI cannot use → 422.
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":model}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["error"]["code"], "REFERENCE_VOICE_UNSUPPORTED",
        "{body}"
    );
    // The rejected switch leaves the stored reference and preset untouched.
    let (status, body, _) = f.call("GET", &path, &cookie, csrf, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reference_voice_id"], voice_id, "{body}");
    // An explicit null clears the reference, which the xAI source accepts.
    let (status, body, _) = f
        .call(
            "PUT",
            &path,
            &cookie,
            csrf,
            None,
            json!({"preset_id":model,"reference_voice_id":null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["reference_voice_id"].is_null(), "{body}");
}

#[tokio::test]
async fn personal_cloning_without_public_voices_and_revocation() {
    use super::queue_contracts::call;
    let f = Fixture::new().await;
    let (admin, c) = f.login("admin", PASSWORD).await;
    let t = admin["csrf_token"].as_str().unwrap();
    let (book, section, preset) = generation_setup(&f, &c, t).await;
    let a = seed_voice(&f, &c, t, "独立声音甲").await;
    let b = seed_voice(&f, &c, t, "独立声音乙").await;
    let path = format!("/sections/{section}/generate");
    let defaults = format!("/books/{book}/tts-defaults");
    let batch = format!("/books/{book}/generate-batch");
    let preview = format!("{batch}/preview");
    let (_, models, _) = f
        .call("GET", "/tts/clone-models", &c, t, None, Value::Null)
        .await;
    let model = models["items"][0]["model_id"].as_str().unwrap();
    let edit = format!("/admin/tts/models/{model}");
    let body = json!({"model_id":model,"reference_voice_id":a["id"]});
    let other = json!({"model_id":model,"reference_voice_id":b["id"]});
    let mixed = json!({"preset_id":preset["preset_id"],"reference_voice_id":a["id"]});
    let submit = |key, data| call(&f, &c, t, "POST", &path, Some(key), data);
    for invalid in [
        json!({"model_id":model}),
        json!({"model_id":model,"reference_voice_id":null}),
        json!({"model_id":model,"preset_id":preset["preset_id"],"reference_voice_id":a["id"]}),
    ] {
        assert_eq!(submit("invalid-combo", invalid).await.0, 422);
    }
    sqlx::query("UPDATE tts_presets SET enabled=0")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(submit("hidden-model", body.clone()).await.0, 422);
    assert_eq!(
        f.call("PATCH", &edit, &c, t, None, json!({"clone_enabled":true}))
            .await
            .0,
        200
    );
    assert_eq!(submit("legacy-mixed", mixed.clone()).await.0, 422);
    let batch_body = json!({"model_id":model,"reference_voice_id":a["id"],"scope":{"kind":"book"},"skip_existing":false});
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('studio','voicestudio','合成','http://127.0.0.1:1',1,100,60,1,1)").execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,clone_enabled,created_at_ms,updated_at_ms) SELECT 'q','studio','qwen3-tts','Qwen',capabilities_json,option_schema_json,1,1,1 FROM tts_models WHERE id=?").bind(model).execute(&f.pool).await.unwrap();
    for (method, endpoint, input) in [
        ("POST", &path, &body),
        ("PUT", &defaults, &body),
        ("POST", &preview, &batch_body),
        ("POST", &batch, &batch_body),
    ] {
        let stale = |input: &Value| {
            Request::builder()
                .method(method)
                .uri(format!("/api/v1{endpoint}"))
                .header("origin", "https://localhost")
                .header("cookie", &c)
                .header("x-csrf-token", t)
                .header("content-type", "application/json")
                .header("idempotency-key", "stale-reference")
                .header("x-reference-version", "2")
                .body(Body::from(input.to_string()))
                .unwrap()
        };
        assert_eq!(
            f.app.clone().oneshot(stale(input)).await.unwrap().status(),
            412,
            "{endpoint}"
        );
        if input.get("scope").is_some() {
            let mut bad = input.clone();
            bad["scope"] = json!({"kind":"sections","section_ids":["missing"]});
            assert_eq!(
                f.app.clone().oneshot(stale(&bad)).await.unwrap().status(),
                404
            );
        }
        sqlx::query("UPDATE tts_models SET clone_enabled=0 WHERE id=?")
            .bind(model)
            .execute(&f.pool)
            .await
            .unwrap();
        for (target, code) in [
            (model, "CLONE_MODEL_UNAVAILABLE"),
            ("q", "REFERENCE_VOICE_INELIGIBLE"),
        ] {
            let mut data = input.clone();
            data["model_id"] = json!(target);
            let response = f.app.clone().oneshot(stale(&data)).await.unwrap();
            assert_eq!(response.status(), 422, "{endpoint} {target}");
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let error: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(error["error"]["code"], code);
        }
        sqlx::query("UPDATE tts_models SET clone_enabled=1 WHERE id=?")
            .bind(model)
            .execute(&f.pool)
            .await
            .unwrap();
    }
    let (status, d, _) = f.call("PUT", &defaults, &c, t, None, body.clone()).await;
    assert_eq!(status, 200, "{d}");
    assert!(d["preset_id"].is_null() && d["voice_key"].is_null());
    assert_eq!(d["reference_voice_name"], a["name"]);
    assert_eq!(d["clone_model"]["model_id"], model);
    let (status, job) = submit("personal-idem", body.clone()).await;
    assert_eq!(status, 201, "{job}");
    assert_eq!(job["voice_display_name"], a["name"]);
    assert!(job["preset_id"].is_null() && job["preset_name"].is_null());
    assert_eq!(
        submit("personal-idem", other.clone()).await.1["error"]["code"],
        "IDEMPOTENCY_KEY_REUSED"
    );
    let mut scope = batch_body;
    let (_, estimate, _) = f.call("POST", &preview, &c, t, None, scope.clone()).await;
    assert_eq!(estimate["already_queued"], 1, "{estimate}");
    scope["reference_voice_id"] = b["id"].clone();
    let (status, queued) = call(&f, &c, t, "POST", &batch, Some("personal-batch"), scope).await;
    assert_eq!(status, 201, "{queued}");
    assert_eq!(queued["queued"], 1);
    sqlx::query("UPDATE tts_presets SET enabled=1")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        f.call("PATCH", &edit, &c, t, None, json!({"clone_enabled":false}))
            .await
            .0,
        200
    );
    assert_eq!(submit("disabled-new", body.clone()).await.0, 422);
    assert_eq!(submit("disabled-old", mixed).await.0, 422);
    assert_eq!(submit("personal-idem", body).await.1, job);
    let mut worker = crate::tts::worker::Worker::new(f.pool.clone(), f.files.clone());
    worker.fake_enabled = true;
    let first = worker.claim().await.unwrap().unwrap();
    worker.execute(&first).await.unwrap();
    let (_, failed, _) = f
        .call("GET", &format!("/jobs/{first}"), &c, t, None, Value::Null)
        .await;
    assert_eq!(failed["status"], "failed");
    let (_, cleared, _) = f.call("PUT", &defaults, &c, t, None, preset).await;
    assert!(cleared["reference_voice_id"].is_null() && cleared["preset_id"].is_string());
}

#[tokio::test]
async fn factory_normalized_upload_enables_whole_section_generation_but_not_defaults() {
    use crate::tts::{catalog, factory::provider};
    let f = Fixture::new().await;
    let (session, admin) = f.login("admin", PASSWORD).await;
    let (user, c) = second_user(&f, &admin, session["csrf_token"].as_str().unwrap()).await;
    let t = user["csrf_token"].as_str().unwrap();
    let (book, section, preset) = generation_setup(&f, &c, t).await;
    let defaults = format!("/books/{book}/tts-defaults");
    let (status, previous, _) = f.call("PUT", &defaults, &c, t, None, preset).await;
    assert_eq!(status, 200);
    let (status, voice, _) = upload(
        &f,
        &c,
        t,
        multipart_body(
            "voice.wav",
            "audio/wav",
            &wav_bytes(24000, 3.5),
            "个人声音",
            "zh",
            Some("测试"),
        ),
    )
    .await;
    assert_eq!(status, 201);
    let mut tx = f.pool.begin().await.unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('factory','factory','Speech Factory','https://factory.invalid',zeroblob(32),1,100,300,1,1)").execute(&mut *tx).await.unwrap();
    catalog::upsert(&mut tx, "factory", provider::catalog())
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET clone_enabled=1,enabled=1 WHERE provider_id='factory'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let model: String =
        sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id='factory' LIMIT 1")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let owner: String = sqlx::query_scalar("SELECT owner_id FROM books WHERE id=?")
        .bind(&book)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(provider::read(
        &mut tx,
        &f.files,
        &owner,
        &model,
        voice["id"].as_str().unwrap(),
        1,
        None
    )
    .await
    .is_ok());
    tx.commit().await.unwrap();
    let selection = json!({"model_id":model,"reference_voice_id":voice["id"]});
    let batch = json!({"model_id":model,"reference_voice_id":voice["id"],"scope":{"kind":"book"},"skip_existing":false});
    // Public presets and book defaults remain closed to Factory private voices.
    let (status, body) = super::queue_contracts::call(
        &f,
        &c,
        t,
        "PUT",
        &defaults,
        Some("factory-closed"),
        selection.clone(),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(body["error"]["code"], "CLONE_MODEL_UNAVAILABLE");
    let (status, job) = super::queue_contracts::call(
        &f,
        &c,
        t,
        "POST",
        &format!("/sections/{section}/generate"),
        Some("factory-generate"),
        selection,
    )
    .await;
    assert_eq!(status, 201, "{job}");
    assert_eq!(job["options"], json!({"speed":1.0}));
    let job_id = job["id"].as_str().unwrap();
    let (status, canceled) = super::queue_contracts::call(
        &f,
        &c,
        t,
        "POST",
        &format!("/jobs/{job_id}/cancel"),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{canceled}");
    let (status, preview) = super::queue_contracts::call(
        &f,
        &c,
        t,
        "POST",
        &format!("/books/{book}/generate-batch/preview"),
        Some("factory-preview"),
        batch.clone(),
    )
    .await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["will_queue"], 1);
    let (status, submitted) = super::queue_contracts::call(
        &f,
        &c,
        t,
        "POST",
        &format!("/books/{book}/generate-batch"),
        Some("factory-batch"),
        batch,
    )
    .await;
    assert_eq!(status, 201, "{submitted}");
    assert_eq!(submitted["queued"], 1);
    let (_, current, _) = f.call("GET", &defaults, &c, t, None, Value::Null).await;
    assert_eq!(current["preset_id"], previous["preset_id"]);
    assert_eq!(
        f.call("GET", "/admin/tts/providers", &c, t, None, Value::Null)
            .await
            .0,
        403
    );
    let (_, list, _) = f
        .call("GET", "/tts/clone-models", &c, t, None, Value::Null)
        .await;
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model_id"] == model.as_str())
        .expect("granted Factory model appears in the owner clone list");
    assert_eq!(item["provider_kind"], "factory");
    assert_eq!(item["requires_transcript"], true);
    assert_eq!(item["option_schema"]["fields"][0]["key"], "speed");
    assert!(!list.to_string().contains("测试"));
    let csrf = session["csrf_token"].as_str().unwrap();
    assert_eq!(
        f.call(
            "POST",
            "/tts/demos",
            &admin,
            csrf,
            None,
            json!({"model_id":model,"voice_key":"default"})
        )
        .await
        .0,
        422
    );
    assert_eq!(
        f.call(
            "POST",
            &format!("/admin/tts/models/{model}/demo/regenerate"),
            &admin,
            csrf,
            None,
            Value::Null
        )
        .await
        .0,
        422
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE provider_id='factory'")
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        2
    );
}
