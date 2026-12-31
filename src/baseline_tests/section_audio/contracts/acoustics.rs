use super::*;
use crate::baseline_tests::reference_voices::{second_user, seed_voice};
use sha2::{Digest, Sha256};

pub(super) async fn checks(a: &AudioFixture, wires: &mut Vec<Value>) {
    let id = a.audio(&a.r, 22).await;
    let url = format!("/audio/{id}/acoustics");
    let body = json!({"revision_id":a.r});
    let path = format!("audio/{}/{}/{id}.mp3", a.b, a.s);
    let mp3 = tokio::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=900:sample_rate=24000:duration=1",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap()
        .stdout;
    let hash = format!("{:x}", Sha256::digest(&mp3));
    a.f.files.write_atomic(&path, &mp3).unwrap();
    let pool = &a.f.pool;
    sqlx::query("UPDATE audio_renditions SET byte_size=?,file_path=?,duration_ms=1056,media_sha256=? WHERE id=?")
 .bind(mp3.len() as i64).bind(&path).bind(&hash).bind(&id).execute(pool).await.unwrap();
    let result = wire(
        a,
        "POST",
        &url,
        "/audio/{id}/acoustics",
        body.clone(),
        None,
        wires,
    )
    .await;
    assert_eq!(result["events"][0]["kind"], "high_tone", "{result}");
    assert_eq!(result["mode"], "windows");
    assert_eq!(result["reference"], "unavailable");
    assert_eq!(result["comparisons"], 0);
    assert!(!result.to_string().contains(&hash));
    assert_eq!(
        wires.last().unwrap()["headers"]["cache-control"],
        "private, no-store"
    );
    assert_eq!(
        a.call("POST", &url, json!({"revision_id":"old"})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (acquired, release, _gate) = crate::audio::acoustics::test_sync::arm(&id);
    let (first, second) = tokio::join!(
        async {
            let resp = a.call("POST", &url, body.clone()).await;
            acquired.notify_one();
            resp
        },
        async {
            acquired.notified().await;
            let resp = a.call("POST", &url, body.clone()).await;
            release.notify_one();
            resp
        }
    );
    let mut statuses = [first.0.as_u16(), second.0.as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 429]);
    let (session, cookie) = second_user(&a.f, &a.c, &a.t).await;
    assert_eq!(
        a.f.call(
            "POST",
            &url,
            &cookie,
            session["csrf_token"].as_str().unwrap(),
            None,
            body.clone()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let voice = seed_voice(&a.f, &a.c, &a.t, "合成参考").await;
    let v = voice["id"].as_str().unwrap();
    let (p, version): (String, i64) =
        sqlx::query_as("SELECT id,version FROM tts_providers WHERE kind='fake'")
            .fetch_one(pool)
            .await
            .unwrap();
    let sha: String = sqlx::query_scalar("SELECT file_sha256 FROM reference_voices WHERE id=?")
        .bind(v)
        .fetch_one(pool)
        .await
        .unwrap();
    let content = crate::tts::worker::reference::content_hash(&sha, "zh", "");
    sqlx::query("UPDATE tts_models SET clone_enabled=1")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO reference_voice_bindings(id,provider_id,reference_voice_id,content_hash,remote_voice_id,created_at_ms,last_used_at_ms) VALUES('binding',?,?,?,'remote',1,1)")
 .bind(&p).bind(v).bind(&content).execute(pool).await.unwrap();
    let inputs = json!([a.u, a.r, p, "fake", a.m, "fake-fast", "", v, "{}", null]);
    let identity = json!({"hash":format!("{:x}",Sha256::digest(inputs.to_string())),"binding":"binding","remote_hash":format!("{:x}",Sha256::digest("remote")),"reference_version":1,"version":version,"reference_hash":content});
    sqlx::query("UPDATE audio_renditions SET provider_id=?,voice_key='',reference_voice_id=?,synthesis_identity=? WHERE id=?").bind(&p).bind(v).bind(identity.to_string()).bind(&id).execute(pool).await.unwrap();
    let (status, report) = a.call("POST", &url, body.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report["reference"], "available", "{report}");
    assert!(!report.to_string().contains(v));
    for (change, restore) in [
        (
            "UPDATE tts_models SET clone_enabled=0",
            "UPDATE tts_models SET clone_enabled=1",
        ),
        (
            "UPDATE reference_voice_bindings SET remote_voice_id='other'",
            "UPDATE reference_voice_bindings SET remote_voice_id='remote'",
        ),
        (
            "UPDATE reference_voices SET version=2",
            "UPDATE reference_voices SET version=1",
        ),
        (
            "UPDATE reference_voices SET transcript='changed'",
            "UPDATE reference_voices SET transcript=''",
        ),
    ] {
        sqlx::query(change).execute(pool).await.unwrap();
        assert_eq!(
            a.call("POST", &url, body.clone()).await.1["reference"],
            "unavailable"
        );
        sqlx::query(restore).execute(pool).await.unwrap();
    }
    let mut damaged = mp3;
    damaged[0] ^= 1;
    a.f.files.write_atomic(&path, &damaged).unwrap();
    assert_eq!(
        a.call("POST", &url, body).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(sqlx::query_scalar::<_,bool>("SELECT media_check IS NULL AND media_sha256=? AND NOT EXISTS(SELECT 1 FROM tts_jobs WHERE check_source=?) FROM audio_renditions WHERE id=?").bind(hash).bind(&id).bind(&id).fetch_one(pool).await.unwrap());
}
