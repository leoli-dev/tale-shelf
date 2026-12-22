//! 端到端回环重放。预期切分点由样例给定，不能从队列、请求顺序或正式分块器反推。
use super::*;
use crate::tts::worker::PublicationCheckpoints;
use std::time::Duration;
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

const CUTS: [usize; 23] = [
    0, 239, 479, 719, 959, 1165, 1386, 1607, 1828, 2049, 2270, 2491, 2712, 2933, 3154, 3375, 3596,
    3817, 4038, 4259, 4480, 4720, 4731,
];

fn chapter() -> Vec<String> {
    let parts: Vec<String> = CUTS
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let mut s = match i {
                0 => "  他问：“第239号？”\n\n她答：「不是，是240号。」".to_owned(),
                2 => format!("{}不应该熄灭，", "灯".repeat(36)),
                3 | 4 => format!("长句{i}"),
                _ => format!("第{i:02}段"),
            };
            // 3 and 4 form a single uninterrupted 446-character line.
            let end = match i {
                3 => "",
                4 => "\n",
                21 => "。",
                _ => "。\n",
            };
            s.push_str(&"潮".repeat(w[1] - w[0] - s.chars().count() - end.chars().count()));
            s.push_str(end);
            s
        })
        .collect();
    let text = parts.concat();
    assert_eq!(text.chars().count(), 4731);
    assert_eq!(text.chars().skip(515).take(3).collect::<String>(), "不应该");
    parts
}

