//! 模拟服务复现按需克隆的生命周期，在无网络条件下验证每个指纹仅注册一次、缓存命中不上传、
//! 指纹变化重新注册，以及并发首次使用时的串行处理和远端声音丢失后的自动恢复。
use super::*;
use crate::tts::worker::reference::content_hash;

const TEXT: &str = "合成测试内容";

async fn reference_hash(f: &Fixture, reference: &str) -> String {
    let row =
        sqlx::query("SELECT file_sha256,language,transcript FROM reference_voices WHERE id=?")
            .bind(reference)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    content_hash(
        row.get("file_sha256"),
        row.get("language"),
        row.get("transcript"),
    )
}

async fn bindings(f: &Fixture, reference: &str) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT remote_voice_id,remote_file_id FROM reference_voice_bindings WHERE reference_voice_id=? ORDER BY created_at_ms",
    )
    .bind(reference)
    .fetch_all(&f.w.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn content_hash_covers_audio_language_and_transcript() {
    let base = content_hash(&"a".repeat(64), "zh", "文本");
    assert_eq!(base.len(), 64);
    assert!(base.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(base, content_hash(&"a".repeat(64), "zh", "文本"));
    assert_ne!(base, content_hash(&"b".repeat(64), "zh", "文本"));
    assert_ne!(base, content_hash(&"a".repeat(64), "en", "文本"));
    assert_ne!(base, content_hash(&"a".repeat(64), "zh", "其他"));
}

#[tokio::test]
async fn six_chunk_job_uploads_once_then_every_chunk_reuses_the_binding() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5_000, "参考文本一", "合成参考甲").await;
    let hash = reference_hash(&f, &reference).await;
    // 600 chars at the fixture's 100-char chunks produce exactly six blocks.
    let id = f
        .add_with_reference(&TEXT.repeat(100), Some(&reference))
        .await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    assert_eq!(
        tts::adapters::fake::ensure_calls(&hash),
        1,
        "the first chunk registers the clone exactly once"
    );
    let rows = bindings(&f, &reference).await;
    assert_eq!(rows.len(), 1);
    let remote = rows[0].0.clone();
    assert_eq!(remote, format!("fake_ref_{}", &hash[..12]));
    assert_eq!(rows[0].1, None);
    // All six blocks synthesize with the remote voice, never the preset one.
    assert_eq!(tts::adapters::fake::voice_calls(&remote), 6);

    // The next section with the same reference hits the cache: zero uploads.
    let second = f
        .add_with_reference(&TEXT.repeat(35), Some(&reference))
        .await;
    f.run(&second).await;
    assert_eq!(f.status(&second).await, "completed");
    assert_eq!(tts::adapters::fake::ensure_calls(&hash), 1);
    assert_eq!(tts::adapters::fake::voice_calls(&remote), 9);
    assert_eq!(bindings(&f, &reference).await.len(), 1);

    // Changing the transcript changes the fingerprint: one new registration.
    sqlx::query("UPDATE reference_voices SET transcript=?,version=version+1 WHERE id=?")
        .bind("参考文本一改")
        .bind(&reference)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let changed = reference_hash(&f, &reference).await;
    assert_ne!(changed, hash);
    let third = f
        .add_with_reference(&TEXT.repeat(10), Some(&reference))
        .await;
    f.run(&third).await;
    assert_eq!(f.status(&third).await, "completed");
    assert_eq!(tts::adapters::fake::ensure_calls(&changed), 1);
    let rows = bindings(&f, &reference).await;
    assert_eq!(
        rows.len(),
        2,
        "the changed fingerprint adds a second binding"
    );
    assert!(rows.iter().any(|(id, _)| *id == remote));
}

#[tokio::test]
async fn concurrent_first_use_registers_only_once() {
    let f = Fixture::new().await;
    sqlx::query("UPDATE tts_providers SET max_concurrency=4")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let reference = f.add_reference(5_000, "参考文本二", "合成参考乙").await;
    let hash = reference_hash(&f, &reference).await;
    let first = f
        .add_with_reference(&TEXT.repeat(20), Some(&reference))
        .await;
    let second = f
        .add_with_reference(&TEXT.repeat(21), Some(&reference))
        .await;
    // Two slots claim the two jobs at the same time; the fake registration is
    // slow enough that an unserialized duplicate upload would be observable.
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..2 {
        let mut w = f.w.clone();
        w.id = uuid::Uuid::new_v4().to_string();
        tasks.spawn(async move {
            for _ in 0..2 {
                match w.claim().await.unwrap() {
                    Some(id) => w.execute(&id).await.unwrap(),
                    None => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                }
            }
        });
    }
    while let Some(r) = tasks.join_next().await {
        r.unwrap();
    }
    assert_eq!(f.status(&first).await, "completed");
    assert_eq!(f.status(&second).await, "completed");
    assert_eq!(
        tts::adapters::fake::ensure_calls(&hash),
        1,
        "concurrent first use must serialize into one registration"
    );
    assert_eq!(bindings(&f, &reference).await.len(), 1);
}

#[tokio::test]
async fn remote_voice_loss_invalidates_the_binding_and_retries_seamlessly() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5_000, "参考文本三", "合成参考丙").await;
    let hash = reference_hash(&f, &reference).await;
    let id = f
        .add_with_reference(
            &format!("[[fail:voice_gone]]{}", TEXT.repeat(20)),
            Some(&reference),
        )
        .await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    // First registration, one failed block, invalidation, re-registration.
    assert_eq!(tts::adapters::fake::ensure_calls(&hash), 2);
    let rows = bindings(&f, &reference).await;
    assert_eq!(rows.len(), 1, "the stale row is replaced, not duplicated");
    let rendition: i64 = sqlx::query_scalar("SELECT count(*) FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(rendition, 1);
}

