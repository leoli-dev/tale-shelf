use super::*;
const PATH: &str = "/admin/alignment/failures";

async fn page(a: &AudioFixture, query: &str) -> Value {
    let response =
        a.f.app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1{PATH}{query}"))
                    .header("cookie", &a.c)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 2_000_000).await.unwrap()).unwrap()
}

#[tokio::test]
async fn failures_old_selected_and_trashed_among_eleven_ready() {
    let mut a = AudioFixture::new().await;
    let w = worker(&a);
    let old = a.audio(&a.r, 1).await;
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='audio incomplete: secret upstream',stt_version=2,attempts=3").execute(&a.f.pool).await.unwrap();
    sqlx::query("UPDATE audio_renditions SET reference_voice_name='private name',voice_display_name='private alias'").execute(&a.f.pool).await.unwrap();
    sqlx::query(
        "UPDATE stt_settings SET version=4,last_checked_at_ms=456,last_successful_test_at_ms=123",
    )
    .execute(&a.f.pool)
    .await
    .unwrap();
    let current = a.edit().await;
    a.selected(json!(old)).await;
    // Create a second owner with identical titles. All eleven valid word
    // files share the second owner's revision.
    a.call("POST","/admin/users",json!({"username":"partner","display_name":"合成用户","role":"user","password":"synthetic-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (login, cookie) = a.f.login("partner", "synthetic-password").await;
    let token = login["csrf_token"].as_str().unwrap();
    let partner = sqlx::query_scalar("SELECT id FROM users WHERE username='partner'")
        .fetch_one(&a.f.pool)
        .await
        .unwrap();
    let (_, book, _) =
        a.f.call(
            "POST",
            "/books",
            &cookie,
            token,
            None,
            json!({"title":"合成书"}),
        )
        .await;
    let (_, chapters, _) =
        a.f.call(
            "POST",
            &format!("/books/{}/chapters", book["id"].as_str().unwrap()),
            &cookie,
            token,
            Some("\"1\""),
            json!({"title":"合成章"}),
        )
        .await;
    let (_, section, _) =
        a.f.call(
            "POST",
            &format!(
                "/chapters/{}/sections",
                chapters["chapters"][0]["id"].as_str().unwrap()
            ),
            &cookie,
            token,
            Some("\"1\""),
            json!({"title":"合成节","text":"合成正文"}),
        )
        .await;
    let original = (a.u, a.b, a.s);
    a.u = partner;
    a.b = book["id"].as_str().unwrap().into();
    a.s = section["id"].as_str().unwrap().into();
    let mut ready = Vec::new();
    for n in 1..=11 {
        ready.push(
            a.audio(section["current_revision"]["id"].as_str().unwrap(), n)
                .await,
        );
        w.execute(&w.claim().await.unwrap().unwrap(), &engine())
            .await
            .unwrap();
    }
    (a.u, a.b, a.s) = original;
    sqlx::query("UPDATE rendition_alignments SET status='failed' WHERE rendition_id=?")
        .bind(&ready[0])
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE books SET trashed_at_ms=1 WHERE id=?")
        .bind(&a.b)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let v = page(&a, "").await;
    assert_eq!(
        v["stats"],
        json!({"current_stt_version":4,"batch_eligible":1,"skipped_media":0,"skipped_repair":0,"skipped_content":0,"skipped_incomplete":0,"preview_token":v["stats"]["preview_token"],"total":12,"word_complete":11,"eligible":1,"failed":1,"queued":0,"running":0})
    );
    assert_eq!(
        v["stats"],
        a.call("GET", "/admin/alignment/backfill", Value::Null)
            .await
            .1
    );
    assert_eq!(v["filtered_total"], 1);
    let item = &v["items"][0];
    assert_eq!(item["rendition_id"], old);
    assert_eq!(item["owner_id"], a.u);
    assert_eq!(item["book_id"], a.b);
    assert_eq!(item["section_id"], a.s);
    assert_eq!(item["revision_number"], 1);
    assert_eq!(item["is_current_revision"], false);
    for k in ["selected", "effective", "trashed"] {
        assert_eq!(item[k], true);
    }
    assert_eq!(item["category"], "unknown");
    assert_eq!(item["voice_display_name"], "参考声音");
    assert_eq!(item["attempts"], 3);
    assert_eq!(item["stt_version"], 2);
    assert_eq!(v["current_stt_version"], 4);
    assert_eq!(v["last_successful_test_at_ms"], 123);
    for secret in [
        "secret",
        "private",
        "正文",
        "audio/",
        "file_path",
        "last_error",
        "upstream",
        "url",
        "last_checked",
    ] {
        assert!(!v.to_string().contains(secret));
    }
    assert_eq!(page(&a, "?user=partner").await["filtered_total"], 0);
    let generations = || {
        sqlx::query_as::<_,(String,i64)>("SELECT rendition_id,generation FROM rendition_alignments WHERE rendition_id!=? ORDER BY rendition_id").bind(&old).fetch_all(&a.f.pool)
    };
    let before = generations().await.unwrap();
    let path = format!("{PATH}/{old}/retry");
    let input = json!({"expected_generation":1});
    assert_eq!(
        a.f.call("POST", &path, &cookie, token, None, input.clone())
            .await
            .0,
        403
    );
    assert_eq!(
        a.f.call("POST", &path, &a.c, "bad", None, input.clone())
            .await
            .0,
        403
    );
    let (first, second) = tokio::join!(
        a.call("POST", &path, input.clone()),
        a.call("POST", &path, input.clone())
    );
    assert!(matches!(
        (first.0.as_u16(), second.0.as_u16()),
        (202, 409) | (409, 202)
    ));
    w.execute(&w.claim().await.unwrap().unwrap(), &engine())
        .await
        .unwrap();
    assert_eq!(page(&a, "").await["stats"]["word_complete"], 12);
    assert_eq!(generations().await.unwrap(), before);
    assert_eq!(
        a.call("GET", &format!("{path}?generation=2"), Value::Null)
            .await
            .1["status"],
        "ready"
    );
    // Restore the failed fixture to test mixed eligibility.
    sqlx::query("UPDATE rendition_alignments SET status='failed',granularity='chunk',artifacts_ready=0 WHERE rendition_id=?").bind(&old).execute(&a.f.pool).await.unwrap();
    std::fs::remove_file(
        a.f.files
            .resolve(&format!("audio/{}.mp3.srt", ready[1]))
            .unwrap(),
    )
    .unwrap();
    sqlx::query(
        "UPDATE rendition_alignments SET status='queued',suspend_count=2 WHERE rendition_id=?",
    )
    .bind(&ready[2])
    .execute(&a.f.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='running',lease_owner='worker',lease_expires_at_ms=10 WHERE rendition_id=?").bind(&ready[3]).execute(&a.f.pool).await.unwrap();
    let repair = a.audio(&current, 4).await;
    sqlx::query("UPDATE audio_renditions SET repair_of=? WHERE id=?")
        .bind(&old)
        .bind(&repair)
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='failed' WHERE rendition_id=?")
        .bind(&repair)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        page(&a, "").await["stats"],
        json!({"current_stt_version":4,"batch_eligible":2,"skipped_media":0,"skipped_repair":1,"skipped_content":0,"skipped_incomplete":0,"preview_token":page(&a,"").await["stats"]["preview_token"],"total":13,"word_complete":8,"eligible":2,"failed":1,"queued":1,"running":1})
    );
    // In the same preview, damaged subtitles and a timeout can run while
    // all three manual categories, a repair and active jobs stay untouched.
    sqlx::query("UPDATE rendition_alignments SET last_error='stt timeout' WHERE rendition_id=?")
        .bind(&old)
        .execute(&a.f.pool)
        .await
        .unwrap();
    for (id, reason) in ready[4..7].iter().zip([
        "STT response not usable for this audio",
        "audio incomplete: 10.0% of text not heard (worst chunk 30.0%)",
        "alignment media unavailable; retry after checking audio",
    ]) {
        sqlx::query("UPDATE rendition_alignments SET status='failed',last_error=?,artifacts_ready=0 WHERE rendition_id=?").bind(reason).bind(id).execute(&a.f.pool).await.unwrap();
    }
    sqlx::query("UPDATE rendition_alignments SET force=1")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let mixed = page(&a, "").await;
    for key in [
        "skipped_media",
        "skipped_incomplete",
        "skipped_content",
        "skipped_repair",
    ] {
        assert_eq!(mixed["stats"][key], 1);
    }
    assert_eq!(mixed["stats"]["batch_eligible"], 2);
    let submitted = a
        .call(
            "POST",
            "/admin/alignment/backfill",
            json!({"preview_token":mixed["stats"]["preview_token"]}),
        )
        .await;
    assert_eq!(submitted.0, 202);
    assert_eq!(submitted.1["accepted"], 2);
    let jobs: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT rendition_id,generation,status FROM rendition_alignments WHERE force=0",
    )
    .fetch_all(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs.contains(&(old, 3, "queued".into())));
    assert!(jobs.contains(&(ready[1].clone(), 2, "queued".into())));
    assert_eq!(
        a.f.call("GET", PATH, &cookie, token, None, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn failures_cursor_filters_revocation_and_page_cost() {
    let a = AudioFixture::new().await;
    let mut ids = Vec::new();
    for _ in 0..105 {
        ids.push(a.audio(&a.r, 1).await);
    }
    ids.sort_by(|a, b| b.cmp(a));
    sqlx::query(
        "UPDATE rendition_alignments SET status='failed',updated_at_ms=10,last_error='stt offline'",
    )
    .execute(&a.f.pool)
    .await
    .unwrap();
    let v = page(&a, "").await;
    assert_eq!(v["items"].as_array().unwrap().len(), 20);
    assert_eq!(
        v["items"][0]["rendition_id"],
        a.list().await["effective_rendition_id"]
    );
    assert_eq!(v["items"][0]["effective"], true);
    assert_eq!(v["items"][0]["is_current_revision"], true);
    assert!(v["items"][0]["stt_version"].is_null());
    let v = page(
        &a,
        "?user=+ADMIN+&book=%E4%B9%A6&category=speech_offline&limit=1",
    )
    .await;
    assert_eq!(v["filtered_total"], 105);
    let cursor = v["next_cursor"].as_str().unwrap();
    assert_eq!(v["items"][0]["rendition_id"], ids[0]);
    sqlx::query("DELETE FROM audio_renditions WHERE id=?")
        .bind(&ids[0])
        .execute(&a.f.pool)
        .await
        .unwrap();
    let query =
        format!("?user=admin&book=%E4%B9%A6&category=speech_offline&limit=100&cursor={cursor}");
    let v = page(&a, &query).await;
    assert_eq!(v["filtered_total"], 104);
    assert_eq!(v["items"].as_array().unwrap().len(), 100);
    assert_eq!(v["items"][0]["rendition_id"], ids[1]);
    assert_eq!(v["items"][99]["rendition_id"], ids[100]);
    assert_eq!(page(&a, "?category=unknown").await["filtered_total"], 0);
    for bad in [
        "?cursor=bad",
        "?limit=101",
        "?limit=0",
        "?limit=x",
        "?category=bogus",
        "?book=%00",
        "?other=1",
        "?user=a&user=b",
        &format!("?cursor={cursor}"),
        &format!("?book={}", "x".repeat(201)),
    ] {
        assert_eq!(
            a.call("GET", &format!("{PATH}{bad}"), Value::Null).await.0,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
    }
    a.call("POST","/admin/users",json!({"username":"partner","display_name":"合成用户","role":"admin","password":"synthetic-password"})).await;
    sqlx::query("UPDATE users SET must_change_password=0 WHERE username='partner'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let (_, cookie) = a.f.login("partner", "synthetic-password").await;
    assert_eq!(
        a.f.call(
            "GET",
            &format!("{PATH}{query}"),
            &cookie,
            "",
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    sqlx::query("UPDATE users SET role='user' WHERE username='admin'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("GET", PATH, Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("DELETE FROM auth_sessions")
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("GET", PATH, Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn failures_only_current_checked_measurements() {
    let a = AudioFixture::new().await;
    a.audio(&a.r, 1).await;
    let d = alignment::AudioIncomplete {
        level: alignment::Completeness::Reject,
        unspoken_ratio: 0.2,
        worst_chunk_ratio: 0.3,
        unspoken_units: 2,
        units: 10,
    };
    sqlx::query("UPDATE rendition_alignments SET status='failed',audio_incomplete=?")
        .bind(d.to_json())
        .execute(&a.f.pool)
        .await
        .unwrap();
    for (error, category) in [
        ("stt auth failed", "speech_authentication"),
        (
            "speech helper unreachable or timed out",
            "speech_unreachable",
        ),
        ("STT response not usable for this audio", "content_unusable"),
        (
            "alignment unavailable; retry after checking external STT",
            "alignment_unavailable",
        ),
        (
            "audio incomplete: 10.0% of text not heard (worst chunk 30.0%)",
            "audio_incomplete",
        ),
        ("audio incomplete SECRET", "unknown"),
    ] {
        sqlx::query("UPDATE rendition_alignments SET last_error=?")
            .bind(error)
            .execute(&a.f.pool)
            .await
            .unwrap();
        let v = page(&a, "").await;
        assert_eq!(v["items"][0]["category"], category);
        assert!(v["items"][0]["audio_incomplete"].is_null());
    }
    sqlx::query("UPDATE rendition_alignments SET last_error=?, audio_incomplete=?")
        .bind(d.to_string())
        .bind(d.to_json())
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        page(&a, "").await["items"][0]["audio_incomplete"]["unspoken_units"],
        2
    );
    for bad in [
        "{}",
        &d.to_json().replace("0.2", "2.5"),
        &d.to_json().replace("reject", "warning"),
        &d.to_json().replace(":10", ":0"),
    ] {
        sqlx::query("UPDATE rendition_alignments SET audio_incomplete=?")
            .bind(bad)
            .execute(&a.f.pool)
            .await
            .unwrap();
        assert!(page(&a, "").await["items"][0]["audio_incomplete"].is_null());
    }
}

#[tokio::test]
async fn failures_audio_incomplete_worker_and_count_rounded_regressions() {
    let a = AudioFixture::new().await;
    // Real simulated STT for 1009 consecutive Hanzi with [500,556) missing:
    // 56 unspoken units, persisted JSON six-decimal ratio 0.0555, worker
    // Display from the raw ratio 5.6%. The old rounded-Display comparison
    // swallowed this valid measurement and returned null.
    let text: String = (0..1009)
        .map(|index| char::from_u32(0x4e00 + index as u32).unwrap())
        .collect();
    sqlx::query("UPDATE section_revisions SET text=?,char_count=? WHERE id=?")
        .bind(&text)
        .bind(text.chars().count() as i64)
        .bind(&a.r)
        .execute(&a.f.pool)
        .await
        .unwrap();
    let id = a.audio(&a.r, 1).await;
    let mut tokens = Vec::new();
    let mut spoken = 0usize;
    for (index, ch) in text.chars().enumerate() {
        if (500..556).contains(&index) {
            continue;
        }
        let start = spoken as f64 * 0.02;
        spoken += 1;
        tokens.push(RecToken {
            text: ch.to_string(),
            start,
            end: start + 0.02,
        });
    }
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    w.execute(&claim, &FakeTimestamper(tokens)).await.unwrap();
    let (state, error, diagnostic): (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT status,last_error,audio_incomplete FROM rendition_alignments WHERE rendition_id=?",
    )
    .bind(&id)
    .fetch_one(&a.f.pool)
    .await
    .unwrap();
    assert_eq!(state, "failed");
    assert_eq!(
        error.as_deref(),
        Some("audio incomplete: 5.6% of text not heard (worst chunk 5.6%)")
    );
    let parsed = alignment::AudioIncomplete::parse(diagnostic.as_deref().unwrap()).unwrap();
    assert_eq!((parsed.unspoken_units, parsed.units), (56, 1009));
    assert_eq!(parsed.unspoken_ratio, 0.0555);
    assert_eq!(parsed.worst_chunk_ratio, 0.0555);
    let v = page(&a, "").await;
    let m = &v["items"][0]["audio_incomplete"];
    assert_eq!(v["items"][0]["category"], "audio_incomplete");
    assert_eq!(m["level"], "reject");
    assert_eq!(m["unspoken_units"], 56);
    assert_eq!(m["units"], 1009);
    assert_eq!(m["unspoken_ratio"], 0.0555);
    assert_eq!(m["worst_chunk_ratio"], 0.0555);
    assert_eq!(m["unspoken_percent_tenths"], 56);
    assert_eq!(m["worst_chunk_percent_tenths"], 56);

    // Count-ratio fixtures generated by the real Display and to_json: both
    // raw ratios round to JSON 0.0015, but worker Display is 0.2% for 9/5999
    // and 0.1% for 9/6001, with a 30% worst chunk.
    for (unspoken_units, units, displayed, tenths) in [
        (9usize, 5999usize, "0.2%", 2),
        (9usize, 6001usize, "0.1%", 1),
    ] {
        let d = alignment::AudioIncomplete {
            level: alignment::Completeness::Reject,
            unspoken_ratio: unspoken_units as f64 / units as f64,
            worst_chunk_ratio: 0.3,
            unspoken_units,
            units,
        };
        let error = d.to_string();
        assert_eq!(
            error,
            format!("audio incomplete: {displayed} of text not heard (worst chunk 30.0%)")
        );
        let diagnostic = d.to_json();
        let fixture: Value = serde_json::from_str(&diagnostic).unwrap();
        assert_eq!(fixture["unspoken_ratio"], 0.0015);
        assert_eq!(fixture["worst_chunk_ratio"], 0.3);
        sqlx::query(
            "UPDATE rendition_alignments SET status='failed',last_error=?,audio_incomplete=? WHERE rendition_id=?",
        )
        .bind(&error)
        .bind(&diagnostic)
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
        let v = page(&a, "").await;
        let item = &v["items"][0];
        assert_eq!(item["category"], "audio_incomplete");
        assert_eq!(item["audio_incomplete"]["unspoken_units"], unspoken_units);
        assert_eq!(item["audio_incomplete"]["units"], units);
        assert_eq!(item["audio_incomplete"]["unspoken_ratio"], 0.0015);
        assert_eq!(item["audio_incomplete"]["worst_chunk_ratio"], 0.3);
        assert_eq!(item["audio_incomplete"]["unspoken_percent_tenths"], tenths);
        assert_eq!(item["audio_incomplete"]["worst_chunk_percent_tenths"], 300);
    }
}

#[tokio::test]
async fn failures_audio_incomplete_worst_interval_and_forged_measurements() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let sample = |worst: f64| alignment::AudioIncomplete {
        level: alignment::Completeness::Reject,
        unspoken_ratio: 56.0 / 1009.0,
        worst_chunk_ratio: worst,
        unspoken_units: 56,
        units: 1009,
    };
    // Both sides of the worst-chunk one-decimal boundary round to the same
    // six-decimal JSON value 0.1235 and are genuinely possible.
    for (worst, displayed, tenths) in [(0.1234998, "12.3%", 123), (0.1235002, "12.4%", 124)] {
        let d = sample(worst);
        let error = d.to_string();
        assert_eq!(
            error,
            format!("audio incomplete: 5.6% of text not heard (worst chunk {displayed})")
        );
        let diagnostic = d.to_json();
        let fixture: Value = serde_json::from_str(&diagnostic).unwrap();
        assert_eq!(fixture["worst_chunk_ratio"], 0.1235);
        sqlx::query(
            "UPDATE rendition_alignments SET status='failed',last_error=?,audio_incomplete=? WHERE rendition_id=?",
        )
        .bind(&error)
        .bind(&diagnostic)
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
        let v = page(&a, "").await;
        let item = &v["items"][0];
        assert_eq!(item["category"], "audio_incomplete");
        assert_eq!(item["audio_incomplete"]["unspoken_units"], 56);
        assert_eq!(item["audio_incomplete"]["units"], 1009);
        assert_eq!(item["audio_incomplete"]["worst_chunk_ratio"], 0.1235);
        assert_eq!(item["audio_incomplete"]["unspoken_percent_tenths"], 56);
        assert_eq!(
            item["audio_incomplete"]["worst_chunk_percent_tenths"],
            tenths
        );
    }
    // Forged or stale percentages, count mismatches and out-of-range values
    // stay hidden even when the category sentence matches.
    let valid = sample(0.1234998);
    let diagnostic = valid.to_json();
    for bad_error in [
        "audio incomplete: 5.6% of text not heard (worst chunk 12.5%)",
        "audio incomplete: 5.6% of text not heard (worst chunk 12.2%)",
        // The six-decimal Display of 0.0555 would be 5.5%, but the worker
        // raw count ratio 56/1009 formats as 5.6%.
        "audio incomplete: 5.5% of text not heard (worst chunk 12.3%)",
    ] {
        sqlx::query(
            "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
        )
        .bind(bad_error)
        .bind(&diagnostic)
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
        let v = page(&a, "").await;
        assert_eq!(v["items"][0]["category"], "audio_incomplete", "{bad_error}");
        assert!(
            v["items"][0]["audio_incomplete"].is_null(),
            "{bad_error}: {v}"
        );
    }
    // Worst chunk cannot be below the raw rendition ratio even when both
    // rounded six-decimal values are equal.
    let tied = sample(56.0 / 1009.0).to_json();
    sqlx::query(
        "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
    )
    .bind("audio incomplete: 5.6% of text not heard (worst chunk 5.5%)")
    .bind(&tied)
    .bind(&id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    assert!(page(&a, "").await["items"][0]["audio_incomplete"].is_null());
    // Persisted ratio must be the six-decimal count-rounding, not merely
    // within a loose tolerance; count bounds and worst ordering still hold.
    let mut ratio_forged: Value = serde_json::from_str(&diagnostic).unwrap();
    ratio_forged["unspoken_ratio"] = json!(0.0555004);
    let forged_json = ratio_forged.to_string();
    sqlx::query(
        "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
    )
    .bind(valid.to_string())
    .bind(&forged_json)
    .bind(&id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    assert!(page(&a, "").await["items"][0]["audio_incomplete"].is_null());
    let mut count_forged: Value = serde_json::from_str(&diagnostic).unwrap();
    count_forged["unspoken_units"] = json!(55);
    let forged_json = count_forged.to_string();
    sqlx::query(
        "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
    )
    .bind(valid.to_string())
    .bind(&forged_json)
    .bind(&id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    assert!(page(&a, "").await["items"][0]["audio_incomplete"].is_null());
    // Stale diagnostics with a newer non-incomplete error stay hidden.
    sqlx::query(
        "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
    )
    .bind("stt offline")
    .bind(&diagnostic)
    .bind(&id)
    .execute(&a.f.pool)
    .await
    .unwrap();
    let v = page(&a, "").await;
    assert_eq!(v["items"][0]["category"], "speech_offline");
    assert!(v["items"][0]["audio_incomplete"].is_null());
    // Out-of-range percentages fail the fixed sentence whitelist.
    for bad_error in [
        "audio incomplete: 100.1% of text not heard (worst chunk 30.0%)",
        "audio incomplete: 5.6% of text not heard (worst chunk 101.0%)",
        "audio incomplete: -0.1% of text not heard (worst chunk 30.0%)",
    ] {
        sqlx::query(
            "UPDATE rendition_alignments SET last_error=?,audio_incomplete=? WHERE rendition_id=?",
        )
        .bind(bad_error)
        .bind(&diagnostic)
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
        let v = page(&a, "").await;
        assert_eq!(v["items"][0]["category"], "unknown", "{bad_error}");
        assert!(v["items"][0]["audio_incomplete"].is_null(), "{bad_error}");
    }
}

#[tokio::test]
async fn failures_require_a_possible_rejection_without_losing_category_or_totals() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    for (unspoken_units, units, worst_chunk_ratio, possible) in [
        (1, 100, 0.01, false),
        (10, 1000, 0.10, false),
        // All three overall ratios persist as 0.05 and display as 5.0%.
        (499999, 10000000, 0.10, false),
        (500000, 10000000, 0.10, true),
        (500001, 10000000, 0.10, true),
        // All display as 20.0%, but 0.199999 cannot reach the threshold.
        (1, 100, 0.199999, false),
        (1, 100, 0.20, true),
        (1, 100, 0.200001, true),
        (1, 10000000, 1.0, true),
        (1, 1, 1.0, true),
    ] {
        let d = alignment::AudioIncomplete {
            level: alignment::Completeness::Reject,
            unspoken_ratio: unspoken_units as f64 / units as f64,
            worst_chunk_ratio,
            unspoken_units,
            units,
        };
        sqlx::query("UPDATE rendition_alignments SET status='failed',last_error=?,audio_incomplete=? WHERE rendition_id=?")
            .bind(d.to_string()).bind(d.to_json()).bind(&id).execute(&a.f.pool).await.unwrap();
        let v = page(&a, "?category=audio_incomplete").await;
        assert_eq!(v["stats"]["failed"], 1);
        assert_eq!(v["filtered_total"], 1);
        assert_eq!(v["items"][0]["category"], "audio_incomplete");
        assert_eq!(
            v["items"][0]["audio_incomplete"].is_object(),
            possible,
            "{d}: {v}"
        );
    }
}

#[tokio::test]
async fn alignment_retry_history_suspension_batch_race_and_stale_preview() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let route = format!("{PATH}/{id}/retry");
    let progress = |generation| format!("{route}?generation={generation}");
    let batch = "/admin/alignment/backfill";
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='private legacy error',attempts=2").execute(&a.f.pool).await.unwrap();
    sqlx::query("UPDATE stt_settings SET enabled=1,endpoint_url='http://synthetic-stt.invalid/v1/audio/transcriptions'").execute(&a.f.pool).await.unwrap();
    let stale = preview(&a).await;
    let input = json!({"expected_generation":1});
    for invalid in [
        json!({}),
        json!({"expected_generation":1,"force":true}),
        json!({"expected_generation":"1"}),
        json!({"expected_generation":0}),
    ] {
        assert!(a.call("POST", &route, invalid).await.0.is_client_error());
    }
    let req = Request::post(format!("/api/v1{route}"))
        .header("origin", "https://invalid.example")
        .header("cookie", &a.c)
        .header("x-csrf-token", &a.t)
        .header("content-type", "application/json")
        .body(Body::from(input.to_string()))
        .unwrap();
    assert_eq!(a.f.app.clone().oneshot(req).await.unwrap().status(), 403);
    let (one, all) = tokio::join!(
        a.call("POST", &route, input),
        a.call("POST", batch, stale.clone())
    );
    assert!(matches!(
        (one.0.as_u16(), all.0.as_u16()),
        (202, 409) | (409, 202)
    ));
    assert_eq!(
        a.call("GET", &progress(1), Value::Null).await.1["status"],
        "superseded"
    );
    for (error, expected) in [
        ("stt offline", "suspended"),
        ("stt auth failed", "suspended"),
        ("stt timeout", "queued"),
        ("stt timeout", "queued"),
        ("stt timeout", "failed"),
    ] {
        sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0")
            .execute(&a.f.pool)
            .await
            .unwrap();
        let claim = w.claim().await.unwrap().unwrap();
        assert_eq!(claim.generation, 2);
        assert_eq!(
            a.call("GET", &progress(2), Value::Null).await.1["status"],
            "running"
        );
        sqlx::query("UPDATE stt_settings SET health_status='ok',auth_failed_at_ms=NULL")
            .execute(&a.f.pool)
            .await
            .unwrap();
        w.execute(
            &claim,
            &ExternalResult {
                version: 1,
                error: Some(error),
            },
        )
        .await
        .unwrap();
        let p = a.call("GET", &progress(2), Value::Null).await.1;
        assert_eq!(p["status"], expected, "{p}");
        assert!(!p.to_string().contains("private legacy"));
        if expected == "failed" {
            assert_eq!(p["latest"]["category"], "speech_timeout");
            assert_eq!(p["latest"]["attempts"], 3);
            assert_eq!(p["latest"]["stt_version"], 1);
            assert_eq!(p["previous"]["category"], "unknown");
        } else {
            assert_eq!(p["latest"]["generation"], 1);
            assert!(p["previous"].is_null());
        }
    }
    assert_eq!(a.call("POST", batch, stale).await.0, 409);
    assert_eq!(
        a.call("POST", &route, json!({"expected_generation":2}))
            .await
            .0,
        202
    );
    w.execute(
        &w.claim().await.unwrap().unwrap(),
        &ExternalResult {
            version: 1,
            error: Some("invalid stt response"),
        },
    )
    .await
    .unwrap();
    let v = page(&a, "").await;
    assert_eq!(v["items"][0]["previous"]["category"], "speech_timeout");
    assert_eq!(v["items"][0]["category"], "content_unusable");
    assert_eq!(v["stats"]["skipped_content"], 1);
    assert_eq!(v["stats"]["batch_eligible"], 0);
    assert_eq!(
        a.call("POST", &route, json!({"expected_generation":3}))
            .await
            .0,
        422
    );
    assert_eq!(
        a.call(
            "POST",
            &route,
            json!({"expected_generation":3,"reviewed":true})
        )
        .await
        .0,
        202
    );
    let claim = w.claim().await.unwrap().unwrap();
    let edit = json!({"enabled":true,"endpoint_url":"http://synthetic-stt.invalid/v1/audio/transcriptions","model":"synthetic","api_key_action":"keep","segment_max_seconds":30,"timeout_seconds":15});
    assert_eq!(
        a.f.call("PUT", "/admin/stt", &a.c, &a.t, Some("\"1\""), edit)
            .await
            .0,
        200
    );
    w.execute(&claim, &Broken).await.unwrap();
    assert_eq!(
        a.call("GET", &progress(4), Value::Null).await.1["status"],
        "superseded"
    );
    let p = a.call("GET", &progress(5), Value::Null).await.1;
    assert_eq!(p["latest"]["generation"], 3);
    assert_eq!(p["previous"]["generation"], 2);
    sqlx::query("DELETE FROM audio_renditions WHERE id=?")
        .bind(&id)
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(a.call("GET", &progress(5), Value::Null).await.0, 404);
}

#[tokio::test]
async fn alignment_media_probe_and_repair_fence() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let w = worker(&a);
    let route = format!("{PATH}/{id}/retry");
    let path = format!("audio/{id}.mp3");
    for (bytes, diagnosis) in [
        (Some(250), "decode"),
        (Some(1), "length"),
        (None, "missing"),
    ] {
        if let Some(n) = bytes {
            a.f.files.write_atomic(&path, &vec![0; n]).unwrap()
        } else {
            std::fs::remove_file(a.f.files.resolve(&path).unwrap()).unwrap()
        }
        let claim = w.claim().await.unwrap().unwrap();
        w.execute(&claim, &Broken).await.unwrap();
        let p = page(&a, "").await;
        assert_eq!(p["items"][0]["media"], diagnosis);
        assert_eq!(p["stats"]["skipped_media"], 1);
        assert_eq!(
            a.call(
                "POST",
                &route,
                json!({"expected_generation":claim.generation})
            )
            .await
            .0,
            409
        );
        a.call("POST", &format!("/audio/{id}/alignment"), Value::Null)
            .await;
    }
    a.f.files.write_atomic(&path, &[0; 250]).unwrap();
    w.execute(&w.claim().await.unwrap().unwrap(), &engine())
        .await
        .unwrap();
    let subtitle = a.f.files.resolve(&format!("{path}.srt")).unwrap();
    let saved = std::fs::read(&subtitle).unwrap();
    std::fs::remove_file(&subtitle).unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='stt timeout'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let stale = preview(&a).await;
    let lock = a.f.files.deletion_guard().unwrap().unwrap();
    let request = a.call("POST", &route, json!({"expected_generation":4}));
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), &mut request)
            .await
            .is_err()
    );
    std::fs::write(&subtitle, saved).unwrap();
    drop(lock);
    assert_eq!(request.await.0, 409);
    assert_eq!(
        a.call("POST", "/admin/alignment/backfill", stale).await.0,
        409
    );
    assert_eq!(page(&a, "").await["stats"]["word_complete"], 1);
}

#[tokio::test]
async fn alignment_media_recheck_updates_only_current_slot_and_recovery_is_not_a_failure() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let route = format!("{PATH}/{id}/retry");
    let file = format!("audio/{id}.mp3");
    let input = json!({"expected_generation":2});
    let audio = std::process::Command::new("ffmpeg")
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
        .unwrap();
    assert!(audio.status.success());
    let bytes = audio.stdout.len();
    sqlx::query("UPDATE audio_renditions SET byte_size=?")
        .bind(bytes as i64)
        .execute(&a.f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE rendition_alignments SET status='failed',generation=2,last_error='alignment media unavailable; retry after checking audio'").execute(&a.f.pool).await.unwrap();
    assert_eq!(page(&a, "").await["items"][0]["media"], "unchecked");
    let path = a.f.files.resolve(&file).unwrap();
    std::fs::remove_file(&path).unwrap();
    let dir = path.parent().unwrap();
    let hidden = dir.with_extension("away");
    std::fs::rename(dir, &hidden).unwrap();
    for expected in ["storage", "missing", "length", "decode"] {
        match expected {
            "missing" => std::fs::rename(&hidden, dir).unwrap(),
            "length" => a.f.files.write_atomic(&file, b"bad").unwrap(),
            "decode" => a.f.files.write_atomic(&file, &vec![0; bytes]).unwrap(),
            _ => {}
        }
        assert_eq!(a.call("POST", &route, input.clone()).await.0, 409);
        let p = page(&a, "").await;
        assert_eq!(p["items"][0]["media"], expected, "{p}");
        assert_eq!(p["items"][0]["generation"], 2);
        if expected == "storage" {
            assert!(p["items"][0]["previous"].is_null());
            sqlx::query("UPDATE rendition_alignments SET previous_failure=?")
                .bind(
                    json!({"category":"unknown","generation":1,"updated_at_ms":1,"attempts":1})
                        .to_string(),
                )
                .execute(&a.f.pool)
                .await
                .unwrap();
        } else {
            assert_eq!(p["items"][0]["previous"]["generation"], 1);
        }
    }
    a.f.files.write_atomic(&file, &audio.stdout).unwrap();
    assert_eq!(a.call("POST", &route, input.clone()).await.0, 202);
    assert_eq!(a.call("POST", &route, input).await.0, 409);
    let w = worker(&a);
    let claim = w.claim().await.unwrap().unwrap();
    assert_eq!(claim.generation, 3);
    sqlx::query("UPDATE rendition_alignments SET lease_expires_at_ms=0")
        .execute(&a.f.pool)
        .await
        .unwrap();
    w.recover_maintenance().await.unwrap();
    let p = a
        .call("GET", &format!("{route}?generation=3"), Value::Null)
        .await
        .1;
    assert_eq!(p["latest"]["media"], "ok");
    assert_eq!(p["latest"]["generation"], 2);
    assert_eq!(p["previous"]["generation"], 1);
}

#[tokio::test]
async fn alignment_invalid_writes_never_wait_for_media_and_recheck_writer_session() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let route = format!("{PATH}/{id}/retry");
    let batch = "/admin/alignment/backfill";
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='stt timeout'")
        .execute(&a.f.pool)
        .await
        .unwrap();
    let input = json!({"expected_generation":1});
    let token = preview(&a).await;
    let lock = a.f.files.deletion_guard().unwrap().unwrap();
    for (url, body) in [(batch, &token), (route.as_str(), &input)] {
        for (origin, csrf, cookie, code) in [
            ("https://invalid.example", a.t.as_str(), a.c.as_str(), 403),
            ("https://localhost", "bad", &a.c, 403),
            ("https://localhost", "bad", "", 401),
        ] {
            let req = Request::post(format!("/api/v1{url}"))
                .header("origin", origin)
                .header("cookie", cookie)
                .header("x-csrf-token", csrf)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            assert_eq!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    a.f.app.clone().oneshot(req)
                )
                .await
                .unwrap()
                .unwrap()
                .status(),
                code
            );
        }
    }
    drop(lock);
    for token in ["a".repeat(63), "A".repeat(64), "g".repeat(64)] {
        assert_eq!(
            a.call("POST", batch, json!({"preview_token":token}))
                .await
                .0,
            422
        );
    }
    assert_eq!(
        a.call("POST", &format!("{PATH}/absent/retry"), input.clone())
            .await
            .0,
        404
    );
    let mut tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM auth_sessions")
        .execute(&mut *tx)
        .await
        .unwrap();
    let both = async { tokio::join!(a.call("POST", &route, input), a.call("POST", batch, token)) };
    tokio::pin!(both);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut both)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    let (one, all) = both.await;
    assert_eq!(one.0, 401);
    assert_eq!(all.0, 401);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT generation FROM rendition_alignments")
            .fetch_one(&a.f.pool)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn alignment_owner_reject_is_current_only_and_media_probe_cannot_write_a_new_generation() {
    let a = AudioFixture::new().await;
    let id = a.audio(&a.r, 1).await;
    let owner = format!("/audio/{id}/alignment");
    let route = format!("{PATH}/{id}/retry");
    let diagnostic = alignment::AudioIncomplete {
        level: alignment::Completeness::Reject,
        unspoken_ratio: 0.2,
        worst_chunk_ratio: 0.3,
        units: 10,
        unspoken_units: 2,
    };
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error=?,audio_incomplete=?")
        .bind(diagnostic.to_string())
        .bind(diagnostic.to_json())
        .execute(&a.f.pool)
        .await
        .unwrap();
    assert_eq!(
        a.call("GET", &owner, Value::Null).await.1["audio_incomplete"]["level"],
        "reject"
    );
    sqlx::query("UPDATE rendition_alignments SET status='failed',last_error='alignment media unavailable; retry after checking audio'").execute(&a.f.pool).await.unwrap();
    assert!(a
        .call("GET", &owner, Value::Null)
        .await
        .1
        .get("audio_incomplete")
        .is_none());
    assert!(sqlx::query_scalar::<_, Option<String>>(
        "SELECT audio_incomplete FROM rendition_alignments"
    )
    .fetch_one(&a.f.pool)
    .await
    .unwrap()
    .is_none());
    std::fs::remove_file(a.f.files.resolve(&format!("audio/{id}.mp3")).unwrap()).unwrap();
    let mut tx = a.f.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("UPDATE rendition_alignments SET generation=2")
        .execute(&mut *tx)
        .await
        .unwrap();
    let request = a.call("POST", &route, json!({"expected_generation":1}));
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut request)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assert_eq!(request.await.0, 409);
    let p = page(&a, "").await;
    assert_eq!(p["items"][0]["media"], "unchecked");
    assert_eq!(p["items"][0]["generation"], 2);
    assert!(p["items"][0]["previous"].is_null());
}
