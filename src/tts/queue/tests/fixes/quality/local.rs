use super::*;

async fn source(f: &Fixture, target: usize) -> (String, String, String) {
    let text: String = "春夏秋冬东南西北红橙黄绿青蓝紫"
        .chars()
        .enumerate()
        .map(|(i, c)| {
            let words = if target == 0 && i == 13 {
                "山间清泉。入溪流。".into()
            } else if i + 1 == target || (target == 0 && i == 2) {
                "风穿过。竹林来云。".into()
            } else {
                format!("{c}。")
            };
            format!("{words:99}\n")
        })
        .collect();
    let job = f.add(&text).await;
    f.run(&job).await;
    assert_eq!(f.status(&job).await, "completed");
    let row = sqlx::query_as("SELECT id,section_revision_id,section_id FROM audio_renditions")
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO bookmarks(id,user_id,book_id,section_id,revision_id,char_offset,excerpt,created_at_ms) SELECT 'bm',created_by,book_id,section_id,section_revision_id,25,'',1 FROM audio_renditions;
 INSERT INTO playback_progress(user_id,rendition_id,position_ms,duration_ms,client_ts_ms,updated_at_ms) SELECT created_by,id,333,duration_ms,1,1 FROM audio_renditions;
 DELETE FROM tts_jobs").execute(&f.w.pool).await.unwrap();
    row
}

async fn check(h: &Http, id: &str, rev: &str) -> String {
    let endpoint = format!("/jobs/audio/{id}/check");
    let input = json!({"revision_id":rev,"confirm_audio_and_charges":true});
    let (s, v) = post(h, &endpoint, &input, 1, "check-synthetic").await;
    assert_eq!(s, 200);
    assert_eq!(post(h, &endpoint, &input, 1, "check-synthetic").await.1, v);
    assert_eq!(
        post(h, &endpoint, &input, 1, "check-duplicate").await.0,
        422
    );
    v["job_id"].as_str().unwrap().into()
}

#[tokio::test]
async fn archived_without_provider() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let id = f.add("测试").await;
    f.run(&id).await;
    let (source, rev): (String, String) =
        sqlx::query_as("SELECT id,section_revision_id FROM audio_renditions")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    configure(&f, "offline").await;
    sqlx::raw_sql("DELETE FROM tts_providers; UPDATE stt_settings SET health_status='auth_failed'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let job = check(&h, &source, &rev).await;
    f.run(&job).await;
    let path = format!("/jobs/{job}/quality");
    let v = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(v["state"], "unavailable");
    assert!(v["recovery"]["provider_version"].is_null());
    assert_eq!(v["requests"], 0);
    assert_eq!(h.call("GET", "/queue", None, Value::Null).await.0, 200);
    f.control(&job, "cancel").await;
    assert_eq!(f.status(&job).await, "canceled");
}