#[tokio::test]
async fn enqueue_gate_rejects_ineligible_provider_combinations() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5_000, "", "合成参考丁").await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    for (kind, expected) in [
        ("minimax", "REFERENCE_VOICE_INELIGIBLE"),
        ("xai", "REFERENCE_VOICE_UNSUPPORTED"),
    ] {
        let provider = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,?,?, 'https://synthetic.invalid',1,100,60,1,1)")
            .bind(&provider)
            .bind(kind)
            .bind("合成来源")
            .execute(&mut *tx)
            .await
            .unwrap();
        let error = super::super::require_reference_for_provider(
            &mut tx, &f.user, &provider, "test", &reference,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code(), expected, "{kind}");
        assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    // The fake provider accepts the same 5 s reference (min 3 s).
    let name = super::super::require_reference_for_provider(
        &mut tx,
        &f.user,
        &f.provider,
        "test",
        &reference,
    )
    .await
    .unwrap();
    assert_eq!(name, "合成参考丁");
    // Another account's reference stays indistinguishable from a 404.
    assert!(super::super::require_reference_for_provider(
        &mut tx,
        "stranger",
        &f.provider,
        "test",
        &reference
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn persistent_remote_loss_fails_explicitly_with_the_provider_code() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5_000, "参考文本四", "合成参考戊").await;
    let hash = reference_hash(&f, &reference).await;
    let id = f
        .add_with_reference(
            &format!("[[fail:voice_gone_persistent]]{}", TEXT.repeat(20)),
            Some(&reference),
        )
        .await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "failed");
    // One registration, one invalidation, one re-registration, then a hard
    // stop: no infinite retry loop.
    assert_eq!(tts::adapters::fake::ensure_calls(&hash), 2);
    assert_eq!(bindings(&f, &reference).await.len(), 1);
    let row = sqlx::query("SELECT error_code,error_message FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(row.get::<&str, _>("error_code"), "VOICE_NOT_FOUND");
    assert!(row.get::<&str, _>("error_message").contains("7"));
}

#[tokio::test]
async fn non_voice_errors_never_trigger_a_reupload() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5_000, "参考文本五", "合成参考己").await;
    let hash = reference_hash(&f, &reference).await;
    let id = f
        .add_with_reference(
            &format!("[[fail:bad]]{}", TEXT.repeat(20)),
            Some(&reference),
        )
        .await;
    f.run(&id).await;
    // The ordinary bad-response retry path applies; the binding cache stays.
    assert_eq!(f.status(&id).await, "retry_wait");
    assert_eq!(tts::adapters::fake::ensure_calls(&hash), 1);
    assert_eq!(bindings(&f, &reference).await.len(), 1);
}

#[tokio::test]
async fn auth_and_offline_registration_failures_park_the_provider_and_job() {
    // a registration failure must update the provider health
    // (the stale-source guard needs the real provider version) and park the
    // job behind the health gate instead of looping through immediate claims.
    for (marker, health) in [
        ("[[fail:auth]]", "auth_failed"),
        ("[[fail:offline]]", "offline"),
    ] {
        let f = Fixture::new().await;
        let reference = f.add_reference(5_000, marker, "合成参考庚").await;
        let id = f
            .add_with_reference(&TEXT.repeat(10), Some(&reference))
            .await;
        f.run(&id).await;
        let status: String =
            sqlx::query_scalar("SELECT health_status FROM tts_providers WHERE id=?")
                .bind(&f.provider)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(status, health, "{marker}");
        // The job returns to the queue but the health gate blocks re-claim.
        assert_eq!(f.status(&id).await, "queued", "{marker}");
        assert!(f.w.claim().await.unwrap().is_none(), "{marker}");
        // Recovering the source lets the same job finish.
        sqlx::query("UPDATE reference_voices SET transcript='恢复文本' WHERE id=?")
            .bind(&reference)
            .execute(&f.w.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tts_providers SET health_status='ok' WHERE id=?")
            .bind(&f.provider)
            .execute(&f.w.pool)
            .await
            .unwrap();
        f.run(&id).await;
        assert_eq!(f.status(&id).await, "completed", "{marker}");
    }
}

#[tokio::test]
async fn rebind_budget_survives_lease_restart() {
    // the once-per-job self-heal is a persisted counter
    // (migration 0024), not an in-memory flag. A retry_wait re-claim that
    // meets another voice loss must fail explicitly without re-registering.
    let f = Fixture::new().await;
    let reference = f.add_reference(5_000, "参考文本辛", "合成参考辛").await;
    let hash = reference_hash(&f, &reference).await;
    // Chunk 0 (0..100) heals once; chunk 1 (100..200) fails with an ordinary
    // bad response, so the job parks in retry_wait after spending its single re-registration.
    let text = format!(
        "{}{}{}{}{}{}",
        "[[fail:voice_gone]]",
        TEXT.repeat(13),
        "合成测",
        "[[fail:bad]]",
        TEXT.repeat(14),
        "合成测试"
    );
    assert_eq!(text.chars().count(), 200);
    let section = f.section(&text).await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let id = admit(
        &mut tx,
        &f.user,
        &section,
        Generate {
            expected_version: None,
            preset_id: Some(f.model.clone()),
            model_id: String::new(),
            voice_key: String::new(),
            options: json!({}),
            options_supplied: false,
            reference_voice_id: Some(reference.clone()),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "retry_wait");
    let count: i64 = sqlx::query_scalar("SELECT reference_rebind_count FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(count, 1, "the first lease spent the single re-registration");
    // Rewrite chunk 1 (same span length) so the next lease meets a voice loss.
    let revision: String =
        sqlx::query_scalar("SELECT section_revision_id FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    let healed = format!(
        "{}{}{}{}{}{}",
        "[[fail:voice_gone]]",
        TEXT.repeat(13),
        "合成测",
        "[[fail:vng]]",
        TEXT.repeat(14),
        "合成测试"
    );
    assert_eq!(healed.chars().count(), 200);
    sqlx::query("UPDATE section_revisions SET text=? WHERE id=?")
        .bind(&healed)
        .bind(&revision)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let ensure_before = tts::adapters::fake::ensure_calls(&hash);
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "failed");
    let row = sqlx::query(
        "SELECT error_code,error_message,reference_rebind_count FROM tts_jobs WHERE id=?",
    )
    .bind(&id)
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(row.get::<&str, _>("error_code"), "VOICE_NOT_FOUND");
    assert!(row.get::<&str, _>("error_message").contains("9"));
    assert_eq!(row.get::<i64, _>("reference_rebind_count"), 1);
    assert_eq!(
        tts::adapters::fake::ensure_calls(&hash),
        ensure_before,
        "the restarted lease must not register again"
    );
}

#[tokio::test]
async fn only_the_unexpired_lease_owner_can_spend_the_rebind_budget() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5000, "租约测试", "合成测试").await;
    let id = f.add_with_reference(TEXT, Some(&reference)).await;
    let next = Worker::new(f.w.pool.clone(), f.w.files.clone());
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(id.as_str()));
    assert!(!next.claim_reference_rebind(&id, None).await.unwrap());
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    // The expired worker still matches lease_owner until recovery runs.
    assert!(!f.w.claim_reference_rebind(&id, None).await.unwrap());
    f.w.recover().await.unwrap();
    assert_eq!(next.claim().await.unwrap().as_deref(), Some(id.as_str()));
    assert!(!f.w.claim_reference_rebind(&id, None).await.unwrap());
    assert!(next.claim_reference_rebind(&id, None).await.unwrap());
    assert!(!next.claim_reference_rebind(&id, None).await.unwrap());
}

