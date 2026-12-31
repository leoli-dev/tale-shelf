mod batch_interleaving;
mod claim_contention;
mod continuity;
mod demos;
mod factory_jobs;
mod fixes;
mod followup;
mod history;
mod ordering;
mod reference_sync;
use super::*;
use crate::{
    db,
    files::Files,
    tts::{self, worker::Worker},
};
use sha2::Digest as _;
use std::sync::Arc;
struct Fixture {
    _dir: tempfile::TempDir,
    w: Worker,
    user: String,
    provider: String,
    model: String,
    book: String,
    chapter: String,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.sqlite");
        db::migrate(&path).await.unwrap();
        let pool = db::open_checked(&path).await.unwrap();
        crate::auth::bootstrap_from_config(&pool, "synthetic-password")
            .await
            .unwrap();
        let user: String = sqlx::query_scalar("SELECT id FROM users")
            .fetch_one(&pool)
            .await
            .unwrap();
        let provider = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tts_providers(id,kind,label,base_url,max_concurrency,chunk_chars,request_timeout_s,created_at_ms,updated_at_ms) VALUES(?,'fake','合成来源','internal:',1,100,60,1,1)").bind(&provider).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        tts::catalog::upsert(&mut tx, &provider, tts::adapters::fake::catalog())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        sqlx::query("UPDATE tts_models SET enabled=1")
            .execute(&pool)
            .await
            .unwrap();
        let model = sqlx::query_scalar("SELECT id FROM tts_models WHERE model_key='fake-fast'")
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,created_at_ms,updated_at_ms) SELECT id,provider_id,model_key,'fake-low','{}',id,1,1,1 FROM tts_models").execute(&pool).await.unwrap();
        let book = uuid::Uuid::new_v4().to_string();
        let chapter = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,?,'合成测试书',1,1)").bind(&book).bind(&user).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,'合成测试章',0,1,1)").bind(&chapter).bind(&book).execute(&pool).await.unwrap();
        let files = Arc::new(Files::open(&dir.path().join("media")).unwrap());
        let mut w = Worker::new(pool, files);
        w.fake_enabled = true;
        Self {
            _dir: dir,
            w,
            user,
            provider,
            model,
            book,
            chapter,
        }
    }
    async fn section(&self, text: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let rev = uuid::Uuid::new_v4().to_string();
        let mut tx = self.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let pos: i64 = sqlx::query_scalar("SELECT count(*) FROM sections WHERE chapter_id=?")
            .bind(&self.chapter)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,?,?,'合成测试节',?,1,1)").bind(&id).bind(&self.chapter).bind(pos).bind(&rev).execute(&mut *tx).await.unwrap();
        sqlx::query("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES(?,?,1,?,?,?,'paste',?,1)").bind(rev).bind(&id).bind(text).bind(text.chars().count() as i64).bind("0".repeat(64)).bind(&self.user).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        id
    }
    async fn add(&self, text: &str) -> String {
        self.add_with_reference(text, None).await
    }
    /// 按上传流程的发布结果，添加一份账号私有参考声音并在媒体库保存规范化 WAV。
    async fn add_reference(&self, duration_ms: i64, transcript: &str, name: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let samples = (24_000f64 * duration_ms as f64 / 1000.0) as usize;
        let mut data = Vec::with_capacity(samples * 2);
        for i in 0..samples {
            let value = ((i as f64 * 0.05).sin() * 12_000.0) as i16;
            data.extend_from_slice(&value.to_le_bytes());
        }
        let mut wav = Vec::with_capacity(44 + data.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&24_000u32.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        let rel = format!("reference_voices/{id}.wav");
        self.w.files.write_atomic(&rel, &wav).unwrap();
        let sha = format!("{:x}", sha2::Sha256::digest(&wav));
        sqlx::query("INSERT INTO reference_voices(id,owner_id,name,language,file_path,byte_size,file_sha256,duration_ms,transcript,version,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?,1,1,1)")
            .bind(&id)
            .bind(&self.user)
            .bind(name)
            .bind("zh")
            .bind(&rel)
            .bind(wav.len() as i64)
            .bind(&sha)
            .bind(duration_ms)
            .bind(transcript)
            .execute(&self.w.pool)
            .await
            .unwrap();
        id
    }
    async fn add_with_reference(&self, text: &str, reference: Option<&str>) -> String {
        let section = self.section(text).await;
        let mut tx = self.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let id = admit(
            &mut tx,
            &self.user,
            &section,
            Generate {
                expected_version: None,
                preset_id: Some(self.model.clone()),
                model_id: String::new(),
                voice_key: String::new(),
                options: json!({}),
                options_supplied: false,
                reference_voice_id: reference.map(str::to_owned),
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }
    async fn status(&self, id: &str) -> String {
        sqlx::query_scalar("SELECT status FROM tts_jobs WHERE id=?")
            .bind(id)
            .fetch_one(&self.w.pool)
            .await
            .unwrap()
    }
    async fn run(&self, id: &str) {
        assert_eq!(self.w.claim().await.unwrap().as_deref(), Some(id));
        self.w.execute(id).await.unwrap();
    }
    async fn control(&self, id: &str, action: &str) {
        let mut tx = self.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        control_job(&mut tx, &self.user, id, action, ControlSource::OwnerJob)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
}
#[test]
fn chunker_boundaries() {
    use tts::{chunker::*, CountRule::*};
    use unicode_segmentation::UnicodeSegmentation;
    for text in [
        "甲乙。\nEnglish!\" hello，世界、好呀😀。",
        "a\u{301}👩‍👩‍👧‍👦xxx。甲乙！",
        "甲          乙",
        "甲。。。。。。。。。乙",
    ] {
        for rule in [Chars, CjkDouble] {
            let spans = chunk(text, 12, &rule).unwrap();
            let chars: Vec<_> = text.chars().collect();
            let boundaries: Vec<_> = std::iter::once(0)
                .chain(text.graphemes(true).scan(0, |n, g| {
                    *n += g.chars().count();
                    Some(*n)
                }))
                .collect();
            let mut end = 0;
            for (a, b) in spans {
                assert_eq!(a, end);
                assert!(boundaries.contains(&a) && boundaries.contains(&b));
                assert!(count(&chars[a..b].iter().collect::<String>(), &rule) <= 12);
                end = b;
            }
            assert_eq!(end, chars.len());
        }
    }
    assert_eq!(count("中A😀", &CjkDouble), 4);
    assert_eq!(chunk("\n，。 ", 3, &Chars), Err("NOTHING_TO_READ"));
    assert_eq!(chunk("a\u{301}", 1, &Chars), Err("INVALID_REQUEST"));
    assert_eq!(chunk("甲\n乙丙丁戊", 4, &Chars).unwrap()[0], (0, 2));
    assert_eq!(chunk("甲。\"乙丙丁戊", 4, &Chars).unwrap()[0], (0, 3));
}
#[tokio::test]
async fn job_happy_path_creates_rendition() {
    let f = Fixture::new().await;
    let id = f.add(&"合成测试内容".repeat(45)).await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    let r = sqlx::query("SELECT * FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let map: Value = serde_json::from_str(r.get("chunk_map_json")).unwrap();
    let map = map.as_array().unwrap();
    assert!(map.len() > 1);
    for pair in map.windows(2) {
        assert_eq!(pair[0]["end_char"], pair[1]["start_char"]);
        assert_eq!(pair[0]["end_ms"], pair[1]["start_ms"]);
    }
    assert!(
        (r.get::<i64, _>("duration_ms") - map.last().unwrap()["end_ms"].as_i64().unwrap()).abs()
            < 300
    );
    assert!(f.w.files.resolve(r.get("file_path")).unwrap().exists());
    f.w.cleanup().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_job_chunks")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}
#[tokio::test]
async fn provider_concurrency_respected() {
    let f = Fixture::new().await;
    for _ in 0..5 {
        f.add("测试").await;
    }
    for _ in 0..5 {
        let id = f.w.claim().await.unwrap().unwrap();
        assert!(f.w.claim().await.unwrap().is_none());
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tts_jobs WHERE status='running'")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(n, 1);
        f.w.execute(&id).await.unwrap();
    }
    assert!(f.w.claim().await.unwrap().is_none());
}
#[tokio::test]
async fn two_workers_no_double_claim() {
    let f = Fixture::new().await;
    sqlx::query("UPDATE tts_providers SET max_concurrency=4")
        .execute(&f.w.pool)
        .await
        .unwrap();
    for _ in 0..20 {
        f.add("多进程合成验证").await;
    }
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..2 {
        let mut w = f.w.clone();
        w.id = uuid::Uuid::new_v4().to_string();
        for _ in 0..2 {
            let w = w.clone();
            tasks.spawn(async move {
                loop {
                    if let Some(id) = w.claim().await.unwrap() {
                        w.execute(&id).await.unwrap();
                    } else {
                        let n: i64 = sqlx::query_scalar(
                            "SELECT count(*) FROM tts_jobs WHERE status!='completed'",
                        )
                        .fetch_one(&w.pool)
                        .await
                        .unwrap();
                        if n == 0 {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                }
            });
        }
    }
    while let Some(r) = tasks.join_next().await {
        r.unwrap();
    }
    let rows=sqlx::query("SELECT j.id,count(a.id) AS n FROM tts_jobs j JOIN audio_renditions a ON a.id=j.result_rendition_id GROUP BY j.id").fetch_all(&f.w.pool).await.unwrap();
    assert_eq!(rows.len(), 20);
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(total, 20, "no extra unreferenced publication may survive");
    assert!(rows.iter().all(|r| r.get::<i64, _>("n") == 1));
}
#[tokio::test]
async fn lease_expiry_recovers_from_next_chunk() {
    let f = Fixture::new().await;
    let id = f.add(&"恢复测试".repeat(60)).await;
    sqlx::query("UPDATE tts_jobs SET model_key='fake-slow'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
    let w = f.w.clone();
    let job = id.clone();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    loop {
        let n: i64 = sqlx::query_scalar("SELECT chunks_done FROM tts_jobs WHERE id=?")
            .bind(&id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        if n == 2 {
            // Abort in the next adapter request, outside SQLx's in-flight BEGIN.
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while tts::adapters::fake::calls(&"恢复测试".repeat(10)) == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            task.abort();
            let _ = task.await;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let before: Vec<String> = sqlx::query_scalar(
        "SELECT file_path FROM tts_job_chunks WHERE status='done' ORDER BY ordinal",
    )
    .fetch_all(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(before.len(), 2);
    let first = "恢复测试".repeat(25);
    let calls = tts::adapters::fake::calls(&first);
    assert_eq!(calls, 2);
    let bytes: Vec<_> = before
        .iter()
        .map(|p| std::fs::read(f.w.files.resolve(p).unwrap()).unwrap())
        .collect();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let mut other = f.w.clone();
    other.id = uuid::Uuid::new_v4().to_string();
    other.recover().await.unwrap();
    assert_eq!(other.claim().await.unwrap(), Some(id.clone()));
    for (p, b) in before.iter().zip(&bytes) {
        assert_eq!(&std::fs::read(f.w.files.resolve(p).unwrap()).unwrap(), b);
    }
    other.execute(&id).await.unwrap();
    assert_eq!(tts::adapters::fake::calls(&first), calls);
    assert_eq!(f.status(&id).await, "completed");
}

#[tokio::test]
async fn pause_resume_cancel_running_and_queued() {
    let f = Fixture::new().await;
    let id = f.add("暂停测试").await;
    f.control(&id, "pause").await;
    assert_eq!(f.status(&id).await, "paused");
    assert!(f.w.claim().await.unwrap().is_none());
    f.control(&id, "resume").await;
    assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
    f.control(&id, "pause").await;
    f.w.execute(&id).await.unwrap();
    assert_eq!(f.status(&id).await, "paused");
    f.control(&id, "resume").await;
    assert_eq!(f.w.claim().await.unwrap(), Some(id.clone()));
    f.control(&id, "cancel").await;
    f.w.execute(&id).await.unwrap();
    assert_eq!(f.status(&id).await, "canceled");
    f.control(&id, "retry").await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    let id = f.add("排队取消").await;
    f.control(&id, "cancel").await;
    assert_eq!(f.status(&id).await, "canceled");
}
#[tokio::test]
async fn user_pause_blocks_claim_but_not_demo() {
    let f = Fixture::new().await;
    let id = f.add("暂停队列").await;
    sqlx::query("INSERT INTO user_queue_state VALUES(?,1,1)")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert!(f.w.claim().await.unwrap().is_none());
    let (_, demo) = demos::demo(&f).await;
    f.run(&demo).await;
    assert_eq!(f.status(&demo).await, "completed");
    assert_eq!(f.status(&id).await, "queued");
}

#[tokio::test]
async fn queue_order_permutation_and_claim_follows_rank() {
    let f = Fixture::new().await;
    let a = f.add("排序甲").await;
    let b = f.add("排序乙").await;
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert!(set_order(&mut tx, &f.user, &[a.clone(), a.clone()])
        .await
        .is_err());
    set_order(&mut tx, &f.user, &[b.clone(), a]).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(f.w.claim().await.unwrap(), Some(b));
}
#[tokio::test]
async fn error_matrix() {
    for (marker, expected, health, max) in [
        ("offline", "queued", "offline", 0),
        ("auth", "queued", "auth_failed", 0),
        ("429", "retry_wait", "unknown", 8),
        ("500", "retry_wait", "unknown", 8),
        ("bad", "retry_wait", "unknown", 3),
        ("invalid", "failed", "unknown", 0),
    ] {
        let f = Fixture::new().await;
        let id = f.add(&format!("测试 [[fail:{marker}]]")).await;
        let start = crate::auth::now_ms();
        f.run(&id).await;
        assert_eq!(f.status(&id).await, expected);
        let p: String = sqlx::query_scalar("SELECT health_status FROM tts_providers")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        assert_eq!(p, health);
        if max > 0 {
            let row = sqlx::query("SELECT attempts,next_attempt_at_ms FROM tts_jobs")
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
            assert_eq!(row.get::<i64, _>("attempts"), 1);
            assert!(row.get::<i64, _>("next_attempt_at_ms") >= start + 15000);
            for attempt in 2..=max {
                sqlx::query("UPDATE tts_jobs SET next_attempt_at_ms=0")
                    .execute(&f.w.pool)
                    .await
                    .unwrap();
                f.run(&id).await;
                let n: i64 = sqlx::query_scalar("SELECT attempts FROM tts_jobs")
                    .fetch_one(&f.w.pool)
                    .await
                    .unwrap();
                assert_eq!(n, attempt);
            }
            assert_eq!(f.status(&id).await, "failed");
        }
    }
}
#[tokio::test]
async fn offline_provider_parks_jobs_until_health_ok() {
    let f = Fixture::new().await;
    let id = f.add("健康恢复").await;
    sqlx::query("UPDATE tts_providers SET health_status='offline'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    assert!(f.w.claim().await.unwrap().is_none());
    f.w.health().await.unwrap();
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
}
#[tokio::test]
async fn section_deleted_mid_job_stops_cleanly() {
    let f = Fixture::new().await;
    let id = f.add(&"正在删除".repeat(40)).await;
    sqlx::query("UPDATE tts_jobs SET model_key='fake-slow'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.claim().await.unwrap();
    let w = f.w.clone();
    let job = id.clone();
    let task = tokio::spawn(async move {
        w.execute(&job).await.unwrap();
    });
    loop {
        let n: i64 = sqlx::query_scalar("SELECT chunks_done FROM tts_jobs")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        if n > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    sqlx::query("DELETE FROM sections")
        .execute(&f.w.pool)
        .await
        .unwrap();
    task.await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM file_deletions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    assert!(n > 0);
}
#[tokio::test]
async fn eta_and_position() {
    let f = Fixture::new().await;
    let a = f.add("位置甲").await;
    let b = f.add("位置乙").await;
    sqlx::query("UPDATE tts_jobs SET chars_total=100")
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tts_model_speed VALUES(?,'fake-fast',10,1,1)")
        .bind(&f.provider)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let mut c = f.w.pool.acquire().await.unwrap();
    let a = views::job(&mut c, &f.user, &a).await.unwrap();
    let b = views::job(&mut c, &f.user, &b).await.unwrap();
    assert_eq!(a["position"], 1);
    assert_eq!(b["position"], 2);
    assert_eq!(a["eta_seconds"], 10);
    assert_eq!(b["eta_seconds"], 20);
    assert!(
        views::job(&mut c, "someone-else", a["id"].as_str().unwrap())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn generate_validation_and_job_exists_409() {
    let f = Fixture::new().await;
    let section = f.section("有效正文").await;
    let input = || Generate {
        expected_version: None,
        preset_id: Some(f.model.clone()),
        model_id: String::new(),
        voice_key: String::new(),
        options: json!({}),
        options_supplied: false,
        reference_voice_id: None,
    };
    let mut tx = f.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let id = admit(&mut tx, &f.user, &section, input()).await.unwrap();
    assert_eq!(
        admit(&mut tx, &f.user, &section, input())
            .await
            .unwrap_err()
            .code(),
        "JOB_EXISTS"
    );
    assert!(admit(&mut tx, "another", &section, input()).await.is_err());
    sqlx::query("UPDATE tts_jobs SET status='canceled' WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_voices SET present=0 WHERE voice_key='fake-low'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET default_voice_key='fake-low'")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(admit(&mut tx, &f.user, &section, input()).await.is_err());
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,kind,present,updated_at_ms) VALUES('counterpart',?,'fake-fast','fake-low','专用声音','manual',1,1)").bind(&f.provider).execute(&mut *tx).await.unwrap();
    let id = admit(&mut tx, &f.user, &section, input()).await.unwrap();
    let job = views::job(&mut tx, &f.user, &id).await.unwrap();
    assert_eq!(job["voice_display_name"], "专用声音");
    assert!(admit(
        &mut tx,
        &f.user,
        &section,
        Generate {
            expected_version: None,
            preset_id: None,
            options: json!({"speed":99}),
            ..input()
        }
    )
    .await
    .is_err());
}