#[test]
fn exact_character_limits() {
    for (n, expected) in [
        (239, vec![(0, 239)]),
        (240, vec![(0, 240)]),
        (241, vec![(0, 240), (240, 241)]),
    ] {
        assert_eq!(
            tts::chunker::chunk(&"字".repeat(n), 240, &tts::CountRule::Chars).unwrap(),
            expected
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Run {
    Normal,
    Pause,
    Timeout,
    Lease,
}

type Reply = oneshot::Sender<Vec<u8>>;
type Post = (Value, Reply);

async fn speech(
    State(tx): State<mpsc::Sender<Post>>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    assert_eq!(uri, "/v1/audio/speech");
    assert_eq!(headers["authorization"], "Bearer synthetic-vs-secret");
    let (reply, rx) = oneshot::channel();
    tx.send((body, reply)).await.unwrap();
    match rx.await {
        Ok(bytes) => ([("content-type", "audio/mpeg")], bytes).into_response(),
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

async fn start(w: &Worker, id: &str) -> JoinHandle<()> {
    assert_eq!(w.claim().await.unwrap().as_deref(), Some(id));
    let w = w.clone();
    let id = id.to_owned();
    tokio::spawn(async move { w.execute(&id).await.unwrap() })
}

async fn check_temp(f: &Fixture, id: &str, bank: &[Vec<u8>]) {
    let rows=sqlx::query("SELECT ordinal,start_char,end_char,file_path FROM tts_job_chunks WHERE job_id=? AND status='done' ORDER BY ordinal")
        .bind(id).fetch_all(&f.w.pool).await.unwrap();
    assert_eq!(rows.len(), bank.len());
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.get::<i64, _>("ordinal"), i as i64);
        assert_eq!(row.get::<i64, _>("start_char"), CUTS[i] as i64);
        assert_eq!(row.get::<i64, _>("end_char"), CUTS[i + 1] as i64);
        let path = f.w.files.resolve(row.get("file_path")).unwrap();
        assert!(
            std::fs::read(path).unwrap() == bank[i],
            "temporary block {i}"
        );
    }
}

async fn check_publication(f: &Fixture, section: &str, stage: &[u8]) {
    let row =
        sqlx::query("SELECT id,file_path,chunk_map_json FROM audio_renditions WHERE section_id=?")
            .bind(section)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    let path = f.w.files.resolve(row.get("file_path")).unwrap();
    assert!(std::fs::read(&path).unwrap() == stage);
    let map: Vec<Value> = serde_json::from_str(row.get("chunk_map_json")).unwrap();
    assert_eq!(map.len(), CUTS.len() - 1);
    for (entry, w) in map.iter().zip(CUTS.windows(2)) {
        assert_eq!(entry["start_char"], w[0]);
        assert_eq!(entry["end_char"], w[1]);
    }
    let size = stage.len();
    let mut assembled = Vec::new();
    for start in std::iter::once(None).chain((0..size).step_by(16381).map(Some)) {
        let file = tokio::fs::File::open(&path).await.unwrap();
        let mut headers = HeaderMap::new();
        if let Some(start) = start {
            let end = (start + 16381).min(size) - 1;
            headers.insert("range", format!("bytes={start}-{end}").parse().unwrap());
        }
        let r = crate::audio::serve::opened(file, row.get("id"), headers, Method::GET)
            .await
            .unwrap();
        if let Some(start) = start {
            assert_eq!(r.status(), StatusCode::PARTIAL_CONTENT);
            let end = (start + 16381).min(size) - 1;
            assert_eq!(
                r.headers()["content-range"],
                format!("bytes {start}-{end}/{size}")
            );
            assembled.extend_from_slice(
                &axum::body::to_bytes(r.into_body(), end - start + 1)
                    .await
                    .unwrap(),
            );
        } else {
            assert_eq!(r.status(), StatusCode::OK);
            assert!(axum::body::to_bytes(r.into_body(), size).await.unwrap() == stage);
        }
    }
    assert!(assembled == stage);
}

async fn replay(run: Run, parts: &[String], bank: &[Vec<u8>], ordered: &[i16]) {
    let (tx, mut rx) = mpsc::channel(1);
    let (profiles, mut registrations) = mpsc::unbounded_channel();
    let app = Router::new()
        .route("/v1/audio/speech", post(speech))
        .route(
            "/profiles",
            post(move |mut form: axum::extract::Multipart| async move {
                let mut fields = std::collections::BTreeMap::new();
                while let Some(part) = form.next_field().await.unwrap() {
                    let key = part.name().unwrap().to_owned();
                    assert!(fields.insert(key, part.bytes().await.unwrap()).is_none());
                }
                profiles.send(fields).unwrap();
                Json(json!({"id":"remote-synthetic"}))
            }),
        )
        .with_state(tx);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let reference = run != Run::Normal;
    let voice = if reference {
        "remote-synthetic"
    } else {
        "studio-preset"
    };
    let (mut f, section, id) = studio_job(
        &url,
        &parts.concat(),
        "studio-preset",
        reference,
        if run == Run::Timeout { 10 } else { 60 },
    )
    .await;
    let gate = Arc::new(PublicationCheckpoints::default());
    f.w.publication_checkpoints = Some(gate.clone());
    let mut task = start(&f.w, &id).await;
    let mut stale = None;
    let mut attempts = vec![0; parts.len()];
    let mut next = 0;
    while next < parts.len() {
        let (body, reply) = tokio::select! {
            r=rx.recv()=>r.unwrap(),
            r=&mut task=>panic!("{run:?} exited before request {next}: {r:?}"),
        };
        let i = parts
            .iter()
            .position(|s| body["input"] == s.trim())
            .expect("unknown input");
        assert_eq!(i, next);
        assert_eq!(
            body,
            json!({"input":parts[i].trim(),"model":"omnivoice","voice":voice,"language":"zh","speed":0.9,"response_format":"mp3"})
        );
        attempts[i] += 1;
        if i == 2 && attempts[i] == 1 {
            check_temp(&f, &id, &bank[..2]).await;
            match run {
                Run::Normal => (),
                Run::Pause => f.control(&id, "pause").await,
                Run::Timeout => {
                    // Leave the response pending through the real provider deadline.
                    task.await.unwrap();
                    drop(reply);
                    assert_eq!(f.status(&id).await, "retry_wait");
                    let code: String = sqlx::query_scalar(
                        "UPDATE tts_jobs SET next_attempt_at_ms=0 WHERE id=? RETURNING error_code",
                    )
                    .bind(&id)
                    .fetch_one(&f.w.pool)
                    .await
                    .unwrap();
                    assert_eq!(code, "TIMEOUT");
                    task = start(&f.w, &id).await;
                    continue;
                }
                Run::Lease => {
                    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
                        .bind(&id)
                        .execute(&f.w.pool)
                        .await
                        .unwrap();
                    let mut other = Worker::new(f.w.pool.clone(), f.w.files.clone());
                    other.publication_checkpoints = Some(gate.clone());
                    other.recover().await.unwrap();
                    stale = Some((reply, task));
                    task = start(&other, &id).await;
                    continue;
                }
            }
        }
        if i == 3 {
            if let Some((old, owner)) = stale.take() {
                // New owner has committed block three. Return different valid
                // audio to the expired owner before allowing block four.
                assert!(old.send(bank[0].clone()).is_ok());
                owner.await.unwrap();
                check_temp(&f, &id, &bank[..3]).await;
            }
        }
        assert!(reply.send(bank[i].clone()).is_ok());
        if run == Run::Pause && i == 2 {
            task.await.unwrap();
            assert_eq!(f.status(&id).await, "paused");
            check_temp(&f, &id, &bank[..3]).await;
            f.control(&id, "resume").await;
            task = start(&f.w, &id).await;
        }
        next += 1;
    }
    tokio::select! {
        _=gate.before.notified()=>(),
        r=&mut task=>panic!("publication never reached: {r:?}"),
    }
    check_temp(&f, &id, bank).await;
    assert_eq!(registrations.len(), usize::from(reference));
    if reference {
        let fields = registrations.try_recv().unwrap();
        assert_eq!(fields.len(), 4);
        assert!(fields["name"].starts_with(b"ts_ref_"));
        assert_eq!(fields["language"], "zh");
        assert_eq!(fields["ref_text"], "合成参考");
        let wav: String = sqlx::query_scalar(
            "SELECT file_path FROM reference_voices WHERE id=(SELECT reference_voice_id FROM tts_jobs WHERE id=?)"
        ).bind(&id).fetch_one(&f.w.pool).await.unwrap();
        assert!(fields["ref_audio"] == std::fs::read(f.w.files.resolve(&wav).unwrap()).unwrap());
    }
    assert!(rx.is_empty());
    assert_eq!(
        attempts[2],
        if matches!(run, Run::Timeout | Run::Lease) {
            2
        } else {
            1
        }
    );
    // Probe the isolated file store for its process-specific staging directory.
    let (probe, _) = f.w.files.stage_file().unwrap();
    let dir = probe.path.parent().unwrap().to_owned();
    drop(probe);
    let files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap() != ".owner")
        .collect();
    assert_eq!(files.len(), 1);
    let stage = std::fs::read(&files[0]).unwrap();
    gate.enter.notify_one();
    gate.apply.notify_one();
    task.await.unwrap();
    server.abort();
    assert_eq!(f.status(&id).await, "completed");
    check_publication(&f, &section, &stage).await;
    markers::verify(ordered, &stage).await;
    eprintln!("{run:?}: {attempts:?}, {} bytes", stage.len());
}

#[tokio::test]
async fn fixed_bank_through_queue_and_publication() {
    let parts = chapter();
    let (bank, ordered) = timeout(Duration::from_secs(60), markers::bank(parts.len()))
        .await
        .unwrap();
    for run in [Run::Normal, Run::Pause, Run::Timeout, Run::Lease] {
        timeout(
            Duration::from_secs(90),
            replay(run, &parts, &bank, &ordered),
        )
        .await
        .expect("replay deadline");
    }
}

#[tokio::test]
async fn omnivoice_preset_freezes_across_demo_pause_resume_and_publication() {
    let (tx, mut rx) = mpsc::channel(1);
    let app = Router::new()
        .route("/v1/audio/speech", post(speech))
        .with_state(tx);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (f, section, old) = studio_job(&url, &"测".repeat(300), "default", false, 10).await;
    f.control(&old, "pause").await;
    let mut db = f.w.pool.begin().await.unwrap();
    let (model,preset):(String,String)=sqlx::query_as("SELECT m.id,t.id FROM tts_models m JOIN tts_presets t USING(provider_id,model_key) WHERE m.model_key='omnivoice'").fetch_one(&mut *db).await.unwrap();
    let generate = || serde_json::from_value::<Generate>(json!({"preset_id":preset})).unwrap();
    assert!(admit(&mut db, &f.user, &section, generate()).await.is_err());
    let mut ids = std::collections::HashSet::new();
    for opts in [
        json!({}),
        json!({"num_step":16}),
        json!({"seed":0}),
        json!({"num_step":16,"seed":0}),
    ] {
        let (clip, new) =
            tts::demo::enqueue_present(&mut db, &f.user, &model, "default", &opts, None, false)
                .await
                .unwrap();
        assert!(new);
        let (again, new) =
            tts::demo::enqueue_present(&mut db, &f.user, &model, "default", &opts, None, false)
                .await
                .unwrap();
        assert!(!new);
        assert_eq!(clip["id"], again["id"]);
        assert!(ids.insert(clip["id"].as_str().unwrap().to_owned()));
    }
    assert!(tts::demo::enqueue_present(
        &mut db,
        &f.user,
        &model,
        "default",
        &json!({"seed":null}),
        None,
        false
    )
    .await
    .is_err());
    assert!(rx.is_empty());
    // Keep only the combined preview for actual synthesis.
    db.rollback().await.unwrap();
    let mut db = f.w.pool.begin().await.unwrap();
    let selected = json!({"speed":0.9,"language":"zh","num_step":16,"seed":0});
    sqlx::query("UPDATE tts_presets SET options_json=? WHERE id=?")
        .bind(selected.to_string())
        .bind(&preset)
        .execute(&mut *db)
        .await
        .unwrap();
    let (_, defaults) = cloning::resolve(&mut db, &model).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&defaults).unwrap(),
        json!({"language":"zh","speed":1.0})
    );
    // Factory whole-section requests may carry options, but legacy personal
    // models still reject them during admission/resolution.
    let legacy = serde_json::from_value::<Generate>(
        json!({"model_id":model,"reference_voice_id":"ref","options":{"seed":0}}),
    )
    .unwrap();
    assert!(legacy.options_supplied);
    assert!(legacy.resolve(&mut db, None).await.is_err());
    let job = admit(&mut db, &f.user, &section, generate()).await.unwrap();
    assert!(admit(&mut db, &f.user, &section, generate()).await.is_err());
    let (clip, _) =
        tts::demo::enqueue_present(&mut db, &f.user, &model, "default", &selected, None, false)
            .await
            .unwrap();
    let demo: String = sqlx::query_scalar("SELECT job_id FROM tts_demo_clips WHERE id=?")
        .bind(clip["id"].as_str())
        .fetch_one(&mut *db)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_presets SET options_json='{}' WHERE id=?")
        .bind(&preset)
        .execute(&mut *db)
        .await
        .unwrap();
    db.commit().await.unwrap();
    let tone = sine_mp3(440., 1.).await;
    for (id, pause) in [(&demo, false), (&job, true), (&job, false)] {
        let mut task = start(&f.w, id).await;
        let (body, reply) = tokio::select! {
            r=rx.recv()=>r.unwrap(),
            _=&mut task=>panic!("expected a speech request"),
        };
        assert_eq!(body["num_step"], 16);
        assert_eq!(body["seed"], 0);
        if pause {
            f.control(id, "pause").await;
        }
        assert!(reply.send(tone.clone()).is_ok());
        task.await.unwrap();
        if pause {
            assert_eq!(f.status(id).await, "paused");
            f.control(id, "resume").await;
        }
    }
    server.abort();
    let mut db = f.w.pool.begin().await.unwrap();
    let audio = crate::audio::renditions::view(&mut db, &f.user, &section)
        .await
        .unwrap();
    assert_eq!(audio["items"][0]["options"], selected);
    assert_eq!(
        audio["items"][0]["omnivoice_request"],
        json!({"source":"frozen_options","upstream_confirmed":false,"num_step":16,"seed":0})
    );
}