/// 插入指定类型的来源，包含一个可用模型、一个声音和一个已启用预设。与主样例相同，
/// 预设标识取模型标识。
async fn add_kind_provider(f: &Fixture, kind: &str) -> (String, String) {
    let provider = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,?,'合成来源','https://synthetic.invalid',1,100,60,1,1)")
        .bind(&provider)
        .bind(kind)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let model = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,enabled,capabilities_json,option_schema_json,default_options_json,present,created_at_ms,updated_at_ms) VALUES(?,?, 'synthetic-model','合成模型',1,?,?,?,1,1,1)")
        .bind(&model)
        .bind(&provider)
        .bind(r#"{"max_input_chars":5000,"count_rule":"chars","timestamps":"none","languages":["zh"]}"#)
        .bind(r#"{"fields":[]}"#)
        .bind("{}")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,present,updated_at_ms) VALUES(?,?,'','synthetic-voice','合成声音','builtin',1,1)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) VALUES(?,?,?,'synthetic-voice','{}',?,1,1,1)")
        .bind(&model)
        .bind(&provider)
        .bind("synthetic-model")
        .bind(format!("合成预设{provider}"))
        .execute(&f.w.pool)
        .await
        .unwrap();
    (provider, model)
}

#[tokio::test]
async fn batch_preview_enforces_provider_clone_policy() {
    // the batch preview/submit path checks the target
    // provider's clone policy, not just ownership.
    use crate::tts::queue::batches;
    let f = Fixture::new().await;
    f.section(TEXT).await;
    let reference = f.add_reference(5_000, "参考文本壬", "合成参考壬").await;
    for (kind, expected) in [
        ("xai", "REFERENCE_VOICE_UNSUPPORTED"),
        ("minimax", "REFERENCE_VOICE_INELIGIBLE"),
    ] {
        let (_provider, preset) = add_kind_provider(&f, kind).await;
        let input: batches::Input = serde_json::from_value(json!({
            "scope":{"kind":"book"},
            "skip_existing":true,
            "preset_id":preset,
            "reference_voice_id":reference,
        }))
        .unwrap();
        let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let error = batches::select(&mut tx, &f.user, &f.book, &input, false, None, None)
            .await
            .err()
            .unwrap();
        assert_eq!(error.code(), expected, "{kind}");
        assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
        tx.rollback().await.unwrap();
    }
    // The fake provider accepts the same 5 s reference (min 3 s).
    let input: batches::Input = serde_json::from_value(json!({
        "scope":{"kind":"book"},
        "skip_existing":true,
        "preset_id":f.model,
        "reference_voice_id":reference,
    }))
    .unwrap();
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(
        batches::select(&mut tx, &f.user, &f.book, &input, false, None, None)
            .await
            .is_ok()
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn synthesize_auth_and_rate_limit_failures_never_reupload() {
    // Round-2 review (Minor): once a binding exists, provider auth or rate
    // errors on synthesis must follow the ordinary park/retry paths and never
    // trigger a re-registration upload.
    for (round, (marker, status, code, health)) in [
        ("[[fail:auth]]", "queued", "AUTH", "auth_failed"),
        ("[[fail:429]]", "retry_wait", "RATE_LIMITED", "unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        let f = Fixture::new().await;
        // The fake-adapter counters are process-global and the fingerprint
        // covers the transcript: give each round its own voice.
        let transcript = format!("参考文本癸{round}");
        let reference = f.add_reference(5_000, &transcript, "合成参考癸").await;
        let hash = reference_hash(&f, &reference).await;
        // Establish the binding with a clean first job.
        let first = f
            .add_with_reference(&TEXT.repeat(10), Some(&reference))
            .await;
        f.run(&first).await;
        assert_eq!(f.status(&first).await, "completed", "{marker}");
        assert_eq!(tts::adapters::fake::ensure_calls(&hash), 1, "{marker}");
        // Now synthesis hits the injected provider error.
        let second = f
            .add_with_reference(&format!("{marker}{}", TEXT.repeat(10)), Some(&reference))
            .await;
        f.run(&second).await;
        assert_eq!(f.status(&second).await, status, "{marker}");
        let row = sqlx::query("SELECT error_code FROM tts_jobs WHERE id=?")
            .bind(&second)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(row.get::<&str, _>("error_code"), code, "{marker}");
        assert_eq!(
            tts::adapters::fake::ensure_calls(&hash),
            1,
            "{marker}: no re-upload on provider errors"
        );
        assert_eq!(bindings(&f, &reference).await.len(), 1, "{marker}");
        let provider: String =
            sqlx::query_scalar("SELECT health_status FROM tts_providers WHERE id=?")
                .bind(&f.provider)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(provider, health, "{marker}");
    }
}

async fn configure_voicestudio_qwen(f: &mut Fixture, base_url: &str) {
    let pool = &f.w.pool;
    // Old schema lacks de. A model-level override must not replace saved options.
    sqlx::query("UPDATE tts_providers SET kind='voicestudio',base_url=? WHERE id=?")
        .bind(base_url)
        .bind(&f.provider)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,default_options_json,created_at_ms,updated_at_ms) SELECT 'q',provider_id,'qwen3-tts','Qwen',capabilities_json,?,?,1,1 FROM tts_models WHERE id=?")
        .bind(json!(tts::adapters::voicestudio::options("legacy")).to_string()).bind(json!({"language":"en","speed":1.5}).to_string()).bind(&f.model).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) VALUES('q',?,'qwen3-tts','fake-low',?,'Qwen',1,1,1)").bind(&f.provider).bind(json!({"language":"zh"}).to_string()).execute(pool).await.unwrap();
    f.model = "q".into();
}

#[tokio::test]
async fn voicestudio_old_catalog_preset_and_job_replay_recheck_current_rules() {
    let mut f = Fixture::new().await;
    configure_voicestudio_qwen(&mut f, "http://127.0.0.1:1").await;
    let pool = &f.w.pool;
    let reference = f.add_reference(5000, "逐字稿", "合成参考").await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE tts_presets SET options_json=? WHERE id='q'")
        .bind(json!({"language":"zh","speed":0.85}).to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(tts::presets::resolve(&mut tx, "q", None).await.is_err());
    assert!(
        resolve_parameters(&mut tx, "q", "fake-low", &json!({"language":"de"}))
            .await
            .is_err()
    );
    sqlx::query("UPDATE tts_presets SET options_json=? WHERE id='q'")
        .bind(json!({"language":"zh","speed":1.0,"instructions":""}).to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let (_, _, saved, _) = tts::presets::resolve(&mut tx, "q", None).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap(),
        json!({"language":"zh"})
    );
    for language in ["de", "fr", "es", "it", "pt", "ru"] {
        let options = json!({"language":language});
        assert!(resolve_present(&mut tx, "q", "fake-low", &options)
            .await
            .is_ok());
        let error =
            tts::demo::enqueue_present(&mut tx, &f.user, "q", "fake-low", &options, None, false)
                .await
                .unwrap_err();
        assert_eq!(error.code(), "VALIDATION_FAILED");
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_demo_clips")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE tts_presets SET is_site_default=1, options_json=? WHERE id='q'")
        .bind(json!({"language":"yue"}).to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        tts::presets::resolve(&mut tx, "q", None)
            .await
            .err()
            .unwrap()
            .code(),
        "VALIDATION_FAILED"
    );
    // The invalid designation remains stored while the next usable preset
    // wins by rank. Disabling the alternatives leaves no effective default.
    sqlx::query("UPDATE tts_presets SET enabled=0 WHERE id!='q'")
        .execute(&mut *tx)
        .await
        .unwrap();
    for (id, rank, language) in [
        ("q-invalid", 0, "yue"),
        ("q-next", 1, "de"),
        ("q-later", 2, "zh"),
    ] {
        sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,sort_order,created_at_ms,updated_at_ms) VALUES(?,?,'qwen3-tts','fake-low',?,?,1,?,1,1)")
            .bind(id).bind(&f.provider).bind(json!({"language":language}).to_string())
            .bind(id).bind(rank).execute(&mut *tx).await.unwrap();
    }
    assert_eq!(
        tts::presets::effective_default(&mut tx)
            .await
            .unwrap()
            .unwrap()
            .get::<&str, _>("id"),
        "q-next"
    );
    sqlx::query("INSERT INTO book_tts_defaults (book_id,preset_id,updated_at_ms) VALUES(?,'q',1)")
        .bind(&f.book)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(tts::presets::owned_default(&mut tx, "q", &f.book)
        .await
        .unwrap()
        .is_null());
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT preset_id FROM book_tts_defaults WHERE book_id=?")
            .bind(&f.book)
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        "q"
    );
    sqlx::query("UPDATE tts_presets SET enabled=0 WHERE id IN ('q-next','q-later')")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(tts::presets::effective_default(&mut tx)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT options_json FROM tts_presets WHERE is_site_default=1"
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap(),
        json!({"language":"yue"}).to_string()
    );
    tx.rollback().await.unwrap();
    let a = f.add_with_reference(TEXT, Some(&reference)).await;
    let b = f.add_with_reference(TEXT, Some(&reference)).await;
    let c = f.add_with_reference(TEXT, Some(&reference)).await;
    sqlx::query("UPDATE tts_jobs SET options_json=? WHERE id=?")
        .bind(json!({"language":"yue"}).to_string())
        .bind(&a)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE reference_voices SET transcript=?")
        .bind(" \t　")
        .execute(pool)
        .await
        .unwrap();
    for (id, reason) in [(&a, "生成语言"), (&b, "逐字稿"), (&c, "远端档案")] {
        if id == &c {
            sqlx::query("UPDATE reference_voices SET transcript='逐字稿'")
                .execute(pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,engines_json,created_at_ms,last_used_at_ms) VALUES('binding',?,?,?,'remote',?,1,1)")
            .bind(&reference).bind(&f.provider).bind(reference_hash(&f,&reference).await).bind(json!(["voxcpm2"]).to_string()).execute(pool).await.unwrap();
        }
        f.run(id).await;
        let row = sqlx::query("SELECT status,error_code,error_message FROM tts_jobs WHERE id=?")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(row.get::<&str, _>("status"), "failed");
        assert_eq!(row.get::<&str, _>("error_code"), "INVALID_REQUEST");
        assert!(row.get::<&str, _>("error_message").contains(reason));
        let mut tx = pool.begin().await.unwrap();
        assert_eq!(
            apply_control(&mut tx, &f.user, id, "retry")
                .await
                .unwrap_err()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}

#[tokio::test]
async fn delayed_loss_preserves_replacement_and_rechecks_engine_and_fingerprint() {
    for scenario in ["same-id", "new-id", "denied", "edited"] {
        let f = Fixture::new().await;
        let reference = f.add_reference(5000, scenario, "合成测试").await;
        let hash = reference_hash(&f, &reference).await;
        let old = format!("fake_ref_{}", &hash[..12]);
        let job = f
            .add_with_reference("[[fail:voice_gone]]", Some(&reference))
            .await;
        // Deterministic interleaving: install the other worker's replacement
        // after the failed dispatch, at the persisted rebind claim.
        let pool = &f.w.pool;
        let replacement = match scenario {
            "same-id" => "UPDATE reference_voice_bindings SET id='new';",
            "new-id" => {
                "UPDATE reference_voice_bindings SET id='new',remote_voice_id='new-remote';"
            }
            "denied" => "UPDATE reference_voice_bindings SET id='new',engines_json='[]';",
            _ => {
                sqlx::query("UPDATE reference_voices SET transcript='changed while synthesizing'")
                    .execute(pool)
                    .await
                    .unwrap();
                let changed = reference_hash(&f, &reference).await;
                sqlx::query("UPDATE reference_voices SET transcript='edited'")
                    .execute(pool)
                    .await
                    .unwrap();
                sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,engines_json,created_at_ms,last_used_at_ms) VALUES('new',?,?,?,'edited-remote','[]',1,1)")
                    .bind(&reference).bind(&f.provider).bind(&changed).execute(pool).await.unwrap();
                "UPDATE reference_voices SET transcript='changed while synthesizing';"
            }
        };
        sqlx::query(&format!("CREATE TRIGGER replace_after_dispatch AFTER UPDATE OF reference_rebind_count ON tts_jobs BEGIN {replacement} END"))
            .execute(pool).await.unwrap();
        f.run(&job).await;
        assert_eq!(tts::adapters::fake::ensure_calls(&hash), 1);
        assert_eq!(
            tts::adapters::fake::voice_calls(&old),
            if scenario == "same-id" { 2 } else { 1 }
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM reference_voice_bindings WHERE id='new'"
            )
            .fetch_one(pool)
            .await
            .unwrap(),
            1
        );
        let row = sqlx::query("SELECT status,error_code,reference_rebind_count FROM tts_jobs")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(row.get::<i64, _>("reference_rebind_count"), 1);
        match scenario {
            "same-id" => assert_eq!(row.get::<&str, _>("status"), "completed"),
            "new-id" => {
                // The marker fails once per remote ID. The second failure
                // must terminate without another rebind.
                assert_eq!(tts::adapters::fake::voice_calls("new-remote"), 1);
                assert_eq!(row.get::<&str, _>("error_code"), "VOICE_NOT_FOUND");
            }
            _ => {
                assert_eq!(row.get::<&str, _>("error_code"), "INVALID_REQUEST");
                assert_eq!(tts::adapters::fake::voice_calls("edited-remote"), 0);
                if scenario == "edited" {
                    assert_eq!(
                        tts::adapters::fake::ensure_calls(&reference_hash(&f, &reference).await),
                        0
                    );
                    assert_eq!(bindings(&f, &reference).await.len(), 2);
                }
            }
        }
    }
}

