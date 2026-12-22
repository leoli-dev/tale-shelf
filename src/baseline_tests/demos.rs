use super::*;
use crate::tts::{self, demo, worker::Worker};
use sqlx::Row;
mod contracts;
#[tokio::test]
async fn demo_catalog_refresh_on_provider_credentials_edit() {
    let f = super::tts::fixture(true).await;
    let (c, t) = super::tts::admin(&f).await;
    let (s, p, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"合成目录刷新"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let pid = p["id"].as_str().unwrap();
    let mid: String = sqlx::query_scalar(
        "SELECT id FROM tts_models WHERE provider_id=? ORDER BY model_key LIMIT 1",
    )
    .bind(pid)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let (s, first, _) = f
        .call(
            "PATCH",
            &format!("/admin/tts/models/{mid}"),
            &c,
            &t,
            None,
            json!({"enabled":true,"default_voice_key":"fake-low"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query("DELETE FROM tts_demo_clips WHERE id=?")
        .bind(first["model_demo"]["id"].as_str().unwrap())
        .execute(&f.pool)
        .await
        .unwrap();
    let (s, _, _) = f
        .call(
            "PATCH",
            &format!("/admin/tts/providers/{pid}"),
            &c,
            &t,
            Some("\"1\""),
            json!({"secret":"synthetic-refreshed-secret"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, next, _) = f
        .call(
            "GET",
            &format!("/admin/tts/providers/{pid}/models"),
            &c,
            &t,
            None,
            Value::Null,
        )
        .await;
    let model = next["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == mid)
        .unwrap();
    assert_eq!(model["model_demo"]["status"], "pending");
    assert_ne!(model["model_demo"]["id"], first["model_demo"]["id"]);
}
struct DemoFixture {
    f: Fixture,
    c: String,
    t: String,
    u: String,
    p: String,
    m: String,
    w: Worker,
}
impl DemoFixture {
    async fn new() -> Self {
        let f = Fixture::new().await;
        let (session, c) = f.login("admin", PASSWORD).await;
        let t = session["csrf_token"].as_str().unwrap().into();
        let u = sqlx::query_scalar("SELECT id FROM users")
            .fetch_one(&f.pool)
            .await
            .unwrap();
        let p = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','合成来源','internal:',1,100,60,1,1)").bind(&p).execute(&f.pool).await.unwrap();
        let mut tx = f.pool.begin().await.unwrap();
        tts::catalog::upsert(&mut tx, &p, tts::adapters::fake::catalog())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let m = sqlx::query_scalar(
            "SELECT id FROM tts_models WHERE provider_id=? AND model_key='fake-fast'",
        )
        .bind(&p)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let mut w = Worker::new(f.pool.clone(), f.files.clone());
        w.fake_enabled = true;
        Self {
            f,
            c,
            t,
            u,
            p,
            m,
            w,
        }
    }
    async fn patch(&self, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self
            .f
            .call(
                "PATCH",
                &format!("/admin/tts/models/{}", self.m),
                &self.c,
                &self.t,
                None,
                body,
            )
            .await;
        (s, v)
    }
    async fn enable(&self) -> Value {
        let (s, v) = self
            .patch(json!({"enabled":true,"default_voice_key":"fake-low"}))
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["model_demo"].clone()
    }
    async fn request(&self, voice: &str, speed: f64) -> (StatusCode, Value) {
        let (s, v, _) = self
            .f
            .call(
                "POST",
                "/tts/demos",
                &self.c,
                &self.t,
                None,
                json!({"model_id":self.m,"voice_key":voice,"options":{"speed":speed}}),
            )
            .await;
        (s, v)
    }
    async fn read(&self, clip: &Value) -> Value {
        let (s, v, _) = self
            .f
            .call(
                "GET",
                &format!("/tts/demos/{}", clip["id"].as_str().unwrap()),
                &self.c,
                "",
                None,
                Value::Null,
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        v
    }
    async fn run(&self) -> String {
        let id = self.w.claim().await.unwrap().unwrap();
        self.w.execute(&id).await.unwrap();
        id
    }
    async fn full(&self) {
        for i in 1..=4 {
            assert_eq!(
                self.request("fake-high", 1. + i as f64 * 0.05).await.0,
                StatusCode::ACCEPTED
            );
        }
    }
}
#[tokio::test]
async fn demo_auto_on_model_enable() {
    let a = DemoFixture::new().await;
    let clip = a.enable().await;
    assert_eq!(clip["status"], "pending");
    a.run().await;
    let clip = a.read(&clip).await;
    assert_eq!(clip["status"], "ready");
    assert!(clip["duration_ms"].as_i64().unwrap() > 0);
    let row=sqlx::query("SELECT j.chunks_total,j.status,d.file_path FROM tts_jobs j JOIN tts_demo_clips d ON d.job_id=j.id").fetch_one(&a.f.pool).await.unwrap();
    assert_eq!(row.get::<i64, _>("chunks_total"), 1);
    assert_eq!(row.get::<&str, _>("status"), "completed");
    assert!(a.f.files.resolve(row.get("file_path")).unwrap().is_file());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        0
    );
}
#[tokio::test]
async fn demo_regenerated_on_default_voice_change() {
    let a = DemoFixture::new().await;
    let first = a.enable().await;
    let (s, next) = a.patch(json!({"default_voice_key":"fake-high"})).await;
    assert_eq!(s, StatusCode::OK);
    assert_ne!(first["id"], next["model_demo"]["id"]);
    let (s, next2) = a.patch(json!({"default_options":{"speed":1.05}})).await;
    assert_eq!(s, StatusCode::OK);
    assert_ne!(next["model_demo"]["id"], next2["model_demo"]["id"]);
    assert_eq!(
        a.patch(json!({"default_voice_key":null})).await.1["model_demo"],
        Value::Null
    );
    let mut tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    demo::refresh(&mut tx, &a.u, &a.p, Some(&a.f.files))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_demo_clips")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        3
    );
}
#[tokio::test]
async fn demo_dedup_same_params() {
    let a = DemoFixture::new().await;
    let first = a.enable().await;
    let (_,user,_)=a.f.call("POST","/admin/users",&a.c,&a.t,None,json!({"username":"listener","display_name":"合成听众","role":"user","password":"synthetic-listener-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE id=?")
        .bind(user["id"].as_str().unwrap())
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (session, c) = a.f.login("listener", "synthetic-listener-password").await;
    let input =
        super::section_audio::fixture_selection(&a.f, &a.m, "fake-low", json!({"speed":1.0})).await;
    let (one, two) = tokio::join!(
        a.f.call(
            "POST",
            "/tts/demos",
            &c,
            session["csrf_token"].as_str().unwrap(),
            None,
            input.clone()
        ),
        a.f.call("POST", "/tts/demos", &a.c, &a.t, None, input)
    );
    for (s, v, _) in [one, two] {
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["id"], first["id"]);
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE kind='demo'")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        1
    );
    a.run().await;
    assert_eq!(a.request("fake-low", 1.).await.0, StatusCode::OK);
}
#[tokio::test]
async fn demo_numeric_identity_reuses_defaults_legacy_cache_and_capacity() {
    use sha2::{Digest, Sha256};
    let a = DemoFixture::new().await;
    let first = a.enable().await;
    let id = first["id"].as_str().unwrap();
    // Simulate a cache created before canonical hashing, retaining its payload.
    let options: String = sqlx::query_scalar("SELECT options_json FROM tts_demo_clips WHERE id=?")
        .bind(id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_demo_clips SET options_sha256=? WHERE id=?")
        .bind(format!("{:x}", Sha256::digest(options.as_bytes())))
        .bind(id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    for ready in [false, true] {
        if ready {
            a.run().await;
        }
        for spelling in ["1", "1.0", "1e0"] {
            let supplied: Value =
                serde_json::from_str(&format!(r#"{{"speed":{spelling}}}"#)).unwrap();
            let (s, v, _) =
                a.f.call(
                    "POST",
                    "/tts/demos",
                    &a.c,
                    &a.t,
                    None,
                    json!({"model_id":a.m,"voice_key":"fake-low","options":supplied}),
                )
                .await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(v["id"], id);
            let supplied: Value =
                serde_json::from_str(&format!(r#"{{"speed":{spelling}}}"#)).unwrap();
            let (s, model) = a.patch(json!({"default_options":supplied})).await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(model["model_demo"]["id"], id);
        }
        let mut tx = a.f.pool.begin().await.unwrap();
        assert_eq!(
            demo::voice_demo(&mut tx, &a.m, "fake-low", Some(&a.f.files))
                .await
                .unwrap()["id"],
            id
        );
        tx.rollback().await.unwrap();
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE kind='demo'")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT options_json FROM tts_demo_clips WHERE id=?")
            .bind(id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        options
    );
    // New canonical rows retain the explicit adapter payload and stay distinct.
    let supplied: Value = serde_json::from_str(r#"{"speed":1e0}"#).unwrap();
    let (s, new, _) =
        a.f.call(
            "POST",
            "/tts/demos",
            &a.c,
            &a.t,
            None,
            json!({"model_id":a.m,"voice_key":"fake-high","options":supplied}),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let payload: String =
        sqlx::query_scalar("SELECT options_json FROM tts_jobs WHERE demo_clip_id=?")
            .bind(new["id"].as_str().unwrap())
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&payload).unwrap()["speed"].to_string(),
        serde_json::from_str::<Value>("1e0").unwrap().to_string()
    );
    a.full().await;
    for spelling in ["1", "1.0", "1e0"] {
        let supplied: Value = serde_json::from_str(&format!(r#"{{"speed":{spelling}}}"#)).unwrap();
        let (s, v, _) =
            a.f.call(
                "POST",
                "/tts/demos",
                &a.c,
                &a.t,
                None,
                json!({"model_id":a.m,"voice_key":"fake-high","options":supplied}),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["id"], new["id"]);
    }
    assert_eq!(
        a.request("fake-high", 1.3).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE kind='demo' AND status IN ('queued','running','retry_wait','paused')").fetch_one(&a.f.pool).await.unwrap(),5);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE kind='demo'")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        6
    );
}
#[tokio::test]
async fn demo_per_user_pending_limit_429() {
    let a = DemoFixture::new().await;
    let first = a.enable().await;
    a.full().await;
    assert_eq!(a.request("fake-low", 1.).await.1["id"], first["id"]);
    let (s, v) = a.request("fake-high", 1.25).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(v["error"]["code"], "TOO_MANY_PREVIEWS");
    let (s, _) = a
        .patch(json!({"default_voice_key":"fake-high","default_options":{"speed":1.25}}))
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    let row =
        sqlx::query("SELECT default_voice_key,default_options_json FROM tts_models WHERE id=?")
            .bind(&a.m)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(row.get::<&str, _>("default_voice_key"), "fake-low");
    assert_eq!(
        serde_json::from_str::<Value>(row.get("default_options_json")).unwrap()["speed"],
        1.0
    );
    // Pending regeneration coalesces without opening a second paid request.
    let (s, v, _) =
        a.f.call(
            "POST",
            &format!("/admin/tts/models/{}/demo/regenerate", a.m),
            &a.c,
            &a.t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert_eq!(v["id"], first["id"]);
    a.run().await;
    assert_eq!(a.request("fake-high", 1.25).await.0, StatusCode::ACCEPTED);
    let (s, _, _) =
        a.f.call(
            "POST",
            &format!("/admin/tts/models/{}/demo/regenerate", a.m),
            &a.c,
            &a.t,
            None,
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(a.read(&first).await["status"], "ready");
}
#[tokio::test]
async fn demo_file_cascade_on_provider_delete() {
    let a = DemoFixture::new().await;
    let clip = a.enable().await;
    a.run().await;
    let file: String = sqlx::query_scalar("SELECT file_path FROM tts_demo_clips")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let (s, _, _) =
        a.f.call(
            "DELETE",
            &format!("/admin/tts/providers/{}", a.p),
            &a.c,
            &a.t,
            Some("\"1\""),
            Value::Null,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_demo_clips")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        0
    );
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&a.f.pool)
        .await
        .unwrap()
        .is_empty());
    a.f.files.drain_deletions(&a.f.pool).await.unwrap();
    assert!(!a.f.files.resolve(&file).unwrap().exists());
    assert!(!clip["id"].is_null());
}
#[tokio::test]
async fn demo_refresh_overflow_null_defaults_and_atomic_enable() {
    let a = DemoFixture::new().await;
    // Six eligible models plus one explicit NULL; deterministic catalog order.
    for i in 0..7 {
        sqlx::query("INSERT INTO tts_models(id,provider_id,model_key,display_name,enabled,sort_order,default_voice_key,capabilities_json,option_schema_json,default_options_json,created_at_ms,updated_at_ms) SELECT ?,provider_id,?,?,1,?,CASE WHEN ?=6 THEN NULL ELSE 'fake-low' END,capabilities_json,option_schema_json,default_options_json,1,1 FROM tts_models WHERE id=?")
        .bind(uuid::Uuid::new_v4().to_string()).bind(format!("refresh-{i}")).bind(format!("合成模型{i}")).bind(i).bind(i).bind(&a.m).execute(&a.f.pool).await.unwrap();
    }
    let mut tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    demo::refresh(&mut tx, &a.u, &a.p, Some(&a.f.files))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let models: Vec<String> =
        sqlx::query_scalar("SELECT model_key FROM tts_demo_clips ORDER BY model_key")
            .fetch_all(&a.f.pool)
            .await
            .unwrap();
    assert_eq!(
        models,
        (0..5).map(|i| format!("refresh-{i}")).collect::<Vec<_>>()
    );
    assert_eq!(
        a.patch(json!({"enabled":true,"default_voice_key":"fake-high"}))
            .await
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT enabled FROM tts_models WHERE id=?")
            .bind(&a.m)
            .fetch_one(&a.f.pool)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE tts_jobs SET status='failed' WHERE kind='demo'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let mut tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    demo::refresh(&mut tx, &a.u, &a.p, Some(&a.f.files))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE status='queued'")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        5
    );
}

impl DemoFixture {
    async fn projections(&self, expected: Option<&str>) {
        let patch = self.patch(json!({"default_options":{"speed":1}})).await;
        assert_eq!(patch.0, StatusCode::OK);
        let mut clips = vec![patch.1["model_demo"].clone()];
        for (path, key, value, projection) in [
            (
                format!("/admin/tts/providers/{}/models", self.p),
                "id",
                self.m.as_str(),
                "model_demo",
            ),
            (
                format!("/admin/tts/models/{}/voices", self.m),
                "voice_key",
                "fake-low",
                "demo",
            ),
        ] {
            let (status, page, _) = self
                .f
                .call("GET", &path, &self.c, "", None, Value::Null)
                .await;
            assert_eq!(status, StatusCode::OK);
            clips.push(
                page["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|v| v[key] == value)
                    .unwrap()[projection]
                    .clone(),
            );
        }
        for clip in clips {
            if let Some(id) = expected {
                assert_eq!(clip["id"], id);
                if clip["status"] == "ready" {
                    assert_eq!(
                        self.f
                            .call(
                                "HEAD",
                                clip["file_url"]
                                    .as_str()
                                    .unwrap()
                                    .strip_prefix("/api/v1")
                                    .unwrap(),
                                &self.c,
                                "",
                                None,
                                Value::Null
                            )
                            .await
                            .0,
                        StatusCode::OK
                    );
                }
            } else {
                assert_eq!(clip, Value::Null);
            }
        }
    }
}
#[tokio::test]
async fn demo_catalog_post_head_media_parity() {
    use sha2::{Digest, Sha256};

    let a = DemoFixture::new().await;
    let first = a.enable().await;
    let first_id = first["id"].as_str().unwrap();
    let first_job = a.run().await;
    let row = sqlx::query("SELECT options_json,file_path FROM tts_demo_clips WHERE id=?")
        .bind(first_id)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let payload: &str = row.get("options_json");
    let file: &str = row.get("file_path");
    let saved_payload: String = sqlx::query_scalar("SELECT options_json FROM tts_jobs WHERE id=?")
        .bind(&first_job)
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(saved_payload, payload);
    sqlx::query("UPDATE tts_demo_clips SET options_sha256=? WHERE id=?")
        .bind(format!("{:x}", Sha256::digest(payload)))
        .bind(first_id)
        .execute(&a.f.pool)
        .await
        .unwrap();

    // Model two ready rows created by the parent from decimal and integer spellings.
    let second = uuid::Uuid::new_v4().to_string();
    let second_file = format!("demo/{}/{second}.mp3", a.p);
    let integer = r#"{"speed":1}"#;
    assert_ne!(integer, payload);
    std::fs::copy(
        a.f.files.resolve(file).unwrap(),
        a.f.files.resolve(&second_file).unwrap(),
    )
    .unwrap();
    sqlx::query("INSERT INTO tts_demo_clips(id,provider_id,model_key,voice_key,options_json,options_sha256,sample_lang,sample_sha256,status,file_path,duration_ms,created_at_ms,updated_at_ms) SELECT ?,provider_id,model_key,voice_key,?,?,sample_lang,sample_sha256,'ready',?,duration_ms,created_at_ms+1,updated_at_ms+1 FROM tts_demo_clips WHERE id=?")
        .bind(&second).bind(integer).bind(format!("{:x}", Sha256::digest(integer))).bind(&second_file).bind(first_id)
        .execute(&a.f.pool).await.unwrap();
    let (status, original) = a.request("fake-low", 1.0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(original["id"], first_id);

    let endpoint = format!("/admin/tts/models/{}/demo/regenerate", a.m);
    let (status, canonical, _) =
        a.f.call("POST", &endpoint, &a.c, &a.t, None, Value::Null)
            .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let canonical_id = canonical["id"].as_str().unwrap();
    assert_ne!(canonical_id, first_id);
    assert_ne!(canonical_id, second);
    assert_eq!(canonical["status"], "pending");

    // A pending generation has precedence over an equivalent ready legacy row.
    a.full().await;
    let (status, coalesced, _) =
        a.f.call("POST", &endpoint, &a.c, &a.t, None, Value::Null)
            .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(coalesced["id"], canonical_id);
    let (status, reused) = a.request("fake-low", 1.0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reused["id"], canonical_id);
    assert_eq!(
        a.request("fake-high", 1.3).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    a.run().await;
    assert_eq!(a.read(&canonical).await["status"], "ready");
    assert_eq!(a.request("fake-low", 1.0).await.1["id"], canonical_id);

    let canonical_file: String =
        sqlx::query_scalar("SELECT file_path FROM tts_demo_clips WHERE id=?")
            .bind(canonical_id)
            .fetch_one(&a.f.pool)
            .await
            .unwrap();
    a.projections(Some(canonical_id)).await;
    std::fs::remove_file(a.f.files.resolve(&canonical_file).unwrap()).unwrap();

    let (status, playable) = a.request("fake-low", 1.0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(playable["id"], second);
    a.projections(Some(&second)).await;
    let media_path = format!("/tts/demos/{canonical_id}/file");
    let bad_media =
        a.f.call("GET", &media_path, &a.c, "", None, Value::Null)
            .await
            .0;
    let good_media_path = format!("/tts/demos/{second}/file");
    let good_media =
        a.f.call("HEAD", &good_media_path, &a.c, "", None, Value::Null)
            .await
            .0;
    assert_eq!(bad_media, StatusCode::NOT_FOUND);
    assert_eq!(good_media, StatusCode::OK);
    let job_count: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE kind='demo'")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(job_count, 5);
    // No ready media is exposed when both equivalent files are missing.
    std::fs::remove_file(a.f.files.resolve(file).unwrap()).unwrap();
    std::fs::remove_file(a.f.files.resolve(&second_file).unwrap()).unwrap();
    a.projections(None).await;
    let (status, replacement) = a.request("fake-low", 1.0).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(replacement["status"], "pending");
    a.projections(Some(replacement["id"].as_str().unwrap()))
        .await;
}