#[tokio::test]
async fn planner_replay_pause_takeover_and_publication() {
    let (tx, mut rx) = mpsc::channel(1);
    let app = Router::new()
        .route("/v1/audio/speech", post(speech))
        .with_state(tx);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let parts = [
        "  標籤：微光 海岸🪸\r\n",
        "第12章 露台\r\n\r\n",
        "她说：「树梢上有 3.14 米长的影子……」  ",
    ];
    let (f, section, old) = studio_job(&url, &parts.concat(), "default", false, 10).await;
    f.control(&old, "pause").await;
    let pool = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(pool)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let path = format!("/sections/{section}/generate");
    let body = json!({"preset_id":preset});
    let enabled = ["vs-zh-v1"];
    for bad in [
        vec!["vs-zh-v3"],
        vec!["cosy-zh-v2"],
        vec!["vs-zh-v1", "vs-zh-v1"],
        vec!["vs-zh-v1,vs-zh-v1"],
    ] {
        assert_eq!(
            h.planner_post(&path, &body, "invalid-key", &bad).await.0,
            422
        );
    }
    let (s, v) = h.planner_post(&path, &body, "planner-key", &enabled).await;
    assert_eq!(s, 201, "{v}");
    let id = v["id"].as_str().unwrap();
    assert_eq!(
        h.planner_post(&path, &body, "planner-key", &[]).await.0,
        422
    );
    assert_eq!(
        h.planner_post(&path, &body, "second-key", &enabled).await.0,
        409
    );
    let batch = format!("/books/{}/generate-batch", f.book);
    let scope = json!({"scope":{"kind":"book"},"preset_id":preset,"skip_existing":false});
    let preview = format!("{batch}/preview");
    let (_, view) = h
        .planner_post(&preview, &scope, "preview-key", &enabled)
        .await;
    assert_eq!(view["already_queued"], 1);
    let second = f.section("草叶下有一只蛙。").await;
    let (_, view) = h
        .planner_post(&preview, &scope, "preview-key", &enabled)
        .await;
    assert_eq!(view["will_queue"], 1);
    let (s, b) = h.planner_post(&batch, &scope, "batch-key", &enabled).await;
    assert_eq!(s, 201, "{b}");
    assert_eq!(b["queued"], 1);
    assert_eq!(
        h.planner_post(&batch, &scope, "batch-key", &[]).await.0,
        422
    );
    let queued: String = sqlx::query_scalar(
        "SELECT id FROM tts_jobs WHERE section_id=? AND planner_json IS NOT NULL",
    )
    .bind(second)
    .fetch_one(pool)
    .await
    .unwrap();
    let mp3 = sine_mp3(700., 0.5).await;
    let run = start(&f.w, id).await;
    let receive = async |rx: &mut mpsc::Receiver<Post>, i: usize| {
        let (packet, reply) = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            packet,
            json!({"input":parts[i].trim(),"model":"omnivoice","voice":"default","language":"zh","speed":0.9,"response_format":"mp3"})
        );
        reply
    };
    let first = receive(&mut rx, 0).await;
    f.control(id, "pause").await;
    first.send(mp3.clone()).unwrap();
    run.await.unwrap();
    assert_eq!(f.status(id).await, "paused");
    let cuts = async || {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT start_char,end_char FROM tts_job_chunks WHERE job_id=? ORDER BY ordinal",
        )
        .bind(id)
        .fetch_all(pool)
        .await
        .unwrap()
    };
    let frozen = cuts().await;
    assert_eq!(frozen.len(), 3);
    sqlx::query("UPDATE tts_providers SET chunk_chars=300 WHERE kind='voicestudio'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE tts_presets SET options_json=json_set(options_json,'$.language','en') WHERE id=?",
    )
    .bind(&preset)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(
        h.planner_post(&path, &body, "planner-key", &enabled)
            .await
            .1,
        v
    );
    assert_eq!(
        h.planner_post(&path, &body, "english-key", &enabled)
            .await
            .0,
        422
    );
    assert_eq!(
        h.planner_post(&batch, &scope, "batch-key", &enabled)
            .await
            .1,
        b
    );
    f.control(id, "resume").await;
    let stale = start(&f.w, id).await;
    let pending = receive(&mut rx, 1).await;
    stale.abort();
    let _ = stale.await;
    drop(pending);
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let other = Worker::new(pool.clone(), f.w.files.clone());
    other.recover().await.unwrap();
    start(&other, id).await.await.unwrap();
    assert_eq!(f.status(id).await, "paused");
    assert!(rx.is_empty());
    f.control(id, "resume").await;
    let task = start(&other, id).await;
    for i in 1..3 {
        let reply = receive(&mut rx, i).await;
        assert_eq!(cuts().await, frozen);
        reply.send(mp3.clone()).unwrap();
    }
    task.await.unwrap();
    assert_eq!(f.status(id).await, "completed");
    let (map,policy,done,total):(String,String,i64,i64)=sqlx::query_as("SELECT a.chunk_map_json,a.planner_json,j.chars_done,j.chars_total FROM audio_renditions a JOIN tts_jobs j ON a.section_id=j.section_id WHERE j.id=? AND j.planner_json=a.planner_json AND a.synthesis_identity IS NOT NULL").bind(id).fetch_one(pool).await.unwrap();
    assert_eq!(done, total);
    assert_eq!(done, parts.concat().chars().count() as i64);
    assert_eq!(
        serde_json::from_str::<Value>(&policy).unwrap()["chunk_chars"],
        240
    );
    let map: Value = serde_json::from_str(&map).unwrap();
    assert_eq!(
        map[1]["spoken_start_utf16"],
        parts[0].encode_utf16().count()
    );
    // Rechecking a published asset inherits the same policy and proof
    // without accessing a real STT service.
    sqlx::query("UPDATE tts_providers SET health_status='ok'")
        .execute(pool)
        .await
        .unwrap();
    fixes::quality::configure(&f, "offline").await;
    let (source, rev): (String, String) =
        sqlx::query_as("SELECT id,section_revision_id FROM audio_renditions")
            .fetch_one(pool)
            .await
            .unwrap();
    let (s, check) = fixes::quality::post(
        &h,
        &format!("/jobs/audio/{source}/check"),
        &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
        1,
        "planner-check",
    )
    .await;
    assert_eq!(s, 200, "{check}");
    let check = check["job_id"].as_str().unwrap();
    sqlx::query("UPDATE tts_quality SET source_digest=(SELECT media_sha256 FROM audio_renditions) WHERE job_id=?").bind(check).execute(pool).await.unwrap();
    assert!(local::repairable(&mut pool.acquire().await.unwrap(), check)
        .await
        .unwrap());
    sqlx::query("UPDATE tts_jobs SET planner_json=NULL WHERE id=?")
        .bind(check)
        .execute(pool)
        .await
        .unwrap();
    assert!(
        !local::repairable(&mut pool.acquire().await.unwrap(), check)
            .await
            .unwrap()
    );
    f.control(check, "cancel").await;
    sqlx::query("UPDATE tts_voices SET present=0")
        .execute(pool)
        .await
        .unwrap();
    f.run(&queued).await;
    assert_eq!(f.status(&queued).await, "failed");
    assert!(rx.is_empty());
    server.abort();
}