#[tokio::test]
async fn voicestudio_quarantines_a_returned_id_that_loses_the_binding_conflict() {
    assert_voicestudio_allocation_stays_private(false).await;
}

#[tokio::test]
async fn voicestudio_quarantines_a_returned_id_after_force_delete_during_post() {
    assert_voicestudio_allocation_stays_private(true).await;
}

async fn assert_voicestudio_allocation_stays_private(force_delete: bool) {
    use super::fixes::Http;
    use crate::tts::{registry, ProviderCtx, ProviderKind};
    use std::time::Duration;
    use tokio::sync::Notify;

    let mut f = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = reqwest::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    configure_voicestudio_qwen(&mut f, base.as_str()).await;
    let mut api = Http::new(&f).await;
    let pool = &f.w.pool;
    let reference = f.add_reference(5000, "逐字稿", "合成测试").await;
    let job = f.add_with_reference(TEXT, Some(&reference)).await;
    let ordinary = f.add(TEXT).await;
    let section = f.section(TEXT).await;
    let (other, _) = add_kind_provider(&f, "voicestudio").await;
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,updated_at_ms) VALUES('manual',?,'qwen3-tts',' FAKE-LOW ','合成','manual',1)").bind(&f.provider).execute(pool).await.unwrap();
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(job.as_str()));
    let row = sqlx::query("SELECT * FROM tts_jobs WHERE id=?")
        .bind(&job)
        .fetch_one(pool)
        .await
        .unwrap();

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let app = axum::Router::new().route(
        "/profiles",
        axum::routing::post({
            let entered = entered.clone();
            let release = release.clone();
            move |body: axum::body::Bytes| async move {
                assert!(!body.is_empty());
                entered.notify_one();
                release.notified().await;
                axum::Json(json!({"id":"fake-low","engines":["qwen3-tts"]}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let adapter = registry::adapter(ProviderKind::VoiceStudio).unwrap();
    let http = registry::http_client(10).unwrap();
    let secret = zeroize::Zeroizing::new("synthetic".to_owned());
    let ctx = ProviderCtx {
        base_url: &base,
        secret: Some(&secret),
        settings: &json!({}),
        http: &http,
    };
    let change_during_post = async {
        tokio::time::timeout(Duration::from_secs(10), entered.notified())
            .await
            .expect("worker did not POST a profile");
        if force_delete {
            let path = format!("/reference-voices/{reference}");
            let (status, _) = api.call("DELETE", &path, None, Value::Null).await;
            assert_eq!(status, StatusCode::CONFLICT);
            let (status, body) = api
                .call("DELETE", &format!("{path}?force=true"), None, Value::Null)
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        } else {
            sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,created_at_ms,last_used_at_ms) VALUES('winner',?,?,?,'winning-remote',1,1)")
                .bind(&reference).bind(&f.provider).bind(reference_hash(&f, &reference).await)
                .execute(pool).await.unwrap();
        }
        release.notify_one();
    };
    let (result, ()) = tokio::join!(
        f.w.ensure_reference_binding(&row, &adapter, &ctx, &reference, None, None),
        change_during_post,
    );
    server.abort();
    if force_delete {
        assert!(result.is_err());
        assert!(bindings(&f, &reference).await.is_empty());
    } else {
        assert!(result.is_ok());
        assert_eq!(
            bindings(&f, &reference).await,
            vec![("winning-remote".into(), None)]
        );
    }

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(
        tts::catalog::private_voice(&mut tx, &f.provider, " FAKE-LOW ")
            .await
            .unwrap()
    );
    assert!(!tts::catalog::private_voice(&mut tx, &other, "fake-low")
        .await
        .unwrap());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_voices WHERE provider_id=? AND lower(trim(voice_key))='fake-low'")
            .bind(&f.provider).fetch_one(&mut *tx).await.unwrap(),
        0,
        "quarantine removes global and model-specific cached rows immediately"
    );
    // Simulate a later discovery of the same opaque ID with a public name.
    let mut catalog = tts::adapters::fake::catalog();
    catalog.models[0].model_key = "qwen3-tts".into();
    let profile = catalog
        .voices
        .iter_mut()
        .find(|v| v.voice_key == "fake-low")
        .unwrap();
    profile.display_name = "Renamed voice".into();
    profile.kind = tts::VoiceKind::Profile;
    catalog.profiles.push(tts::adapters::voicestudio::Profile {
        id: "fake-low".into(),
        reserved: false,
        engines: None,
        checked_at_ms: crate::auth::now_ms(),
    });
    tts::catalog::upsert(&mut tx, &f.provider, catalog)
        .await
        .unwrap();
    assert!(resolve_present(&mut tx, &f.model, "fake-high", &json!({}))
        .await
        .is_ok());
    assert!(admit(
        &mut tx,
        &f.user,
        &section,
        Generate {
            expected_version: None,
            preset_id: Some(f.model.clone()),
            model_id: String::new(),
            voice_key: String::new(),
            options: json!({}),
            options_supplied: false,
            reference_voice_id: None,
        },
    )
    .await
    .is_err());
    tx.commit().await.unwrap();
    let (status, body) = api
        .call(
            "POST",
            &format!("/admin/tts/providers/{}/voices", f.provider),
            None,
            json!({"voice_key":"FAKE-LOW","display_name":"Shared attempt"}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    f.control(&job, "cancel").await;
    f.w.execute(&job).await.unwrap();
    if !force_delete {
        // Replay a job whose synthesis finished before quarantine, with final
        // publication still pending. The other test reaches the synthesis guard.
        let mp3 = tokio::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-f",
                "mp3",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(mp3.status.success());
        let path = format!("audio/tmp-jobs/{ordinary}/0.mp3");
        f.w.files.write_atomic(&path, &mp3.stdout).unwrap();
        sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path,duration_ms) VALUES(?,0,0,?,'done',?,1000)")
            .bind(&ordinary).bind(TEXT.chars().count() as i64).bind(path)
            .execute(pool).await.unwrap();
        sqlx::query(
            "UPDATE tts_jobs SET chunks_total=1,chunks_done=1,chars_done=chars_total WHERE id=?",
        )
        .bind(&ordinary)
        .execute(pool)
        .await
        .unwrap();
    }
    f.run(&ordinary).await;
    let blocked =
        sqlx::query("SELECT status,error_message,result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(&ordinary)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(blocked.get::<&str, _>("status"), "failed");
    assert_eq!(
        blocked.get::<&str, _>("error_message"),
        tts::catalog::PRIVATE_VOICE
    );
    assert!(blocked
        .get::<Option<&str>, _>("result_rendition_id")
        .is_none());
    let (status, body) = api
        .call(
            "DELETE",
            &format!("/admin/tts/providers/{}", f.provider),
            Some("\"1\""),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM tts_private_voice_ids WHERE provider_id=?"
        )
        .bind(&f.provider)
        .fetch_one(pool)
        .await
        .unwrap(),
        0
    );
}

#[tokio::test]
async fn voicestudio_binding_revokes_cached_ordinary_selection_and_queued_work() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5000, "测试", "合成").await;
    let pool = &f.w.pool;
    sqlx::query("UPDATE tts_providers SET kind='voicestudio',base_url='http://127.0.0.1:1'")
        .execute(pool)
        .await
        .unwrap();
    let job = f.add(TEXT).await;
    let (other, _) = add_kind_provider(&f, "voicestudio").await;
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,updated_at_ms) VALUES('manual',?,'fake-fast','FAKE-LOW','合成','manual',1)").bind(&f.provider).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,created_at_ms,last_used_at_ms) VALUES('opaque',?,?,?,'fake-low',1,1)")
        .bind(&reference).bind(&f.provider).bind(reference_hash(&f,&reference).await).execute(pool).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    assert!(
        tts::catalog::private_voice(&mut tx, &f.provider, " FAKE-LOW ")
            .await
            .unwrap()
    );
    assert!(!tts::catalog::private_voice(&mut tx, &other, "fake-low")
        .await
        .unwrap());
    // A renamed opaque profile is private even when discovery began before
    // the binding transaction. Stale and case-only aliases cannot overwrite
    // an exact newer observation. A later omitted list restores unknown.
    for (id, checked_at_ms, engines, expected) in [
        ("fake-low", 5, Some(vec![]), Some("[]")),
        ("fake-low", 4, None, Some("[]")),
        ("FAKE-LOW", 6, None, Some("[]")),
        ("fake-low", 7, None, None),
    ] {
        let mut catalog = tts::adapters::fake::catalog();
        catalog.profiles.push(tts::adapters::voicestudio::Profile {
            id: id.into(),
            reserved: false,
            engines,
            checked_at_ms,
        });
        tts::catalog::upsert(&mut tx, &f.provider, catalog)
            .await
            .unwrap();
        let saved: Option<String> = sqlx::query_scalar(
            "SELECT engines_json FROM reference_voice_bindings WHERE id='opaque'",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(saved.as_deref(), expected);
    }
    assert!(tts::presets::resolve(&mut tx, &f.model, None)
        .await
        .is_err());
    assert!(
        resolve_parameters(&mut tx, &f.model, "FAKE-LOW", &json!({}))
            .await
            .is_err()
    );
    assert!(
        tts::demo::identity(&mut tx, &f.model, "fake-low", &json!({}))
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    f.run(&job).await;
    assert_eq!(f.status(&job).await, "failed");
    let mut tx = pool.begin().await.unwrap();
    assert!(apply_control(&mut tx, &f.user, &job, "retry")
        .await
        .is_err());
}

#[tokio::test]
async fn voicestudio_upgrade_hides_existing_bound_ids_and_preserves_unknown_engines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("upgrade.sqlite");
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let prefix = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            db::MIGRATOR
                .iter()
                .filter(|m| m.version <= 25)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prefix.run(&pool).await.unwrap();
    crate::auth::bootstrap_from_config(&pool, "synthetic-password")
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('p','voicestudio','合成','http://127.0.0.1:1',1,100,60,1,1),('other','fake','合成','http://127.0.0.1:1',1,100,60,1,1)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO reference_voices(id,owner_id,name,file_path,byte_size,file_sha256,duration_ms,created_at_ms,updated_at_ms) SELECT 'v',id,'合成','synthetic.wav',1,?,5000,1,1 FROM users").bind("a".repeat(64)).execute(&pool).await.unwrap();
    let wire_id = "\u{3000}opaque";
    sqlx::query("INSERT INTO reference_voice_bindings VALUES('b','v','p',?,?,NULL,1,1)")
        .bind("b".repeat(64))
        .bind(wire_id)
        .execute(&pool)
        .await
        .unwrap();
    for (id, provider, key, name, kind) in [
        ("a", "p", "opaque", "改名", "manual"),
        ("b", "p", wire_id, "改名", "manual"),
        ("c", "p", "\t OPAQUE \r", "改名", "manual"),
        ("d", "p", "ordinary", "普通", "profile"),
        ("e", "p", "\u{3000}TS_REF_key\t", "改名", "manual"),
        ("f", "p", " named ", "\u{3000}TS_REF_name\r", "profile"),
        ("g", "p", "\u{3000}NAMED", "改名", "manual"),
        ("h", "other", "opaque", "改名", "manual"),
        ("i", "other", "named", "\u{3000}TS_REF_name", "profile"),
        ("j", "p", "\u{3000}LATER\t", "改名", "manual"),
        ("k", "other", "\u{3000}LATER\t", "改名", "manual"),
    ] {
        sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,updated_at_ms) VALUES(?,?,?,?,?,1)")
            .bind(id).bind(provider).bind(key).bind(name).bind(kind)
            .execute(&pool).await.unwrap();
    }
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    for (id, provider) in [("other-binding", "other"), ("new-binding", "p")] {
        sqlx::query("INSERT INTO reference_voice_bindings(id,reference_voice_id,provider_id,content_hash,remote_voice_id,created_at_ms,last_used_at_ms) VALUES(?,'v',?,?,?,2,2)")
            .bind(id).bind(provider).bind("c".repeat(64)).bind(" \tlater\u{3000}")
            .execute(&pool).await.unwrap();
    }
    pool.close().await;
    db::migrate(&path).await.unwrap();
    let pool = db::open_checked(&path).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        sqlx::query_as::<_, (String, String)>(
            "SELECT provider_id,voice_key FROM tts_voices ORDER BY provider_id,voice_key"
        )
        .fetch_all(&mut *conn)
        .await
        .unwrap(),
        [
            ("other".to_owned(), "named".to_owned()),
            ("other".to_owned(), "opaque".to_owned()),
            ("other".to_owned(), "\u{3000}LATER\t".to_owned()),
            ("p".to_owned(), "ordinary".to_owned()),
        ]
    );
    for key in [wire_id, "opaque", " \tOPAQUE\r", "named", "later"] {
        assert!(tts::catalog::private_voice(&mut conn, "p", key)
            .await
            .unwrap());
        assert!(!tts::catalog::private_voice(&mut conn, "other", key)
            .await
            .unwrap());
    }
    let binding: (String, Option<String>) = sqlx::query_as(
        "SELECT remote_voice_id,engines_json FROM reference_voice_bindings WHERE id='b'",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(binding, (wire_id.into(), None));
}

