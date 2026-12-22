use super::*;
use crate::audio::{align, audio_timings::Span};
#[test]
fn real_alignment_evidence_excludes_interpolation_and_unrelated_words() {
    let tokens = vec![align::RecToken {
        text: "试".into(),
        start: 0.5,
        end: 1.,
    }];
    let result = align::align_cancellable_with_evidence(
        "测试苹果电脑",
        &tokens,
        None,
        2.,
        align::Limits::default(),
        || false,
    );
    assert_eq!(result.matched_anchors, 1);
    assert_eq!(result.spans.len(), 6);
    for text in ["zzzz unrelated", "。。。", ""] {
        let result = align::align_cancellable_with_evidence(
            "测试苹果电脑",
            &[align::RecToken {
                text: text.into(),
                start: 0.,
                end: 1.,
            }],
            None,
            2.,
            align::Limits::default(),
            || false,
        );
        assert_eq!(result.matched_anchors, 0);
        assert_eq!(
            result.spans.len(),
            6,
            "compatibility interpolation remains available, but is never evidence"
        );
    }
}
#[test]
fn zero_duration_maps_legacy_absence_and_edge_discrepancy_stay_distinct() {
    let zero = Span::new(0, 1, 0., 0.);
    let spoken = Span::new(1, 4, 0., 1.02);
    assert_eq!(
        openai::windows(&[zero.clone(), spoken.clone()], 1., 30.).unwrap(),
        vec![(0., 1.02, 0., 1.02)]
    );
    assert!(openai::windows(&[zero], 1., 30.).is_err());
    assert!(openai::windows(&[], openai::MAX_AUDIO_SECONDS + 1., 30.).is_err());
    let raw = r#"[{"start_char":0,"end_char":1,"start_ms":0,"end_ms":0},{"start_char":1,"end_char":4,"start_ms":0,"end_ms":1020}]"#;
    let chunks = crate::audio::alignment::recognition_chunks("合成正文", raw).unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].start, chunks[0].end);
    for absent in ["[]", "null"] {
        assert!(
            crate::audio::alignment::recognition_chunks("合成正文", absent)
                .unwrap()
                .is_empty()
        );
    }
    for invalid in [
        "{}",
        r#"[{"start_char":1,"end_char":4,"start_ms":0,"end_ms":1020}]"#,
        r#"[{"start_char":0,"end_char":4,"start_ms":1,"end_ms":1020}]"#,
    ] {
        assert!(
            crate::audio::alignment::recognition_chunks("合成正文", invalid).is_err(),
            "{invalid}"
        );
    }
}
#[tokio::test]
async fn empty_decoded_pcm_never_becomes_an_upload() {
    let sample = std::fs::File::open("/usr/share/taleshelf/stt-probe.wav").unwrap();
    assert_eq!(
        openai::wav(sample, 10., 1.).await.unwrap_err(),
        "empty audio window"
    );
    let bytes = std::fs::read("/usr/share/taleshelf/stt-probe.wav").unwrap();
    let duration = openai::pcm_duration(&bytes).unwrap();
    assert!(duration > 4. && duration <= 6.);
}
#[test]
fn aggregate_allowance_is_proportional_and_bounded_across_individually_valid_slices() {
    let token = align::RecToken {
        text: "合".into(),
        start: 0.,
        end: 0.01,
    };
    let slice = vec![token; 1200];
    let mut allowance = openai::JobAllowance::new(60.);
    allowance.charge(100_000, &slice).unwrap();
    allowance.charge(100_000, &slice).unwrap();
    assert_eq!(
        allowance.charge(100_000, &slice).unwrap_err(),
        "stt response limit"
    );
    let mut allowance = openai::JobAllowance::new(1.);
    assert!(allowance.charge(2 * 1024 * 1024, &[]).is_err());
}
#[test]
fn credential_keep_requires_same_normalized_origin() {
    assert!(same_origin(
        "HTTP://stt.example.invalid:80/v1/audio/transcriptions",
        "http://stt.example.invalid/v1/audio/transcriptions"
    ));
    for target in [
        "https://stt.example.invalid/v1/audio/transcriptions",
        "http://stt.example.invalid:8877/v1/audio/transcriptions",
        "http://another.example.invalid/v1/audio/transcriptions",
    ] {
        let old = Config {
            credential_id: None,
            view: View {
                generation_quality: false,
                enabled: true,
                endpoint_url: "http://stt.example.invalid/v1/audio/transcriptions".into(),
                model: "fixture".into(),
                has_api_key: true,
                segment_max_seconds: 30,
                timeout_seconds: 300,
                health_status: "ok".into(),
                last_checked_at_ms: None,
                last_latency_ms: None,
                last_observation_id: None,
                last_test_at_ms: None,
                last_test_result: None,
                version: 1,
            },
            envelope: Some(vec![1]),
        };
        let edit:Edit=serde_json::from_value(serde_json::json!({"enabled":true,"endpoint_url":target,"model":"fixture","api_key_action":"keep","segment_max_seconds":30,"timeout_seconds":300})).unwrap();
        assert!(matches!(
            edit.apply(&old),
            Err("stt credential decision required")
        ));
        let clear:Edit=serde_json::from_value(serde_json::json!({"enabled":true,"endpoint_url":target,"model":"fixture","api_key_action":"clear","segment_max_seconds":30,"timeout_seconds":300})).unwrap();
        assert!(clear.apply(&old).unwrap().envelope.is_none());
    }
}
#[tokio::test]
async fn authentication_hold_only_clears_for_a_successful_saved_probe() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    sqlx::query("UPDATE stt_settings SET health_status='auth_failed',auth_failed_at_ms=0")
        .execute(&mut *c)
        .await
        .unwrap();
    for (time, status, saved) in [(1, "offline", true), (2, "error", true), (3, "ok", false)] {
        observe(&mut c, 1, time, status, 10, saved).await.unwrap();
        assert_eq!(
            Config::load(&mut c).await.unwrap().view.health_status,
            "auth_failed"
        );
    }
    observe(&mut c, 1, 4, "ok", 10, true).await.unwrap();
    assert_eq!(Config::load(&mut c).await.unwrap().view.health_status, "ok");
    assert!(!observe(&mut c, 1, 3, "auth_failed", 10, true)
        .await
        .unwrap());
    assert_eq!(Config::load(&mut c).await.unwrap().view.health_status, "ok");
}
#[test]
fn endpoint_safety_preserves_lan_and_blocks_credentials_metadata_and_loopback() {
    for host in [
        "127.1",
        "127.0.0.1",
        "2130706433",
        "0x7f000001",
        "[::1]",
        "[::ffff:127.0.0.1]",
        "169.254.169.254",
        "100.100.100.200",
        "[fd00:ec2::254]",
        "localhost",
        "localhost.",
        "app.localhost",
        "metadata.google.internal",
        "0.0.0.0",
        "224.0.0.1",
    ] {
        assert!(
            endpoint(&format!("http://{host}/v1/audio/transcriptions")).is_err(),
            "{host}"
        );
    }
    let mut with_login = reqwest::Url::parse("http://10.0.0.1/v1/audio/transcriptions").unwrap();
    with_login.set_username("example").unwrap();
    with_login.set_password(Some("invalid")).unwrap();
    for url in [
        "file:///v1/audio/transcriptions",
        with_login.as_str(),
        "http://10.0.0.1/v1/audio/transcriptions?key=private",
        "http://10.0.0.1/v1/audio/transcriptions#key",
        "http://10.0.0.1/transcribe",
    ] {
        assert!(endpoint(url).is_err());
    }
    for host in [
        "10.44.44.2:8877",
        "192.168.1.2:8877",
        "stt.example.invalid:8877",
        "mock-tts:8101",
        "[fd00::1]:8877",
        "api.example.com",
    ] {
        assert!(
            endpoint(&format!("http://{host}/v1/audio/transcriptions")).is_ok(),
            "{host}"
        );
    }
}
#[tokio::test]
async fn dns_names_cannot_bypass_loopback_safety() {
    let u = reqwest::Url::parse("http://localhost/v1/audio/transcriptions").unwrap();
    assert!(client(&u, 15).await.is_err());
}
#[test]
fn provider_formats_silence_bad_points_and_missing_chinese_units() {
    for v in [
        serde_json::json!({"words":[{"word":"试","start":0.5,"end":1.}]}),
        serde_json::json!({"segments":[{"words":[{"word":"试","text":"试","start":0.5,"end":1.}]}]}),
        serde_json::json!({"segments":[{"text":"试","start":0.5,"end":1.}]}),
    ] {
        let tokens = openai::parse(&serde_json::to_vec(&v).unwrap(), 2.).unwrap();
        let aligned = align::align(
            "测试苹果电脑",
            &tokens,
            Some(&[Span::new(0, 6, 0., 2.)]),
            2.,
            align::Limits::default(),
        );
        assert_eq!(aligned.len(), 6);
        assert_eq!(aligned.first().unwrap().lower(), 0);
        assert_eq!(aligned.last().unwrap().upper(), 6);
        assert!(aligned.windows(2).all(|w| w[0].start <= w[1].start));
    }
    for v in [r#"{"words":[]}"#, r#"{"segments":[]}"#] {
        assert!(openai::parse(v.as_bytes(), 30.).unwrap().is_empty());
    }
    for v in [
        r#"{}"#,
        r#"{"words":[{"word":"x","start":-1,"end":2}]}"#,
        r#"{"words":[{"word":"x","start":0,"end":999}]}"#,
        r#"{"words":"private"}"#,
    ] {
        assert!(openai::parse(v.as_bytes(), 30.).is_err());
    }
}
#[test]
fn silent_segment_shape_is_an_empty_window_but_malformed_shapes_stay_invalid() {
    // 静音窗口也可能返回 HTTP 200，正文与词列表都为空。
    let body = r#"{"text":"","segments":[{"start":0.0,"end":1.528,"text":"","words":[]}],"language":"zh"}"#;
    assert!(openai::parse(body.as_bytes(), 1.528).unwrap().is_empty());
    // The same window without a top-level text field is the same empty window.
    assert!(openai::parse(
        br#"{"segments":[{"start":0.0,"end":1.528,"text":"","words":[]}]}"#,
        1.528
    )
    .unwrap()
    .is_empty());
    // Mixed windows keep only the segments that carry words.
    let mixed = r#"{"text":"","segments":[{"start":0.0,"end":0.5,"text":"","words":[]},{"start":0.5,"end":1.0,"words":[{"word":"试","start":0.5,"end":1.0}]}]}"#;
    let tokens = openai::parse(mixed.as_bytes(), 2.).unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].text, "试");
    // Genuinely malformed shapes still fail: missing `words` field, wrong
    // types, non-JSON, and top-level text contradicting the silent segments.
    for v in [
        "not json",
        r#"{"text":"","segments":[{"start":0,"end":1,"text":""}]}"#,
        r#"{"text":"","segments":[{"start":0,"end":1,"text":"","words":"private"}]}"#,
        r#"{"text":"","segments":[{"start":0,"end":1,"text":5,"words":[]}]}"#,
        r#"{"text":"","segments":"private"}"#,
        r#"{"text":"","segments":[{}]}"#,
        r#"{"text":"hello","segments":[{"start":0,"end":1,"text":"","words":[]}]}"#,
    ] {
        assert!(openai::parse(v.as_bytes(), 30.).is_err(), "{v}");
    }
}
#[test]
fn bounded_windows_preserve_chunk_edges_and_offset_ownership() {
    let windows = openai::windows(
        &[Span::new(0, 3, 0., 15.), Span::new(3, 6, 15., 85.)],
        85.,
        30.,
    )
    .unwrap();
    assert_eq!(windows[0], (0., 15., 0., 15.));
    assert_eq!(windows[1].0, 15.);
    assert!((windows[1].1 - 44.8).abs() < 1e-9);
    assert_eq!(windows[1].2, 15.);
    assert_eq!(windows[1].3, 44.6);
    assert_eq!(windows.last().unwrap().1, 85.);
    for &(start, end, core_start, core_end) in &windows {
        assert!(end - start <= 30.00001);
        assert!(start <= core_start && core_start < core_end && core_end <= end);
    }
    assert!(windows.windows(2).all(|w| w[0].3 == w[1].2));
    assert!(openai::windows(&[], f64::INFINITY, 30.).is_err());
}
#[tokio::test]
async fn ffmpeg_wav_is_mono_16khz_pcm_and_bounded() {
    let audio = std::fs::File::open("/usr/share/taleshelf/stt-probe.wav").unwrap();
    let bytes = openai::wav(audio, 0., 1.).await.unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 16000);
    assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
    assert!(bytes.len() > 32000 && bytes.len() < 32200);
}
#[test]
fn stt_envelope_uses_active_key_and_old_key_survives_rotation() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ring");
    let write = |active| {
        let v = serde_json::json!({"schema_version":1,"active_version":active,"keys":{"1":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","2":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="}});
        std::fs::write(&path, v.to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    write(1);
    let first = MasterKeyRing::load(&path).unwrap();
    let id = uuid::Uuid::parse_str(ID).unwrap();
    let bytes = secrets::encrypt(&first, id, "stt", "synthetic-secret").unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-secret"));
    write(2);
    let rotated = MasterKeyRing::load(&path).unwrap();
    let clear = secrets::decrypt(&rotated, id, "stt", &bytes).unwrap();
    assert_eq!(clear.as_str(), "synthetic-secret");
    let rewrapped = secrets::encrypt(&rotated, id, "stt", &clear).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&rewrapped).unwrap();
    assert_eq!(value["key_version"], 2);
    assert!(secrets::decrypt(&rotated, uuid::Uuid::new_v4(), "stt", &rewrapped).is_err());
}
#[tokio::test]
async fn master_rotation_scans_stt_and_tts_atomically() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ring");
    let db = dir.path().join("test.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let write = |active| {
        std::fs::write(&path,serde_json::json!({"schema_version":1,"active_version":active,"keys":{"1":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=","2":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="}}).to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    write(1);
    let old = MasterKeyRing::load(&path).unwrap();
    let id = uuid::Uuid::new_v4();
    let tts = secrets::encrypt(&old, id, "fake", "synthetic-tts-key").unwrap();
    let stt = secrets::encrypt(
        &old,
        uuid::Uuid::parse_str(ID).unwrap(),
        "stt",
        "synthetic-stt-key",
    )
    .unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,secret_envelope,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','synthetic','internal:',?,1,100,60,1,1)").bind(id.to_string()).bind(&tts).execute(&pool).await.unwrap();
    sqlx::query("UPDATE stt_settings SET secret_envelope=?")
        .bind(&stt)
        .execute(&pool)
        .await
        .unwrap();
    write(2);
    let new = MasterKeyRing::load(&path).unwrap();
    sqlx::query("UPDATE stt_settings SET secret_envelope=x'00'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(routes::rewrap_with_ring(&pool, &new).await.is_err());
    let unchanged: Vec<u8> = sqlx::query_scalar("SELECT secret_envelope FROM tts_providers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(unchanged, tts);
    sqlx::query("UPDATE stt_settings SET secret_envelope=?")
        .bind(stt)
        .execute(&pool)
        .await
        .unwrap();
    routes::rewrap_with_ring(&pool, &new).await.unwrap();
    for query in [
        "SELECT secret_envelope FROM stt_settings",
        "SELECT secret_envelope FROM tts_providers",
    ] {
        let bytes: Vec<u8> = sqlx::query_scalar(query).fetch_one(&pool).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["key_version"], 2);
    }
}

#[tokio::test]
async fn delayed_auth_rejection_outranks_failed_observations_but_not_newer_success_or_revision() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("auth.sqlite");
    crate::db::migrate(&db).await.unwrap();
    let pool = crate::db::open_checked(&db).await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    observe(&mut c, 1, 20, "offline", 1, true).await.unwrap();
    assert!(observe(&mut c, 1, 10, "auth_failed", 2, false)
        .await
        .unwrap());
    assert_eq!(
        Config::load(&mut c).await.unwrap().view.health_status,
        "auth_failed"
    );
    observe(&mut c, 1, 30, "error", 1, true).await.unwrap();
    assert_eq!(
        Config::load(&mut c).await.unwrap().view.health_status,
        "auth_failed"
    );
    // A successful saved test newer than the rejected request can release the
    // hold even if a still newer failed connectivity observation arrived first.
    observe(&mut c, 1, 25, "ok", 1, true).await.unwrap();
    assert_eq!(
        Config::load(&mut c).await.unwrap().view.health_status,
        "error"
    );
    assert!(!observe(&mut c, 1, 10, "auth_failed", 2, false)
        .await
        .unwrap());
    observe(&mut c, 1, 40, "ok", 1, true).await.unwrap();
    assert!(!observe(&mut c, 1, 35, "auth_failed", 2, false)
        .await
        .unwrap());
    sqlx::query("UPDATE stt_settings SET version=2,health_status='unknown',auth_failed_at_ms=NULL,last_successful_test_at_ms=NULL").execute(&mut *c).await.unwrap();
    assert!(!observe(&mut c, 1, 50, "auth_failed", 2, false)
        .await
        .unwrap());
    assert_eq!(
        Config::load(&mut c).await.unwrap().view.health_status,
        "unknown"
    );
}