#[tokio::test]
async fn planner_mixed_batch_preflight_is_atomic_and_bounded() {
    let (tx, rx) = mpsc::channel(1);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/v1/audio/speech", post(speech))
        .with_state(tx);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (f, first, old) = studio_job(&url, "海边有一盏灯。", "default", false, 10).await;
    f.control(&old, "pause").await;
    let pool = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(pool)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let batch = format!("/books/{}/generate-batch", f.book);
    let preview = format!("{batch}/preview");
    let enabled = ["vs-zh-v1"];
    let scope = |ids: &[String]| json!({"scope":{"kind":"sections","section_ids":ids},"preset_id":preset,"skip_existing":false});
    for text in [
        "舟".repeat(48641),
        "第十章 露台\n".repeat(513),
        "舟".repeat(60801),
    ] {
        let id = f.section(&text).await;
        assert_eq!(
            h.planner_post(&preview, &scope(&[id]), "long-preview", &enabled)
                .await
                .0,
            200
        );
    }
    for text in ["9".repeat(86), "9".repeat(60000)] {
        let bad = f.section(&text).await;
        let input = scope(&[first.clone(), bad.clone()]);
        for path in [&preview, &batch] {
            assert_eq!(
                h.planner_post(path, &input, "mixed-key", &enabled).await.0,
                422
            );
        }
        assert_eq!(
            h.planner_post(
                &format!("/sections/{bad}/generate"),
                &json!({"preset_id":preset}),
                "single-key",
                &enabled
            )
            .await
            .0,
            422
        );
        assert_eq!(
            h.planner_post(&preview, &input, "preview-key", &[]).await.0,
            200
        );
    }
    let mut ids = vec![f.section("白云。").await];
    for _ in 1..32 {
        ids.push(f.section("浅滩。").await);
    }
    assert_eq!(
        h.planner_post(&preview, &scope(&ids), "cap-test", &enabled)
            .await
            .1["will_queue"],
        32
    );
    ids.push(f.section("红岩。").await);
    for path in [&preview, &batch] {
        assert_eq!(
            h.planner_post(path, &scope(&ids), "cap-test", &enabled)
                .await
                .0,
            422
        );
    }
    assert_eq!(
        h.planner_post(&preview, &scope(&ids), "cap-test", &[])
            .await
            .1["will_queue"],
        33
    );
    assert_eq!(
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT count(*),(SELECT count(*) FROM tts_batches) FROM tts_jobs"
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        (1, 0)
    );
    assert!(f.w.claim().await.unwrap().is_none());
    assert!(rx.is_empty());
    ids.pop();
    assert_eq!(
        h.planner_post(&batch, &scope(&ids), "cap-test", &enabled)
            .await
            .1["queued"],
        32
    );
    server.abort();
}