#[tokio::test]
async fn reference_runtime_rename_and_content_change() {
    let f = Fixture::new().await;
    let pool = &f.w.pool;
    let reference = f.add_reference(5000, "改名前逐字稿", "原名").await;
    let id = f
        .add_with_reference(&TEXT.repeat(36), Some(&reference))
        .await;
    f.control(&id, "pause").await;
    sqlx::query("UPDATE reference_voices SET name='改名',version=version+1")
        .execute(pool)
        .await
        .unwrap();
    f.control(&id, "resume").await;
    sqlx::query("CREATE TRIGGER rename_during_job AFTER UPDATE OF chunks_done ON tts_jobs BEGIN UPDATE reference_voices SET name='再次改名',version=version+1; END").execute(pool).await.unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT reference_voice_name FROM audio_renditions")
            .fetch_one(pool)
            .await
            .unwrap(),
        "原名"
    );
    let second = f
        .add_with_reference(&TEXT.repeat(36), Some(&reference))
        .await;
    sqlx::query("CREATE TRIGGER edit_during_job AFTER UPDATE OF chunks_done ON tts_jobs BEGIN UPDATE reference_voices SET language='en',version=version+1; END").execute(pool).await.unwrap();
    f.run(&second).await;
    assert_eq!(f.status(&second).await, "failed");
    let mut c = pool.acquire().await.unwrap();
    assert_eq!(
        apply_control(&mut c, &f.user, &second, "retry")
            .await
            .unwrap_err()
            .code(),
        "REFERENCE_VOICE_CHANGED"
    );
    sqlx::query("DELETE FROM reference_voices")
        .execute(&mut *c)
        .await
        .unwrap();
    assert_eq!(
        apply_control(&mut c, &f.user, &second, "retry")
            .await
            .unwrap_err()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn reference_runtime_qwen_can_retry_after_transcript_fix() {
    let mut f = Fixture::new().await;
    configure_voicestudio_qwen(&mut f, "http://127.0.0.1:1").await;
    let reference = f.add_reference(5000, "原稿", "合成参考").await;
    let id = f.add_with_reference(TEXT, Some(&reference)).await;
    sqlx::query("UPDATE reference_voices SET transcript='',version=version+1")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    let mut c = f.w.pool.acquire().await.unwrap();
    assert_eq!(
        apply_control(&mut c, &f.user, &id, "retry")
            .await
            .unwrap_err()
            .code(),
        "REFERENCE_VOICE_INELIGIBLE"
    );
    sqlx::query("UPDATE reference_voices SET transcript='补齐',version=version+1")
        .execute(&mut *c)
        .await
        .unwrap();
    apply_control(&mut c, &f.user, &id, "retry").await.unwrap();
}

#[tokio::test]
async fn reference_runtime_db_error_is_retryable() {
    let f = Fixture::new().await;
    let reference = f.add_reference(5000, "故障逐字稿", "合成参考").await;
    let id = f.add_with_reference(TEXT, Some(&reference)).await;
    sqlx::query("ALTER TABLE tts_presets RENAME TO inaccessible")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "retry_wait");
}