async fn decoded(f: &Fixture, id: &str) -> (Vec<i16>, Vec<Value>) {
    let (path, map): (String, String) =
        sqlx::query_as("SELECT file_path,chunk_map_json FROM audio_renditions WHERE id=?")
            .bind(id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    let (stage, out) = f.w.files.stage_file().unwrap();
    crate::audio::merge::decode_pcm(
        std::fs::File::open(f.w.files.resolve(&path).unwrap()).unwrap(),
        out,
    )
    .await
    .unwrap();
    let samples = std::fs::read(&stage.path)
        .unwrap()
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    (samples, serde_json::from_str(&map).unwrap())
}

// Replace the fixture tones with a deterministic bank. Each syllable marker
// has a different frequency. Simulate omission, adjacent replay and tail loss.
// Only the first case retains the old millisecond-only publication metadata.
async fn damaged(f: &Fixture, id: &str, target: usize) -> (Vec<i16>, Vec<Value>) {
    use crate::audio::merge::{merge_parts, Cancellation, OperationBudget, Part, DELAY};
    use std::io::Write;
    let (_, mut map) = decoded(f, id).await;
    let (stage, mut raw) = f.w.files.stage_file().unwrap();
    let mut data = vec![];
    for (i, entry) in map.iter_mut().enumerate() {
        let start = i * 24_000;
        entry["start_sample"] = json!(DELAY + start as u64);
        entry["end_sample"] = json!(DELAY + start as u64 + 24_000);
        entry["start_ms"] = json!(1000 * i + if i == 0 || target == 3 { 0 } else { 46 });
        entry["end_ms"] = json!(1000 * (i + 1) + if target == 3 { 0 } else { 46 });
        for k in 0..10 {
            let marker = if i + 1 == target && target == 2 && k == 5 {
                4
            } else {
                k
            };
            let hz = 200 + i * 50 + marker * 20;
            let silent = k == 0
                || k == 9
                || (i + 1 == target && ((target == 3 && k == 4) || (target == 14 && k >= 6)));
            for t in 0..2400 {
                let n = if silent {
                    0
                } else {
                    (4096. * (std::f64::consts::TAU * (hz * t) as f64 / 24_000.).sin()) as i16
                };
                data.extend(n.to_le_bytes());
            }
        }
    }
    raw.write_all(&data).unwrap();
    let (dest, file) = f.w.files.stage_file().unwrap();
    let mut out = tokio::fs::File::from_std(file);
    merge_parts(
        vec![Part::Pcm(
            std::fs::File::open(&stage.path).unwrap(),
            0,
            data.len() as u64 / 2,
        )],
        &mut out,
        OperationBudget::from_plan(1, 1_000_000, 1_000_000).unwrap(),
        Cancellation::new(),
    )
    .await
    .unwrap();
    drop(out);
    let path: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
        .bind(id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
    let bytes = std::fs::read(&dest.path).unwrap();
    f.w.files.write_atomic(&path, &bytes).unwrap();
    let mut stored = map.clone();
    if target == 3 {
        for entry in &mut stored {
            entry.as_object_mut().unwrap().remove("start_sample");
            entry.as_object_mut().unwrap().remove("end_sample");
        }
    }
    sqlx::query(
        "UPDATE audio_renditions SET media_sha256=?,chunk_map_json=?,byte_size=? WHERE id=?",
    )
    .bind(format!("{:x}", sha2::Sha256::digest(&bytes)))
    .bind(json!(stored).to_string())
    .bind(bytes.len() as i64)
    .bind(id)
    .execute(&f.w.pool)
    .await
    .unwrap();
    let pcm = decoded(f, id).await.0;
    if target == 3 {
        map.last_mut().unwrap()["end_sample"] = json!(pcm.len());
    }
    (pcm, map)
}

#[tokio::test]
#[ignore = "requires isolated quality-stt"]
async fn local_sidecar() {
    for target in [3, 2, 14] {
        let f = Fixture::new().await;
        let mut h = Http::new(&f).await;
        let (id, rev, section) = source(&f, target).await;
        let (before, map) = damaged(&f, &id, target).await;
        let original = decoded(&f, &id).await;
        let (raw, file) = f.w.files.stage_file().unwrap();
        let path: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
            .bind(&id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        crate::audio::merge::decode_pcm(
            std::fs::File::open(f.w.files.resolve(&path).unwrap()).unwrap(),
            file,
        )
        .await
        .unwrap();
        assert_eq!(map.len(), 15);
        let model = format!("local{target}");
        configure(&f, &model).await;
        sqlx::query("UPDATE stt_settings SET segment_max_seconds=120")
            .execute(&f.w.pool)
            .await
            .unwrap();
        if target == 2 {
            sqlx::query("UPDATE sections SET selected_rendition_id=?")
                .bind(&id)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        let job = check(&h, &id, &rev).await;
        let calls = crate::tts::adapters::fake::voice_calls("fake-low");
        f.run(&job).await;
        assert_eq!(calls, crate::tts::adapters::fake::voice_calls("fake-low"));
        let path = format!("/jobs/{job}/quality");
        let v = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(v["state"], "review");
        assert_eq!(
            v["diagnostic"]["kind"],
            if target == 2 { "repeat" } else { "gap" }
        );
        let mut action = repair(&v);
        let segment = &v["recovery"]["segments"][target - 1];
        assert_eq!(segment["safe_cut"], true);
        for k in ["start_char", "end_char"] {
            action["approval"][k] = segment[k].clone()
        }
        if target == 2 {
            action["approval"]["defect"] = json!("repeat")
        }
        let endpoint = format!("{path}/recovery");
        assert_eq!(
            post(&h, &endpoint, &action, 1, "before-listening").await.0,
            422
        );
        let preview = format!("/api/v1{path}/{}/preview", v["digest"].as_str().unwrap());
        let response = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(preview)
                    .header("cookie", &h.cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        for _ in 0..2 {
            assert_eq!(
                post(&h, &endpoint, &action, 1, "confirm-repair").await.1["status"],
                "queued"
            )
        }
        f.w.claim().await.unwrap().unwrap();
        sqlx::query("UPDATE tts_jobs SET lease_expires_at_ms=0")
            .execute(&f.w.pool)
            .await
            .unwrap();
        f.w.recover().await.unwrap();
        f.run(&job).await;
        assert_eq!(f.status(&job).await, "completed");
        assert_eq!(counts().await[&model], 2);
        assert_eq!(
            calls + 2,
            crate::tts::adapters::fake::voice_calls("fake-low")
        );
        let sent: Vec<i64> =
            sqlx::query_scalar("SELECT ordinal FROM tts_quality_sends ORDER BY request")
                .fetch_all(&f.w.pool)
                .await
                .unwrap();
        assert_eq!(sent, vec![target as i64 - 1, target as i64]);
        let new_id: String =
            sqlx::query_scalar("SELECT id FROM audio_renditions WHERE repair_of=?")
                .bind(&id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap();
        let (after, new_map) = decoded(&f, &new_id).await;
        let state = h
            .call(
                "GET",
                &format!("/audio/{new_id}/alignment"),
                None,
                Value::Null,
            )
            .await
            .1;
        assert_eq!(state["status"], "done");
        assert_eq!(state["granularity"], "chunk");
        let cues = h
            .call(
                "GET",
                &format!("/audio/{new_id}/timings?format=stored-chunks-v1"),
                None,
                Value::Null,
            )
            .await
            .1;
        assert_eq!(
            cues["chunks"][target + 1]["start_ms"],
            new_map[target + 1]["start_ms"]
        );
        let file: String = sqlx::query_scalar("SELECT file_path FROM audio_renditions WHERE id=?")
            .bind(&new_id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        for suffix in crate::audio::alignment::SUFFIXES {
            assert!(
                f.w.files
                    .resolve(&format!("{file}{suffix}"))
                    .unwrap()
                    .metadata()
                    .unwrap()
                    .len()
                    > 0
            );
        }
        assert_eq!(new_map.len(), 16);
        assert_eq!(new_map[0]["start_sample"], 1105);
        assert_eq!(new_map[target + 1]["start_char"], map[target]["start_char"]);
        for (i, entry) in map.iter().enumerate() {
            if i == target - 1 {
                continue;
            }
            let start = entry["start_sample"].as_u64().unwrap() as usize;
            let len = entry["end_sample"].as_u64().unwrap() as usize - start;
            let j = i + usize::from(i >= target);
            let next = new_map[j]["start_sample"].as_u64().unwrap() as usize;
            assert_eq!(
                new_map[j]["end_sample"].as_u64().unwrap() as usize - next,
                len
            );
            let mut unencoded = vec![];
            crate::audio::merge::copy_samples(
                std::fs::File::open(&raw.path).unwrap(),
                start as u64,
                (start + len) as u64,
                &mut unencoded,
            )
            .await
            .unwrap();
            assert!(before[start..start + len]
                .iter()
                .flat_map(|n| n.to_le_bytes())
                .eq(unencoded));
            let error = (0..len)
                .map(|x| (before[start + x] as f64 - after[next + x] as f64).powi(2))
                .sum::<f64>()
                / len as f64;
            assert!(error.sqrt() < 300.);
        }
        assert_eq!(decoded(&f, &id).await, original);
        let result:(i64,i64,String,String,i64)=sqlx::query_as("SELECT char_offset,position_ms,status,granularity,artifacts_ready FROM bookmarks,playback_progress,rendition_alignments WHERE rendition_alignments.rendition_id=?").bind(&new_id).fetch_one(&f.w.pool).await.unwrap();
        assert_eq!(result, (25, 333, "done".into(), "chunk".into(), 1));
        sqlx::query("DELETE FROM tts_jobs")
            .execute(&f.w.pool)
            .await
            .unwrap();
        let audio = format!("/sections/{section}/audio");
        let view = h.call("GET", &audio, None, Value::Null).await.1;
        assert_eq!(view["effective_rendition_id"], id);
        assert_eq!(view["selected_rendition_id"].is_null(), target != 2);
        assert_eq!(view["items"][1]["media_check"]["state"], "review");
        let preview = h
            .call("GET", "/admin/alignment/backfill", None, Value::Null)
            .await
            .1["preview_token"]
            .clone();
        let (status, _) = h
            .call(
                "POST",
                "/admin/alignment/backfill",
                None,
                json!({"preview_token":preview}),
            )
            .await;
        assert_eq!(status, 202);
        assert_eq!(
            sqlx::query_scalar::<_, String>(
                "SELECT status FROM rendition_alignments WHERE rendition_id=?"
            )
            .bind(&new_id)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
            "done"
        );
        if target == 3 {
            sqlx::query("DELETE FROM audio_renditions WHERE id=?")
                .bind(&id)
                .execute(&f.w.pool)
                .await
                .unwrap();
            let view = h.call("GET", &audio, None, Value::Null).await.1;
            assert_eq!(view["items"].as_array().unwrap().len(), 1);
            assert!(view["effective_rendition_id"].is_null());
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM eligible_recordings")
                    .fetch_one(&f.w.pool)
                    .await
                    .unwrap(),
                0
            );
        }
        let chosen = h
            .call(
                "PUT",
                &format!("{audio}/selection"),
                None,
                json!({"rendition_id":new_id}),
            )
            .await
            .1;
        assert_eq!(chosen["effective_rendition_id"], new_id);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM eligible_recordings WHERE id=?")
                .bind(&new_id)
                .fetch_one(&f.w.pool)
                .await
                .unwrap(),
            1
        );
        let (_, next) = post(
            &h,
            &format!("/jobs/audio/{new_id}/check"),
            &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
            1,
            "descendant",
        )
        .await;
        let inherited:(i64,i64,i64,i64,Option<i64>)=sqlx::query_as("SELECT extra_tts,extra_stt,original_windows,json_array_length(prior_rounds),provider_version FROM tts_quality WHERE job_id=?").bind(next["job_id"].as_str().unwrap()).fetch_one(&f.w.pool).await.unwrap();
        assert_eq!(inherited, (2, 1, 1, 1, Some(1)));
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM file_deletions JOIN audio_renditions ON file_path=rel_path"
            )
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
            0
        );
    }
    sequential_descendant().await;
    for version in ["vs-zh-v1", "cosy-zh-v2", "vs-zh-v2"] {
        planned_descendant(version).await;
    }
}

async fn sequential_descendant() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let (root, rev, _) = source(&f, 0).await;
    configure(&f, "sequential").await;
    sqlx::query("UPDATE stt_settings SET segment_max_seconds=120")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let mut current = root.clone();
    for (step, index) in [2, 14].into_iter().enumerate() {
        let (status, job) = post(
            &h,
            &format!("/jobs/audio/{current}/check"),
            &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
            1,
            &format!("sequential-{step}"),
        )
        .await;
        assert_eq!(status, 200);
        let job = job["job_id"].as_str().unwrap();
        f.run(job).await;
        let path = format!("/jobs/{job}/quality");
        let v = h.call("GET", &path, None, Value::Null).await.1;
        assert_eq!(v["state"], "review");
        assert_eq!(v["recovery"]["extra_tts"], step * 2);
        assert_eq!(v["recovery"]["extra_stt"], step);
        if step == 1 {
            assert_eq!(v["recovery"]["segments"][2]["rounds"], 1);
        }
        let segment = &v["recovery"]["segments"][index];
        let mut body = repair(&v);
        for key in ["start_char", "end_char"] {
            body["approval"][key] = segment[key].clone();
        }
        let preview = format!("/api/v1{path}/{}/preview", v["digest"].as_str().unwrap());
        assert_eq!(
            h.app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(preview)
                        .header("cookie", &h.cookie)
                        .body(Body::empty())
                        .unwrap()
                )
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            post(
                &h,
                &format!("{path}/recovery"),
                &body,
                1,
                &format!("authorize-{step}")
            )
            .await
            .0,
            200
        );
        f.run(job).await;
        assert_eq!(f.status(job).await, "completed");
        current = sqlx::query_scalar("SELECT result_rendition_id FROM tts_jobs WHERE id=?")
            .bind(job)
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM tts_jobs")
            .execute(&f.w.pool)
            .await
            .unwrap();
    }
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM audio_renditions WHERE repair_budget->>'tts'=4 AND repair_budget->>'stt'=2 AND json_array_length(repair_budget,'$.rounds')=2").fetch_one(&f.w.pool).await.unwrap(),3);
}

#[tokio::test]
async fn original_check_guards_and_cleanup() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let job = f.add("仅用于授权回归。").await;
    f.run(&job).await;
    let (id, rev, path): (String, String, String) =
        sqlx::query_as("SELECT id,section_revision_id,file_path FROM audio_renditions")
            .fetch_one(&f.w.pool)
            .await
            .unwrap();
    let endpoint = format!("/jobs/audio/{id}/check");
    let input = json!({"revision_id":rev,"confirm_audio_and_charges":true});
    assert_eq!(post(&h, &endpoint, &input, 1, "disabled").await.0, 422);
    configure(&f, "normal").await;
    assert_eq!(h.call("POST", &endpoint, None, input.clone()).await.0, 422);
    sqlx::raw_sql("INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,auth_version,created_at_ms,updated_at_ms)
 SELECT 'other','other','other','other',password_hash,'user',auth_version,1,1 FROM users;
 UPDATE auth_sessions SET user_id='other' WHERE user_id IS NOT NULL").execute(&f.w.pool).await.unwrap();
    assert_eq!(post(&h, &endpoint, &input, 1, "wrong-user").await.0, 404);
    sqlx::query("UPDATE auth_sessions SET user_id=? WHERE user_id='other'")
        .bind(&f.user)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let job = check(&h, &id, &rev).await;
    sqlx::query("UPDATE stt_settings SET generation_quality=0,version=version+1")
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.run(&job).await;
    assert_eq!(f.status(&job).await, "paused");
    let (requests,sources,paths):(i64,i64,i64)=sqlx::query_as("SELECT requests,count(source_start),count(file_path) FROM tts_quality JOIN tts_job_chunks USING(job_id) WHERE job_id=?").bind(&job).fetch_one(&f.w.pool).await.unwrap();
    assert_eq!((requests, sources, paths), (0, 1, 0));
    f.control(&job, "cancel").await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions WHERE rel_path=?")
            .bind(&path)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        0
    );
    configure(&f, "normal").await;
    let (_, v) = post(&h, &endpoint, &input, 2, "before-delete").await;
    let running = f.w.claim().await.unwrap().unwrap();
    assert_eq!(v["job_id"], running);
    sqlx::query("DELETE FROM audio_renditions WHERE id=?")
        .bind(&id)
        .execute(&f.w.pool)
        .await
        .unwrap();
    f.w.execute(&running).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tts_jobs WHERE id=?")
            .bind(&running)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM file_deletions WHERE rel_path=?")
            .bind(&path)
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn independent_check_slot_including_archived_sources() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    for t in ["甲", "乙", "丙"] {
        let id = f.add(t).await;
        f.run(&id).await;
    }
    configure(&f, "offline").await;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,section_revision_id FROM audio_renditions ORDER BY rowid")
            .fetch_all(&f.w.pool)
            .await
            .unwrap();
    let synthesis = f.add("合成").await;
    assert_eq!(f.w.claim().await.unwrap(), Some(synthesis));
    for (i, (id, rev)) in rows.iter().enumerate() {
        if i > 0 {
            sqlx::query("UPDATE audio_renditions SET provider_id=NULL WHERE id=?")
                .bind(id)
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
        let (code, _) = post(
            &h,
            &format!("/jobs/audio/{id}/check"),
            &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
            1,
            &format!("slot-key-{i}"),
        )
        .await;
        assert_eq!(code, 200);
    }
    let first = f.w.claim().await.unwrap().unwrap();
    assert!(f.w.claim().await.unwrap().is_none());
    let queue = h.call("GET", "/queue", None, Value::Null).await.1;
    assert_eq!(queue["providers"][0]["running"], 1);
    let mut positions: Vec<_> = queue["active"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["position"].as_i64())
        .collect();
    positions.sort();
    assert_eq!(positions, [1, 2]);
    f.control(&first, "cancel").await;
    f.w.execute(&first).await.unwrap();
    assert!(f.w.claim().await.unwrap().is_some());
    assert!(f.w.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn preview_ranges_during_writes_and_local_approval_after_revocation() {
    let f = Fixture::new().await;
    let mut h = Http::new(&f).await;
    let j = f.add("合成样本。").await;
    f.run(&j).await;
    configure(&f, "offline").await;
    sqlx::raw_sql("DELETE FROM tts_presets;UPDATE stt_settings SET health_status='auth_failed'")
        .execute(&f.w.pool)
        .await
        .unwrap();
    let (id, rev, path, digest): (String, String, String, String) = sqlx::query_as(
        "SELECT id,section_revision_id,file_path,media_sha256 FROM audio_renditions",
    )
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    let job = check(&h, &id, &rev).await;
    f.run(&job).await;
    let preview = format!("audio/quality/{job}/{}.mp3", Uuid::new_v4());
    let bytes = std::fs::read(f.w.files.resolve(&path).unwrap()).unwrap();
    f.w.files.write_atomic(&preview, &bytes).unwrap();
    sqlx::query("UPDATE tts_quality SET state='review',preview_path=? WHERE job_id=?")
        .bind(&preview)
        .bind(&job)
        .execute(&f.w.pool)
        .await
        .unwrap();
    let endpoint = format!("/jobs/{job}/quality");
    let report = h.call("GET", &endpoint, None, Value::Null).await.1;
    assert!(report["recovery"]["provider_version"].is_number());
    let uri = format!("/api/v1{endpoint}/{digest}/preview");
    let range = || {
        h.app.clone().oneshot(
            Request::builder()
                .uri(&uri)
                .header("cookie", &h.cookie)
                .header("range", "bytes=0-15")
                .body(Body::empty())
                .unwrap(),
        )
    };
    let writes = async {
        for _ in 0..16 {
            sqlx::query("UPDATE tts_jobs SET updated_at_ms=updated_at_ms+1")
                .execute(&f.w.pool)
                .await
                .unwrap();
        }
    };
    let (a, b, c, ()) = tokio::join!(range(), range(), range(), writes);
    for r in [a, b, c, range().await] {
        assert_eq!(r.unwrap().status(), 206);
    }
    f.w.files
        .write_atomic(&preview, &vec![1; bytes.len()])
        .unwrap();
    assert_eq!(range().await.unwrap().status(), 404);
    f.w.files.write_atomic(&preview, &bytes).unwrap();
    assert_eq!(range().await.unwrap().status(), 206);
    sqlx::raw_sql("UPDATE stt_settings SET generation_quality=0,version=version+1;UPDATE tts_voices SET present=0").execute(&f.w.pool).await.unwrap();
    assert!(
        h.call("GET", &endpoint, None, Value::Null).await.1["recovery"]["provider_version"]
            .is_null()
    );
    let response = h
        .call(
            "POST",
            &endpoint,
            Some("approve-local"),
            json!({"action":"approve","digest":digest,"requests":0}),
        )
        .await;
    assert_eq!(response.0, 200);
    f.run(&job).await;
    assert_eq!(f.status(&job).await, "completed");
    let summary: (String, i64) = sqlx::query_as(
        "SELECT media_check->>'state',media_check->>'requests' FROM audio_renditions",
    )
    .fetch_one(&f.w.pool)
    .await
    .unwrap();
    assert_eq!(summary, ("approved".into(), 0));
    configure(&f, "offline").await;
    let (_, retry) = post(
        &h,
        &format!("/jobs/audio/{id}/check"),
        &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
        2,
        "retry-offline",
    )
    .await;
    let retry = retry["job_id"].as_str().unwrap();
    f.run(retry).await;
    f.control(retry, "cancel").await;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT media_check->>'state' FROM audio_renditions")
            .fetch_one(&f.w.pool)
            .await
            .unwrap(),
        "approved"
    );
}

// Check the published file and reissue either two legal leaves (v1)
// or one resampled leaf with the original readings (v2 narration).
async fn planned_descendant(version: &str) {
    use crate::tts::queue::tests::continuity::{sine_mp3, studio_model_job};
    use axum::{routing::post as route_post, Json, Router};
    let tone = sine_mp3(440., 1.).await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let app = Router::new().route(
        "/v1/audio/speech",
        route_post(move |Json(body): Json<Value>| {
            let tx = tx.clone();
            let tone = tone.clone();
            async move {
                tx.send(body).await.unwrap();
                ([("content-type", "audio/mpeg")], tone)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cosy = version == "cosy-zh-v2";
    let seeded = version != "vs-zh-v1";
    let (text, model, stt) = match version {
        "cosy-zh-v2" => ("风穿过。竹林来云。", "cosyvoice", "cosy_repair_pass"),
        "vs-zh-v2" => ("风穿过。竹林来云。", "qwen3-tts", "qwen_repair_pass"),
        _ => ("风穿过。\n　　竹林来云。", "cosyvoice", "repair_pass"),
    };
    let (f, section, old) = studio_model_job(&url, text, "named", false, 10, model).await;
    f.control(&old, "pause").await;
    let pool = &f.w.pool;
    let preset: String = sqlx::query_scalar("SELECT preset_id FROM tts_jobs WHERE id=?")
        .bind(&old)
        .fetch_one(pool)
        .await
        .unwrap();
    let mut h = Http::new(&f).await;
    let mut request = json!({"preset_id":preset});
    if cosy {
        request["cosy_readings"] = json!("竹林 zhu2 -");
        request["cosy_seed"] = json!(1986);
    }
    let (s, v) = h
        .planner_post(
            &format!("/sections/{section}/generate"),
            &request,
            "planned-source",
            &[version],
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let job = v["id"].as_str().unwrap();
    f.run(job).await;
    assert_eq!(f.status(job).await, "completed");
    let initial = rx.try_recv().unwrap();
    assert_eq!(
        initial["input"],
        if cosy {
            "风穿过。[zh][ú]林来云。"
        } else {
            text
        }
    );
    if cosy {
        assert_eq!(initial["seed"], 1986);
    } else {
        assert!(initial.get("seed").is_none());
    }
    assert!(rx.is_empty());
    let (id, rev, policy): (String, String, String) =
        sqlx::query_as("SELECT id,section_revision_id,planner_json FROM audio_renditions")
            .fetch_one(pool)
            .await
            .unwrap();
    configure(&f, stt).await;
    let job = check(&h, &id, &rev).await;
    f.run(&job).await;
    let path = format!("/jobs/{job}/quality");
    let view = h.call("GET", &path, None, Value::Null).await.1;
    assert_eq!(view["state"], "review");
    if seeded {
        assert_eq!(view["diagnostic"]["kind"], "difference");
        assert_eq!(view["diagnostic"]["start_utf16"], 2);
        assert_eq!(view["diagnostic"]["end_utf16"], 3);
    }
    let preview = format!("/api/v1{path}/{}/preview", view["digest"].as_str().unwrap());
    let response = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(preview)
                .header("cookie", &h.cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let (_, result) = post(
        &h,
        &format!("{path}/recovery"),
        &repair(&view),
        1,
        "planned-repair",
    )
    .await;
    assert_eq!(result["status"], "queued", "{result}");
    f.run(&job).await;
    assert_eq!(f.status(&job).await, "completed");
    let sent = rx.try_recv().unwrap();
    if seeded {
        assert_eq!(sent["input"], initial["input"]);
        assert_ne!(sent["seed"], initial["seed"]);
        assert!(sent["seed"]
            .as_i64()
            .is_some_and(|n| (0..=i32::MAX as i64).contains(&n)));
        assert!(sent.get("num_step").is_none());
    } else {
        assert_eq!(sent["input"], "风穿过。");
        assert_eq!(rx.try_recv().unwrap()["input"], "竹林来云。");
    }
    assert!(rx.is_empty());
    let (next,stored,raw):(String,String,String)=sqlx::query_as("SELECT id,planner_json,chunk_map_json FROM audio_renditions WHERE repair_of=? AND synthesis_identity IS NOT NULL").bind(&id).fetch_one(pool).await.unwrap();
    assert_eq!(stored, policy);
    let map: Value = serde_json::from_str(&raw).unwrap();
    if seeded {
        assert_eq!(map.as_array().unwrap().len(), 1);
        assert_eq!(map[0]["end_char"], text.chars().count());
        let seed: i64 = sqlx::query_scalar(
            "SELECT synthesis_report->>'$[0].seed' FROM audio_renditions WHERE id=?",
        )
        .bind(&next)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(sent["seed"], seed);
    } else {
        assert_eq!(map[0]["end_char"], 7);
        assert_eq!(map[1]["start_char"], 7);
        assert_eq!(map[1]["spoken_start_utf16"], 7);
        assert_eq!(map[1]["end_char"], text.chars().count());
    }
    assert_eq!(counts().await[stt], 2);
    let (_, descendant) = post(
        &h,
        &format!("/jobs/audio/{next}/check"),
        &json!({"revision_id":rev,"confirm_audio_and_charges":true}),
        1,
        "planned-descendant",
    )
    .await;
    let inherited:(String,i64,i64,i64)=sqlx::query_as("SELECT planner_json,extra_tts,extra_stt,json_array_length(prior_rounds) FROM tts_jobs JOIN tts_quality ON id=job_id WHERE id=?").bind(descendant["job_id"].as_str().unwrap()).fetch_one(pool).await.unwrap();
    assert_eq!(inherited, (policy, if seeded { 1 } else { 2 }, 1, 1));
    server.abort();
}