#[tokio::test]
async fn planner_personal_crash_budget_preserves_last_error_and_explicit_retry() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (status, code) in [
        (StatusCode::NOT_FOUND, "VOICE_NOT_FOUND"),
        (StatusCode::INTERNAL_SERVER_ERROR, "UNAVAILABLE"),
    ] {
        let uploads = Arc::new(AtomicUsize::new(0));
        let count = uploads.clone();
        let (tx, mut rx) = mpsc::channel::<oneshot::Sender<()>>(1);
        let app = Router::new()
            .route(
                "/profiles",
                post(move || async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"id":"test-private"}))
                }),
            )
            .route(
                "/v1/audio/speech",
                post(move |Json(body): Json<Value>| {
                    let tx = tx.clone();
                    async move {
                        assert_eq!(body["voice"], "test-private");
                        assert!(body.get("planner").is_none());
                        let (reply, wait) = oneshot::channel();
                        tx.send(reply).await.unwrap();
                        let _ = wait.await;
                        (status, Json(json!({"error":{"code":"voice_not_found"}})))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (f, section, old) = studio_job(&url, "海风。", "default", true, 10).await;
        f.control(&old, "pause").await;
        let pool = &f.w.pool;
        let (model,reference):(String,String)=sqlx::query_as("SELECT m.id,j.reference_voice_id FROM tts_jobs j JOIN tts_models m ON m.provider_id=j.provider_id WHERE j.id=?").bind(&old).fetch_one(pool).await.unwrap();
        let h = fixes::Http::new(&f).await;
        let (s, v) = h
            .planner_post(
                &format!("/sections/{section}/generate"),
                &json!({"model_id":model,"reference_voice_id":reference}),
                "private-key",
                &["vs-zh-v1"],
            )
            .await;
        assert_eq!(s, 201, "{v}");
        let id = v["id"].as_str().unwrap();
        for n in 1..=3 {
            let worker = Worker::new(pool.clone(), f.w.files.clone());
            worker.recover().await.unwrap();
            if n > 1 {
                assert_eq!(worker.claim().await.unwrap().as_deref(), Some(id));
                worker.execute(id).await.unwrap();
                assert!(rx.is_empty());
                assert_eq!(
                    sqlx::query_scalar::<_, String>("SELECT error_code FROM tts_jobs WHERE id=?")
                        .bind(id)
                        .fetch_one(pool)
                        .await
                        .unwrap(),
                    "TTS_UNCERTAIN"
                );
                f.control(id, "resume").await;
            }
            let task = start(&worker, id).await;
            let reply = timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            if n < 3 {
                task.abort();
                let _ = task.await;
                drop(reply);
                sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
                    .bind(id)
                    .execute(pool)
                    .await
                    .unwrap();
            } else {
                reply.send(()).unwrap();
                task.await.unwrap();
            }
        }
        assert_eq!(uploads.load(Ordering::SeqCst), 1);
        let row=sqlx::query("SELECT j.status,j.error_code,j.next_attempt_at_ms,j.reference_rebind_count,c.planner_sends FROM tts_jobs j JOIN tts_job_chunks c ON j.id=c.job_id WHERE j.id=?").bind(id).fetch_one(pool).await.unwrap();
        assert_eq!(row.get::<&str, _>("status"), "failed");
        assert_eq!(row.get::<&str, _>("error_code"), code);
        assert!(row.get::<Option<i64>, _>("next_attempt_at_ms").is_none());
        assert_eq!(row.get::<i64, _>("reference_rebind_count"), 0);
        assert_eq!(row.get::<i64, _>("planner_sends"), 3);
        f.control(id, "retry").await;
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT planner_sends FROM tts_job_chunks WHERE job_id=?")
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap(),
            0
        );
        sqlx::query("UPDATE tts_models SET clone_enabled=0")
            .execute(pool)
            .await
            .unwrap();
        f.run(id).await;
        assert_eq!(f.status(id).await, "failed");
        assert!(rx.is_empty());
        assert_eq!(uploads.load(Ordering::SeqCst), 1);
        server.abort();
    }
}

#[tokio::test]
async fn planner_final_crash_fails_before_reference_registration() {
    let (tx, rx) = mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(move || async move {
        tx.send(()).unwrap();
        StatusCode::BAD_REQUEST
    });
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for (split, sends) in [(false, 3), (true, 1)] {
        let (f, section, old) =
            studio_model_job(&url, "海风。", "named", true, 10, "qwen3-tts").await;
        f.control(&old, "pause").await;
        let db = &f.w.pool;
        let (model,reference):(String,String)=sqlx::query_as("SELECT m.id,j.reference_voice_id FROM tts_jobs j JOIN tts_models m ON m.provider_id=j.provider_id WHERE j.id=?").bind(&old).fetch_one(db).await.unwrap();
        let h = fixes::Http::new(&f).await;
        let (status, v) = h
            .planner_post(
                &format!("/sections/{section}/generate"),
                &json!({"model_id":model,"reference_voice_id":reference}),
                "last-crash",
                &["vs-zh-v1"],
            )
            .await;
        assert_eq!(status, 201, "{v}");
        let id = v["id"].as_str().unwrap();
        assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(id));
        sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0,chunks_total=1 WHERE id=?")
            .bind(id)
            .execute(db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,planner_sends,qwen_split,sending)
            VALUES(?,0,0,3,'pending',?,?,1)").bind(id).bind(sends).bind(split).execute(db).await.unwrap();
        f.w.recover().await.unwrap();
        f.run(id).await;
        assert!(rx.is_empty());
        assert!(sqlx::query_scalar::<_,bool>(
            "SELECT j.status='failed' AND j.error_code='INVALID_REQUEST' AND j.error_message='中文分句请求次数已用尽'
                AND j.lease_owner IS NULL AND j.finished_at_ms IS NOT NULL AND c.sending=0 AND c.planner_sends=?
             FROM tts_jobs j JOIN tts_job_chunks c ON j.id=c.job_id WHERE j.id=?")
             .bind(sends).bind(id).fetch_one(db).await.unwrap());
        assert!(f.w.claim().await.unwrap().is_none());
    }
    server.abort();
}

#[tokio::test]
async fn planner_active_source_gate_checks_adapter_inputs_and_limits() {
    let tone = sine_mp3(400., 0.5).await;
    for (patch, allow) in [
        ("label='新名称',max_concurrency=2,chunk_chars=300", true),
        ("chunk_chars=100", false),
        ("secret_envelope=NULL", false),
        ("base_url='http://127.0.0.1:1'", false),
        ("enabled=0", false),
    ] {
        let (tx, mut rx) = mpsc::channel(1);
        let app = Router::new()
            .route("/v1/audio/speech", post(speech))
            .with_state(tx);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (f, section, old) =
            studio_job(&url, "第1章 朝雾\n群鸟归巢。", "default", false, 10).await;
        f.control(&old, "pause").await;
        let pool = &f.w.pool;
        let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
            .bind(&old)
            .fetch_one(pool)
            .await
            .unwrap();
        let h = fixes::Http::new(&f).await;
        let (_, v) = h
            .planner_post(
                &format!("/sections/{section}/generate"),
                &json!({"preset_id":preset}),
                "source-key",
                &["vs-zh-v1"],
            )
            .await;
        let id = v["id"].as_str().unwrap();
        let task = start(&f.w, id).await;
        let (_, reply) = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        sqlx::query(&format!(
            "UPDATE tts_providers SET version=version+1,{patch} WHERE kind='voicestudio'"
        ))
        .execute(pool)
        .await
        .unwrap();
        reply.send(tone.clone()).unwrap();
        if allow {
            let (_, reply) = timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            reply.send(tone.clone()).unwrap();
        }
        task.await.unwrap();
        assert_eq!(
            f.status(id).await,
            if allow { "completed" } else { "failed" }
        );
        assert!(rx.is_empty());
        server.abort();
    }
}

#[tokio::test]
async fn planner_long_section_uses_resolved_model_and_double_count() {
    let (f, section, old) = studio_model_job(
        "http://127.0.0.1:1",
        &"浪".repeat(60000),
        "named",
        false,
        10,
        "qwen3-tts",
    )
    .await;
    f.control(&old, "pause").await;
    let pool = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(pool)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let batch = format!("/books/{}/generate-batch", f.book);
    let preview = format!("{batch}/preview");
    let path = format!("/sections/{section}/generate");
    let enabled = ["vs-zh-v1"];
    let input = json!({"scope":{"kind":"book"},"preset_id":preset,"skip_existing":false});
    let single = json!({"preset_id":preset});
    assert_eq!(
        h.planner_post(&preview, &input, "long-preview", &enabled)
            .await
            .1["will_queue"],
        1
    );
    sqlx::query("UPDATE tts_models SET capabilities_json=json_set(capabilities_json,'$.count_rule','cjk_double','$.max_input_chars',1) WHERE model_key='qwen3-tts'").execute(pool).await.unwrap();
    for endpoint in [&preview, &batch] {
        assert_eq!(
            h.planner_post(endpoint, &input, "long-batch", &enabled)
                .await
                .0,
            422
        );
    }
    assert_eq!(
        h.planner_post(&path, &single, "long-section", &enabled)
            .await
            .0,
        422
    );
    sqlx::query("UPDATE tts_models SET capabilities_json=json_set(capabilities_json,'$.max_input_chars',179) WHERE model_key='qwen3-tts'").execute(pool).await.unwrap();
    assert_eq!(
        h.planner_post(&path, &single, "long-section", &enabled)
            .await
            .0,
        201
    );
    assert_eq!(
        h.planner_post(&preview, &input, "long-preview", &enabled)
            .await
            .1["already_queued"],
        1
    );
}

#[tokio::test]
async fn frozen_qwen_replays_old_controls_but_new_admission_rejects_them() {
    let (tx, mut rx) = mpsc::channel(1);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/v1/audio/speech", post(speech))
        .with_state(tx);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (f, _, id) =
        studio_model_job(&url, &"测".repeat(300), "named", false, 10, "qwen3-tts").await;
    let old = json!({"speed":0.9,"language":"zh","instructions":"test"});
    sqlx::query("UPDATE tts_jobs SET studio_policy=0,options_json=? WHERE id=?")
        .bind(old.to_string())
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_presets SET options_json=? WHERE model_key='qwen3-tts'")
        .bind(old.to_string())
        .execute(&f.w.pool)
        .await
        .unwrap();
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let mut db = f.w.pool.acquire().await.unwrap();
    assert!(tts::presets::resolve(&mut db, &preset, None).await.is_err());
    assert!(tts::presets::grant_model(&mut db, &preset, None, true)
        .await
        .is_ok());
    drop(db);
    let tone = sine_mp3(440., 1.).await;
    for pause in [true, true, true, false] {
        let mut task = start(&f.w, &id).await;
        let (body, reply) =
            tokio::select! {r=rx.recv()=>r.unwrap(),_=&mut task=>panic!("expected speech")};
        assert_eq!(body["speed"], 0.9);
        assert_eq!(body["instructions"], "test");
        if pause {
            f.control(&id, "pause").await;
        }
        assert!(reply.send(tone.clone()).is_ok());
        task.await.unwrap();
        if pause {
            f.control(&id, "resume").await;
        }
    }
    assert_eq!(f.status(&id).await, "completed");
    let (source, rev, identity): (String, String, String) =
        sqlx::query_as("SELECT id,section_revision_id,synthesis_identity FROM audio_renditions")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    assert!(serde_json::from_str::<Value>(&identity)
        .unwrap()
        .get("studio_policy")
        .is_none());
    fixes::quality::configure(&f, "unused").await;
    let h = fixes::Http::new(&f).await;
    let (status, check) = fixes::quality::post(
        &h,
        &format!("/jobs/audio/{source}/check"),
        &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
        1,
        "legacy-check",
    )
    .await;
    assert_eq!(status, 200);
    let check = check["job_id"].as_str().unwrap();
    let mut db = f.w.pool.acquire().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT studio_policy FROM tts_jobs WHERE id=?")
            .bind(check)
            .fetch_one(&mut *db)
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE tts_quality SET source_digest=(SELECT media_sha256 FROM audio_renditions WHERE id=?) WHERE job_id=?").bind(source).bind(check).execute(&mut *db).await.unwrap();
    assert!(tts::queue::local::repairable(&mut db, check).await.unwrap());
    server.abort();
}

#[tokio::test]
async fn vox_second_chunk_rejected_before_admission_and_before_reference_upload() {
    let (tx, rx) = mpsc::channel(4);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(move || async move {
        tx.send(()).await.unwrap();
        StatusCode::BAD_REQUEST
    });
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let text = format!("{}(aside)正文", "甲".repeat(100));
    let (f, _, id) = studio_model_job(&url, &text, "named", true, 10, "voxcpm2").await;
    let pool = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
    // A provider change can alter boundaries after admission.
    sqlx::query("UPDATE tts_providers SET chunk_chars=100 WHERE kind='voicestudio'")
        .execute(pool)
        .await
        .unwrap();
    let section = f.section(&text).await;
    let h = fixes::Http::new(&f).await;
    let batch = format!("/books/{}/generate-batch", f.book);
    let scope = json!({"scope":{"kind":"sections","section_ids":[section]},"preset_id":preset,"skip_existing":false});
    for path in [&batch, &format!("{batch}/preview")] {
        let (status, body) = h.planner_post(path, &scope, "vox-batch", &[]).await;
        assert_eq!(status, 422);
        assert!(body.to_string().contains("VoxCPM2"));
    }
    assert_eq!(
        h.planner_post(
            &format!("/sections/{section}/generate"),
            &json!({"preset_id":preset}),
            "vox-single",
            &[]
        )
        .await
        .0,
        422
    );
    start(&f.w, &id).await.await.unwrap();
    assert_eq!(f.status(&id).await, "failed");
    assert!(rx.is_empty());
    server.abort();
}

#[tokio::test]
async fn qwen_budget_splits_once_and_resumes_only_pending_audio() {
    let tone = sine_mp3(440., 1.).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = Router::new().route("/v1/audio/speech",post(move |Json(body):Json<Value>| {
        let n = calls.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        let bytes = tone.clone();
        tx.send(body["input"].as_str().unwrap().to_owned()).unwrap();
        async move {
            match n {
                1 => (StatusCode::BAD_REQUEST,Json(json!({"error":{"code":null,"message":"Qwen3-TTS reached its generation budget before confirmed completion. Split the text or shorten the reference audio; the operator can configure VOICESTUDIO_QWEN_MAX_SEQ_LEN and VOICESTUDIO_QWEN_MAX_NEW_TOKENS."}}))).into_response(),
                3 => (StatusCode::BAD_REQUEST,Json(json!({"error":{"code":"qwen_generation_budget_exhausted","message":"private diagnostic"}}))).into_response(),
                _ => ([("content-type","audio/mpeg")],bytes).into_response()
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let a = "甲".repeat(90);
    let b = format!("{}。", "乙".repeat(44));
    let c = format!("{}。", "丙".repeat(44));
    let d = "丁".repeat(10);
    let text = format!("{a}{b}{c}{d}");
    let (f, _, id) = studio_model_job(&url, &text, "named", false, 10, "qwen3-tts").await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "failed");
    for expected in [a.clone(), format!("{b}{c}"), b.clone(), c.clone()] {
        assert_eq!(rx.try_recv().unwrap(), expected);
    }
    assert!(rx.try_recv().is_err());
    let row = sqlx::query(
        "SELECT chunks_total,chunks_done,chars_done,error_message FROM tts_jobs WHERE id=?",
    )
    .bind(&id)
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(row.get::<i64, _>("chunks_total"), 4);
    assert_eq!(row.get::<i64, _>("chunks_done"), 2);
    assert_eq!(row.get::<i64, _>("chars_done"), 135);
    assert_eq!(
        row.get::<String, _>("error_message"),
        tts::AdapterError::QwenBudget.safe_message()
    );
    f.control(&id, "retry").await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "completed");
    assert_eq!(rx.try_recv().unwrap(), c);
    assert_eq!(rx.try_recv().unwrap(), d);
    assert!(rx.try_recv().is_err());
    let map: String = sqlx::query_scalar("SELECT chunk_map_json FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let map: Vec<Value> = serde_json::from_str(&map).unwrap();
    assert_eq!(map.len(), 4);
    for (entry, range) in map.iter().zip([0, 90, 135, 180, 190].windows(2)) {
        assert_eq!(entry["start_char"], range[0]);
        assert_eq!(entry["end_char"], range[1]);
    }
    server.abort();
}

#[tokio::test]
async fn qwen_old_pending_range_is_capped_before_first_send_and_other_400_stops() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app=Router::new().route("/v1/audio/speech",post(move |Json(body):Json<Value>| {
        tx.send(body["input"].as_str().unwrap().chars().count()).unwrap();
        async {
            (StatusCode::BAD_REQUEST,Json(json!({"error":{"type":"invalid_request_error","param":"input","code":null,"message":"unsupported language"}})))
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (f, _, id) =
        studio_model_job(&url, &"海".repeat(482), "named", false, 10, "qwen3-tts").await;
    let db = &f.w.pool;
    sqlx::query("UPDATE tts_jobs SET status='failed',chunks_total=3,chunks_done=1,chars_done=232,chars_total=482 WHERE id=?")
        .bind(&id).execute(db).await.unwrap();
    sqlx::query(
        "INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status)
        VALUES(?1,0,0,232,'done'),(?1,1,232,462,'pending'),(?1,2,462,482,'pending')",
    )
    .bind(&id)
    .execute(db)
    .await
    .unwrap();
    f.control(&id, "retry").await;
    f.run(&id).await;
    assert_eq!(f.status(&id).await, "failed");
    assert_eq!(rx.try_recv().unwrap(), 90);
    assert!(rx.is_empty());
    let spans: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT ordinal,start_char,end_char FROM tts_job_chunks WHERE job_id=? ORDER BY ordinal",
    )
    .bind(&id)
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        spans,
        [
            (0, 0, 232),
            (1, 232, 322),
            (2, 322, 412),
            (3, 412, 462),
            (4, 462, 482)
        ]
    );
    server.abort();
}

#[tokio::test]
async fn qwen_planner_counts_both_children_against_original_three_sends() {
    let tone = sine_mp3(440., 1.).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let input = body["input"].as_str().unwrap();
            tx.send(input.to_owned()).unwrap();
            let response = if input.contains('山') && input.contains('海') {
                let error = json!({"error":{"code":"qwen_generation_budget_exhausted"}});
                (StatusCode::BAD_REQUEST, Json(error)).into_response()
            } else if input.contains('山') {
                ([("content-type", "audio/mpeg")], tone.clone()).into_response()
            } else {
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            };
            async move { response }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let a = format!("{}。", "山".repeat(29));
    let b = format!("{}。", "海".repeat(29));
    let text = format!("{a}{b}");
    let (f, section, old) = studio_model_job(&url, &text, "named", false, 10, "qwen3-tts").await;
    f.control(&old, "pause").await;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let (status, job) = h
        .planner_post(
            &format!("/sections/{section}/generate"),
            &json!({"preset_id":preset}),
            "qwen-bounded",
            &["vs-zh-v1"],
        )
        .await;
    assert_eq!(status, 201);
    let id = job["id"].as_str().unwrap();
    f.run(id).await;
    assert_eq!(f.status(id).await, "failed");
    for expected in [text, a, b] {
        assert_eq!(rx.try_recv().unwrap(), expected);
    }
    assert!(rx.is_empty());
    let progress: (i64, i64, Option<i64>) = sqlx::query_as(
        "SELECT chunks_done,chunks_total,next_attempt_at_ms FROM tts_jobs WHERE id=?",
    )
    .bind(id)
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(progress, (1, 2, None));
    server.abort();
}

#[tokio::test]
async fn cosy_narration_routes_freeze_readings_and_publish_original_ranges() {
    let tone = sine_mp3(420., 0.8).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            tx.send(body).unwrap();
            let bytes = tone.clone();
            async move { ([("content-type", "audio/mpeg")], bytes) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let first = "  重阳节那天，长河两岸都开满了金黄色的菊花。🪷\r\n\r\n";
    let second = "守将并无降魏之心，城外的气温却下降了。";
    let text = format!("{first}{second}");
    let (f, section, old) = studio_model_job(&url, &text, "named", false, 10, "cosyvoice").await;
    f.control(&old, "pause").await;
    let pool = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(pool)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let path = format!("/sections/{section}/generate");
    let batch = format!("/books/{}/generate-batch", f.book);
    let preview = format!("{batch}/preview");
    let rev: String = sqlx::query_scalar("SELECT current_revision_id FROM sections WHERE id=?")
        .bind(&section)
        .fetch_one(pool)
        .await
        .unwrap();
    let body = json!({"preset_id":preset,"cosy_readings":"重阳 chong2 -","cosy_seed":0,"cosy_readings_revision_id":rev});
    let hdr = ["cosy-zh-v2"];
    let mut stale = body.clone();
    stale["cosy_readings_revision_id"] = json!("older");
    assert_eq!(
        h.planner_post(&path, &stale, "cv-single-key", &hdr).await.0,
        412
    );
    let no_hints = json!({"preset_id":preset,"cosy_readings_revision_id":rev});
    assert_eq!(
        h.planner_post(&path, &no_hints, "cv-no-hints", &hdr)
            .await
            .0,
        422
    );
    for bad in [
        json!(-1),
        json!(2147483648i64),
        json!(7.5),
        json!(null),
        json!("42"),
    ] {
        let b = json!({"preset_id":preset,"cosy_seed":bad});
        assert_eq!(
            h.planner_post(&path, &b, "cv-seed-invalid", &hdr).await.0,
            422
        );
    }
    let only_seed = json!({"preset_id":preset,"cosy_seed":42});
    let located = json!({"preset_id":preset,"cosy_seed":1986,"cosy_seed_phrases":"7 无降魏之心"});
    for head in [&[][..], &["vs-zh-v1"][..]] {
        assert_eq!(
            h.planner_post(&path, &located, "cv-locate-invalid", head)
                .await
                .0,
            422
        );
        assert_eq!(
            h.planner_post(&path, &only_seed, "cv-seed-invalid", head)
                .await
                .0,
            422
        );
    }
    for bad in [
        json!(null),
        json!(""),
        json!("重阳 [ch][óng] -"),
        json!("重阳 chong2 -\n重阳 - -"),
    ] {
        let b = json!({"preset_id":preset,"cosy_readings":bad});
        assert_eq!(h.planner_post(&path, &b, "cv-invalid", &hdr).await.0, 422);
    }
    for head in [&[][..], &["vs-zh-v1"], &["cosy-zh-v2", "vs-zh-v1"]] {
        assert_eq!(
            h.planner_post(&path, &body, "cv-invalid", head).await.0,
            422
        );
    }
    assert_eq!(
        h.planner_post(
            &path,
            &json!({"preset_id":preset,"unknown":true}),
            "cv-invalid",
            &hdr
        )
        .await
        .0,
        422
    );
    let (status, job) = h.planner_post(&path, &body, "cv-single-key", &hdr).await;
    assert_eq!(status, 201, "{job}");
    assert_eq!(
        h.planner_post(&path, &stale, "cv-single-key", &hdr).await.0,
        422
    );
    assert_eq!(
        h.planner_post(&path, &body, "cv-single-key", &hdr).await.1,
        job
    );
    let mut changed = body.clone();
    changed["cosy_seed"] = json!(1986);
    assert_eq!(
        h.planner_post(&path, &changed, "cv-single-key", &hdr)
            .await
            .0,
        422
    );
    changed = body.clone();
    changed["cosy_readings"] = json!("重阳 zhong4 -");
    assert_eq!(
        h.planner_post(&path, &changed, "cv-single-key", &hdr)
            .await
            .0,
        422
    );
    assert_eq!(
        h.planner_post(
            &path,
            &json!({"preset_id":preset}),
            "cv-single-key",
            &["vs-zh-v1"]
        )
        .await
        .0,
        422
    );
    let scope = json!({"scope":{"kind":"book"},"preset_id":preset,"skip_existing":false,"cosy_readings":"重阳 chong2 -","cosy_seed":0});
    let mut different = scope.clone();
    different["cosy_seed"] = json!(2147483647i64);
    assert_eq!(
        h.planner_post(&preview, &different, "pre", &hdr).await.1["already_queued"],
        0
    );
    let mut invalid = scope.clone();
    invalid["cosy_seed"] = Value::Null;
    for route in [&preview, &batch] {
        assert_eq!(
            h.planner_post(route, &invalid, "bad-seed", &hdr).await.0,
            422
        );
    }
    assert_eq!(
        h.planner_post(&preview, &scope, "pre", &hdr).await.1["already_queued"],
        1
    );
    let id = job["id"].as_str().unwrap();
    f.run(id).await;
    assert_eq!(f.status(id).await, "completed");
    for input in [
        first.trim().replacen('重', "[ch][óng]", 1),
        second.replacen('降', "[x][iáng]", 1),
    ] {
        let wire = rx.try_recv().unwrap();
        assert_eq!(wire["input"], input);
        assert_eq!(wire["model"], "cosyvoice");
        assert!(wire.get("cosy_readings").is_none());
        assert_eq!(wire["seed"], 0);
        assert!(wire.get("cosy_seed").is_none());
    }
    assert!(rx.is_empty());
    let (map,policy,done,total,duration):(String,String,i64,i64,i64)=sqlx::query_as(
       "SELECT a.chunk_map_json,a.planner_json,j.chars_done,j.chars_total,a.duration_ms FROM audio_renditions a JOIN tts_jobs j ON a.section_id=j.section_id WHERE j.id=? AND j.planner_json=a.planner_json AND a.synthesis_identity IS NOT NULL")
        .bind(id).fetch_one(pool).await.unwrap();
    assert!(duration >= 1900, "paragraph silence is missing");
    assert_eq!(done, total);
    assert_eq!(done, text.chars().count() as i64);
    let frozen: Value = serde_json::from_str(&policy).unwrap();
    assert_eq!(frozen["version"], "cosy-zh-v2");
    assert_eq!(frozen["cosy_readings"], "重阳 chong2 -");
    assert_eq!(frozen["cosy_seed"], 0);
    let map: Value = serde_json::from_str(&map).unwrap();
    assert_eq!(map[0]["end_char"], first.chars().count());
    assert_eq!(map[1]["spoken_start_utf16"], first.encode_utf16().count());
    assert_eq!(map[1]["end_char"], text.chars().count());
    assert_eq!(map[0]["end_sample"], map[1]["start_sample"]);
    let mut db = pool.begin().await.unwrap();
    let view = crate::audio::renditions::view(&mut db, &f.user, &section)
        .await
        .unwrap();
    let item = &view["items"][0];
    assert_eq!(item["planner_version"], "cosy-zh-v2");
    let job = views::project(
        &mut db,
        &sqlx::query(&format!("{} WHERE j.id=?", views::PROJECTION))
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(job["planner_version"], "cosy-zh-v2");
    for output in [item, &job] {
        assert!(!output.to_string().contains("chong2"));
        assert!(output.get("planner_json").is_none());
    }
    db.rollback().await.unwrap();
    for bad in [
        Value::Null,
        json!(42),
        json!(""),
        json!("7 一句话"),
        json!("7 金黄色\n8 长河两岸"),
        json!("7 降"),
    ] {
        let b = json!({"preset_id":preset,"cosy_seed_phrases":bad});
        assert_eq!(
            h.planner_post(&path, &b, "cv-locate-invalid", &hdr).await.0,
            422
        );
    }
    let mut batch_locator = scope.clone();
    batch_locator["cosy_seed_phrases"] = json!("7 金黄色");
    for route in [&preview, &batch] {
        assert_eq!(
            h.planner_post(route, &batch_locator, "cv-locate-invalid", &hdr)
                .await
                .0,
            422
        );
    }
    let (status, takes) = h.planner_post(&path, &located, "cv-takes", &hdr).await;
    assert_eq!(status, 201, "{takes}");
    assert!(!takes.to_string().contains("无降魏之心"));
    let mut changed = located.clone();
    changed["cosy_seed_phrases"] = json!("42 无降魏之心");
    assert_eq!(
        h.planner_post(&path, &changed, "cv-takes", &hdr).await.0,
        422
    );
    let id = takes["id"].as_str().unwrap();
    let snapshot: String = sqlx::query_scalar("SELECT planner_json FROM tts_jobs WHERE id=?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert!(!snapshot.contains("无降魏之心"));
    f.run(id).await;
    assert_eq!(f.status(id).await, "completed");
    for (seed, input) in [
        (1986, first.trim().to_owned()),
        (7, second.replacen('降', "[x][iáng]", 1)),
    ] {
        let wire = rx.try_recv().unwrap();
        assert_eq!(wire["seed"], seed);
        assert_eq!(wire["input"], input);
        assert!(wire.get("cosy_seed_phrases").is_none());
        assert!(wire.get("cosy_seed_ranges").is_none());
    }
    assert!(rx.is_empty());
    let (status, queued) = h.planner_post(&batch, &scope, "cv-batch-key", &hdr).await;
    assert_eq!(status, 201, "{queued}");
    assert_eq!(queued["queued"], 1);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT planner_json FROM tts_jobs WHERE status='queued' AND planner_json IS NOT NULL"
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        policy
    );
    assert_eq!(
        h.planner_post(&batch, &scope, "cv-batch-key", &hdr).await.1,
        queued
    );
    assert_eq!(
        h.planner_post(&batch, &different, "cv-batch-key", &hdr)
            .await
            .0,
        422
    );
    let mut edited = scope;
    edited["cosy_readings"] = json!("重阳 - -");
    assert_eq!(
        h.planner_post(&batch, &edited, "cv-batch-key", &hdr)
            .await
            .0,
        422
    );
    server.abort();
}

#[tokio::test]
async fn planner_damaged_audio_and_late_lease_loss_preserve_paid_chunks() {
    let (tx, mut rx) = mpsc::channel(1);
    let app = Router::new()
        .route("/v1/audio/speech", post(speech))
        .with_state(tx);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (f, section, old) = studio_job(&url, "晚风。", "default", false, 10).await;
    f.control(&old, "pause").await;
    let db = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(db)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let (status, job) = h
        .planner_post(
            &format!("/sections/{section}/generate"),
            &json!({"preset_id":preset}),
            "damaged-test",
            &["vs-zh-v1"],
        )
        .await;
    assert_eq!(status, 201);
    let id = job["id"].as_str().unwrap();
    let mp3 = sine_mp3(440., 0.5).await;
    let task = start(&f.w, id).await;
    let (_, reply) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    f.control(id, "pause").await;
    reply.send(mp3.clone()).unwrap();
    task.await.unwrap();
    assert_eq!(f.status(id).await, "paused");
    let path: String =
        sqlx::query_scalar("SELECT file_path FROM tts_job_chunks WHERE job_id=? AND status='done'")
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap();
    let path = f.w.files.resolve(&path).unwrap();
    // A valid but substituted recording must not pass the digest check.
    std::fs::write(&path, sine_mp3(720., 0.5).await).unwrap();
    f.control(id, "resume").await;
    f.run(id).await;
    assert_eq!(f.status(id).await, "paused");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT error_code FROM tts_jobs WHERE id=?")
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap(),
        "MEDIA_STAGE"
    );
    assert!(rx.is_empty());
    std::fs::write(&path, &mp3).unwrap();
    sqlx::query("CREATE TRIGGER expire_publication AFTER INSERT ON audio_renditions BEGIN UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE status='running'; END").execute(db).await.unwrap();
    f.control(id, "resume").await;
    assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(id));
    assert!(f.w.execute(id).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
            .fetch_one(db)
            .await
            .unwrap(),
        0
    );
    assert!(path.exists());
    assert!(rx.is_empty());
    sqlx::query("DROP TRIGGER expire_publication")
        .execute(db)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0 WHERE id=?")
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    f.w.recover().await.unwrap();
    f.run(id).await;
    assert_eq!(f.status(id).await, "completed");
    assert!(sqlx::query_scalar::<_, bool>(
        "SELECT error_code IS NULL AND error_message IS NULL FROM tts_jobs WHERE id=?"
    )
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap());
    assert!(rx.is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audio_renditions")
            .fetch_one(db)
            .await
            .unwrap(),
        1
    );
    server.abort();
}

#[tokio::test]
async fn qwen_nonfinal_quality_repair_keeps_ordinals_and_rejects_budget_once() {
    let tone = sine_mp3(440., 0.8).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let input = body["input"].as_str().unwrap();
            tx.send(input.to_owned()).unwrap();
            let response = if input.contains('海') {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":{"code":"qwen_generation_budget_exhausted"}})),
                )
                    .into_response()
            } else {
                ([("content-type", "audio/mpeg")], tone.clone()).into_response()
            };
            async move { response }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let text = "山风徐徐。海浪滔滔。夜幕降临。";
    let (f, section, old) = studio_model_job(&url, text, "named", false, 10, "qwen3-tts").await;
    f.control(&old, "pause").await;
    let db = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(db)
        .await
        .unwrap();
    let mut h = fixes::Http::new(&f).await;
    let (status, v) = h
        .planner_post(
            &format!("/sections/{section}/generate"),
            &json!({"preset_id":preset}),
            "repair-qwen",
            &["vs-zh-v1"],
        )
        .await;
    assert_eq!(status, 201, "{v}");
    let id = v["id"].as_str().unwrap();
    // Freeze a review without external STT. The first parent needs two repair
    // leaves, and its suffix is already done, so chunks_done != first pending.
    fixes::quality::configure(&f, "unused").await;
    quality::enroll(&mut db.acquire().await.unwrap(), id, Some(1))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE tts_jobs SET status='paused',chunks_total=2,chunks_done=2,chars_done=15 WHERE id=?",
    )
    .bind(id)
    .execute(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,file_path)
        VALUES(?1,0,0,10,'done','parent.mp3'),(?1,1,10,15,'done','suffix.mp3')",
    )
    .bind(id)
    .execute(db)
    .await
    .unwrap();
    sqlx::query("UPDATE tts_quality SET state='review',digest=lower(hex(zeroblob(32))),original_windows=1,candidate_ms=3000,requests=1 WHERE job_id=?")
        .bind(id).execute(db).await.unwrap();
    let path = format!("/jobs/{id}/quality");
    let view = h.call("GET", &path, None, Value::Null).await.1;
    let approval = fixes::quality::repair(&view);
    let (status, v) = fixes::quality::post(
        &h,
        &format!("{path}/recovery"),
        &approval,
        1,
        "repair-first",
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["status"], "queued");
    let chunks:Vec<(i64,i64,i64,String)>=sqlx::query_as("SELECT ordinal,start_char,end_char,status FROM tts_job_chunks WHERE job_id=? ORDER BY ordinal")
        .bind(id).fetch_all(db).await.unwrap();
    assert_eq!(
        chunks,
        [
            (0, 0, 5, "pending".into()),
            (1, 5, 10, "pending".into()),
            (2, 10, 15, "done".into())
        ]
    );
    f.run(id).await;
    assert_eq!(rx.try_recv().unwrap(), "山风徐徐。");
    assert_eq!(rx.try_recv().unwrap(), "海浪滔滔。");
    assert!(rx.is_empty());
    let ledger: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT generation,ordinal,outcome FROM tts_quality_sends WHERE job_id=? ORDER BY request",
    )
    .bind(id)
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(ledger, [(1, 0, "done".into()), (1, 1, "rejected".into())]);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT error_message FROM tts_jobs WHERE id=?")
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap(),
        tts::AdapterError::QwenBudget.safe_message()
    );
    assert!(sqlx::query_scalar::<_,bool>(
        "SELECT j.status='failed' AND j.error_code='INVALID_REQUEST' AND j.lease_owner IS NULL
         AND q.inflight IS NULL AND q.extra_tts=2 FROM tts_jobs j JOIN tts_quality q ON q.job_id=j.id WHERE j.id=?")
        .bind(id).fetch_one(db).await.unwrap());
    f.w.recover().await.unwrap();
    assert!(f.w.claim().await.unwrap().is_none());
    server.abort();
}

#[tokio::test]
async fn qwen_planner_multiple_splits_keep_original_source_order() {
    let tone = sine_mp3(440., 0.5).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let input = body["input"].as_str().unwrap();
            let response = if input.chars().count() > 45 {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":{"code":"qwen_generation_budget_exhausted"}})),
                )
                    .into_response()
            } else {
                tx.send(input.to_string()).unwrap();
                ([("content-type", "audio/mpeg")], tone.clone()).into_response()
            };
            async move { response }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let text = "山海云水松风明月"
        .chars()
        .map(|c| format!("{}。", c.to_string().repeat(29)))
        .collect::<String>();
    let (f, section, old) = studio_model_job(&url, &text, "named", false, 10, "qwen3-tts").await;
    f.control(&old, "pause").await;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let h = fixes::Http::new(&f).await;
    let (status, job) = h
        .planner_post(
            &format!("/sections/{section}/generate"),
            &json!({"preset_id":preset}),
            "qwen-many",
            &["vs-zh-v1"],
        )
        .await;
    assert_eq!(status, 201);
    let id = job["id"].as_str().unwrap();
    f.run(id).await;
    assert_eq!(f.status(id).await, "completed");
    let packets: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(packets.concat(), text);
    assert!(packets.len() >= 6);
    server.abort();
}