#[tokio::test]
async fn reference_runtime_upgrade_27_preserves_snapshots_and_enforces_denials() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let prefix = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            db::MIGRATOR
                .iter()
                .filter(|m| m.version <= 27)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prefix.run(&pool).await.unwrap();
    crate::auth::bootstrap_from_config(&pool, "synthetic-password")
        .await
        .unwrap();
    sqlx::raw_sql("
    INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES('p','voicestudio','合成','http://127.0.0.1:1',1,100,60,1,1);
    INSERT INTO tts_models(id,provider_id,model_key,display_name,capabilities_json,option_schema_json,created_at_ms,updated_at_ms) VALUES('m','p','omnivoice','合成','{}','{}',1,1),('bad','p','unsupported','合成','{}','{}',1,1);
    INSERT INTO reference_voices(id,owner_id,name,file_path,byte_size,file_sha256,duration_ms,created_at_ms,updated_at_ms) SELECT 'v',id,'合成','synthetic.wav',1,hex(zeroblob(32)),5000,1,1 FROM users;
    INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) SELECT 'b',id,'书',1,1 FROM users;
    INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES('c','b','章',0,1,1);
    INSERT INTO book_tts_defaults(book_id,model_id,voice_key,reference_voice_id,updated_at_ms) VALUES('b','m','old','v',1);
    BEGIN;
    INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES('s','c',0,'节','r',1,1);
    INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) SELECT 'r','s',1,'文',1,hex(zeroblob(32)),'paste',id,1 FROM users;
    COMMIT;
    INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,options_json,status,queue_rank,created_at_ms,updated_at_ms,reference_voice_id,reference_voice_name)
    SELECT m.id,u.id,'section','b','s','r','p',m.model_key,'old','{}','paused',1,1,1,'v','原名' FROM users u CROSS JOIN tts_models m;
    ").execute(&pool).await.unwrap();
    db::MIGRATOR.run(&pool).await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    let u: String = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&mut *c)
        .await
        .unwrap();
    apply_control(&mut c, &u, "m", "resume").await.unwrap();
    apply_control(&mut c, &u, "m", "pause").await.unwrap();
    assert_eq!(
        apply_control(&mut c, &u, "bad", "resume")
            .await
            .unwrap_err()
            .code(),
        "REFERENCE_VOICE_UNSUPPORTED"
    );
    sqlx::query("UPDATE tts_models SET clone_enabled=0")
        .execute(&mut *c)
        .await
        .unwrap();
    assert_eq!(
        apply_control(&mut c, &u, "m", "resume")
            .await
            .unwrap_err()
            .code(),
        "CLONE_MODEL_UNAVAILABLE"
    );
    sqlx::query("DELETE FROM reference_voices")
        .execute(&mut *c)
        .await
        .unwrap();
    assert_eq!(
        apply_control(&mut c, &u, "m", "resume")
            .await
            .unwrap_err()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert!(sqlx::query_scalar::<_,bool>("SELECT model_id IS NULL AND voice_key IS NULL AND reference_voice_id IS NULL FROM book_tts_defaults").fetch_one(&mut *c).await.unwrap());
}

#[tokio::test]
async fn planner_cloud_omission_keeps_snapshot_and_legacy_identity() {
    let f = Fixture::new().await;
    let h = fixes::Http::new(&f).await;
    for kind in ["xai", "minimax"] {
        let (_, preset) = add_kind_provider(&f, kind).await;
        let section = f.section("云影轻摇，水面静了。").await;
        let path = format!("/sections/{section}/generate");
        let body = json!({"preset_id":preset});
        assert_eq!(
            h.planner_post(&path, &body, "reject-cloud", &["vs-zh-v1"])
                .await
                .0,
            422
        );
        let (code, v) = h
            .planner_post(&path, &body, &format!("cloud-{kind}"), &[])
            .await;
        assert_eq!(code, 201, "{v}");
        let id = v["id"].as_str().unwrap();
        let row=sqlx::query("SELECT options_json,planner_json,json_array(j.owner_id,j.section_revision_id,j.provider_id,p.kind,m.id,j.model_key,j.voice_key,j.reference_voice_id,j.options_json,v.id) AS legacy FROM tts_jobs j JOIN tts_providers p ON p.id=j.provider_id JOIN tts_models m ON m.provider_id=p.id JOIN tts_voices v ON v.provider_id=p.id WHERE j.id=?").bind(id).fetch_one(&f.w.pool).await.unwrap();
        assert_eq!(row.get::<&str, _>("options_json"), "{}");
        assert!(row.get::<Option<String>, _>("planner_json").is_none());
        let legacy = format!("{:x}", sha2::Sha256::digest(row.get::<&str, _>("legacy")));
        assert_eq!(
            quality::identity(&mut f.w.pool.acquire().await.unwrap(), id)
                .await
                .unwrap(),
            legacy
        );
    }
}
