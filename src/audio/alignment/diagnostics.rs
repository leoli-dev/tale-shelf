use super::*;
use serde_json::{json, Value};
use sqlx::sqlite::SqliteRow;
#[derive(serde::Deserialize, serde::Serialize, PartialEq, Copy, Clone)]
#[serde(rename_all = "snake_case")]
pub(super) enum Category {
    SpeechNotConfigured,
    SpeechAuthentication,
    SpeechUnreachable,
    SpeechTimeout,
    SpeechOffline,
    MediaUnavailable,
    AlignmentUnavailable,
    ContentUnusable,
    AudioIncomplete,
    Unknown,
}

// Accept only the worker's fixed sentence and bounded percentages. A prefix
// alone is insufficient evidence, even when a previous diagnostic survives.
fn percent_tenths(s: &str) -> Option<u16> {
    let (whole, digit) = s.split_once('.')?;
    let whole = whole.parse::<u16>().ok()?;
    let digit = digit.parse::<u16>().ok()?;
    if whole > 100 || digit > 9 || format!("{whole}.{digit}") != s {
        return None;
    }
    let n = whole * 10 + digit;
    (n <= 1000).then_some(n)
}

fn incomplete_percentages(error: &str) -> Option<(u16, u16)> {
    let (a, b) = error
        .strip_prefix("audio incomplete: ")
        .and_then(|s| s.strip_suffix("%)"))
        .and_then(|s| s.split_once("% of text not heard (worst chunk "))?;
    Some((percent_tenths(a)?, percent_tenths(b)?))
}

pub(super) fn category(error: Option<&str>) -> Category {
    match error {
        Some("stt disabled" | "speech helper not configured") => Category::SpeechNotConfigured,
        Some("stt auth failed" | "speech helper authentication failed") => {
            Category::SpeechAuthentication
        }
        Some("stt timeout") => Category::SpeechTimeout,
        Some("stt offline") => Category::SpeechOffline,
        Some("speech helper unreachable or timed out") => Category::SpeechUnreachable,
        Some("alignment media unavailable; retry after checking audio") => {
            Category::MediaUnavailable
        }
        Some(
            "alignment unavailable; retry after checking external STT"
            | "alignment unavailable; retry after checking the speech helper",
        ) => Category::AlignmentUnavailable,
        Some("STT response not usable for this audio") => Category::ContentUnusable,
        Some(e) if incomplete_percentages(e).is_some() => Category::AudioIncomplete,
        _ => Category::Unknown,
    }
}

fn measurement(error: Option<&str>, raw: Option<&str>) -> Option<Value> {
    let (shown_unspoken, shown_worst) = incomplete_percentages(error?)?;
    let d = AudioIncomplete::parse(raw?)?;
    if d.level != Completeness::Reject
        || d.units == 0
        || d.units > 9_007_199_254_740_991
        || d.unspoken_units == 0
        || d.unspoken_units > d.units
        || d.worst_chunk_ratio < d.unspoken_ratio
    {
        return None;
    }
    // The worker formats Display from the raw count ratio while to_json keeps
    // six decimals, so replay the worker calculation from the counts instead
    // of comparing against the rounded ratio's Display output.
    let unspoken = d.unspoken_units as f64 / d.units as f64;
    let percent = |v: f64| percent_tenths(&format!("{:.1}", v * 100.));
    if (unspoken * 1_000_000.).round() / 1_000_000. != d.unspoken_ratio
        || percent(unspoken)? != shown_unspoken
    {
        return None;
    }
    // Worst-chunk counts are not persisted. Only accept a one-decimal percent
    // that the raw ratio can display somewhere in its six-decimal rounding
    // interval, and that is not below the raw rendition ratio.
    let worst = (d.worst_chunk_ratio * 1_000_000.).round();
    if worst / 1_000_000. != d.worst_chunk_ratio {
        return None;
    }
    // Mirror assess_completeness: below 5% overall, the same feasible
    // worst-chunk value must also meet the 20% rejection threshold.
    let minimum = if unspoken >= 0.05 { unspoken } else { 0.20 };
    let low = ((worst - 0.5) / 1_000_000.).max(minimum);
    let high = ((worst + 0.5) / 1_000_000.).min(1.);
    if low > high {
        return None;
    }
    if shown_worst != percent(low)? && shown_worst != percent(high)? {
        return None;
    }
    Some(json!({
        "level": "reject",
        "unspoken_units": d.unspoken_units, "units": d.units,
        "unspoken_ratio": d.unspoken_ratio, "worst_chunk_ratio": d.worst_chunk_ratio,
        "unspoken_percent_tenths": shown_unspoken,
        "worst_chunk_percent_tenths": shown_worst,
    }))
}

// Never serialize a stored JSON object directly. Reconstruct the allowlisted
// projection and check the displayed percentages against the stored counts.
pub(super) fn history(raw: Option<&str>) -> Option<Value> {
    let v: Value = serde_json::from_str(raw?).ok()?;
    let category: Category = serde_json::from_value(v["category"].clone()).ok()?;
    let d = &v["audio_incomplete"];
    let audio = if category == Category::AudioIncomplete {
        let percent = |key: &str| {
            d[key]
                .as_u64()
                .filter(|n| *n <= 1000)
                .map(|n| format!("{}.{}", n / 10, n % 10))
        };
        percent("unspoken_percent_tenths")
            .zip(percent("worst_chunk_percent_tenths"))
            .and_then(|(a, b)| {
                measurement(
                    Some(&format!(
                        "audio incomplete: {a}% of text not heard (worst chunk {b}%)"
                    )),
                    Some(&d.to_string()),
                )
            })
    } else {
        None
    };
    let media = v["media"]
        .as_str()
        .filter(|m| {
            matches!(
                *m,
                "ok" | "storage" | "missing" | "length" | "decode" | "unknown"
            )
        })
        .unwrap_or("unchecked");
    Some(
        json!({"generation":v["generation"].as_u64().filter(|n|*n>0)?,"updated_at_ms":v["updated_at_ms"].as_u64()?,"attempts":v["attempts"].as_u64()?,"stt_version":v["stt_version"].as_u64().filter(|n|*n>0),"category":category,"audio_incomplete":audio,"media":media}),
    )
}

pub(super) fn diagnostic(row: &SqliteRow, media: &str) -> Value {
    let error = row.get("error");
    json!({"generation":row.get::<i64,_>("generation"),"updated_at_ms":row.get::<i64,_>("updated_at_ms"),"attempts":row.get::<i64,_>("attempts"),
        "category":category(error),"audio_incomplete":measurement(error,row.get("diagnostic")),
        "stt_version":row.get::<Option<i64>,_>("stt_version").filter(|v|*v>0),"media":media})
}

pub(super) async fn preserve(
    c: &mut sqlx::SqliteConnection,
    id: &str,
    media: &str,
) -> std::result::Result<(), sqlx::Error> {
    let Some(row)=sqlx::query("SELECT generation,attempts,updated_at_ms,stt_version,latest_failure,
        CASE WHEN length(CAST(last_error AS BLOB))<=160 THEN last_error END AS error,
        CASE WHEN length(CAST(audio_incomplete AS BLOB))<=1024 THEN audio_incomplete END AS diagnostic
        FROM rendition_alignments WHERE rendition_id=? AND status='failed'").bind(id).fetch_optional(&mut *c).await? else{return Ok(())};
    let latest = history(row.get("latest_failure"));
    let next = diagnostic(&row, media);
    if latest
        .as_ref()
        .is_some_and(|v| v["generation"] == next["generation"])
    {
        if media != "unchecked" && next["category"] == "media_unavailable" {
            sqlx::query("UPDATE rendition_alignments SET latest_failure=? WHERE rendition_id=?")
                .bind(next.to_string())
                .bind(id)
                .execute(c)
                .await?;
        }
        return Ok(());
    }
    sqlx::query(
        "UPDATE rendition_alignments SET previous_failure=?,latest_failure=? WHERE rendition_id=?",
    )
    .bind(latest.map(|v| v.to_string()))
    .bind(next.to_string())
    .bind(id)
    .execute(c)
    .await?;
    Ok(())
}

// Only open a bounded regular file. Feed a descriptor to the MP3 demuxer,
// never a path or an autodetected playlist. No decoder output reaches logs.
pub(super) async fn probe(files: &Files, path: &str, bytes: i64) -> &'static str {
    use std::{io::ErrorKind, process::Stdio};
    if !path.starts_with("audio/") || !path.ends_with(".mp3") {
        return "unknown";
    }
    let input = match files.media_input(path, crate::stt::openai::MAX_AUDIO_BYTES) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return if files
                .resolve(path)
                .is_ok_and(|p| p.parent().is_some_and(|dir| dir.is_dir()))
            {
                "missing"
            } else {
                "storage"
            };
        }
        Err(e) if e.kind() == ErrorKind::Other => return "unknown",
        Err(_) => return "storage",
    };
    match input.metadata() {
        Err(_) => return "storage",
        Ok(m) if bytes <= 0 || m.len() != bytes as u64 => return "length",
        _ => {}
    }
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.kill_on_drop(true)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-abort_on",
            "empty_output",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mp3",
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Match the full-file conversion ceiling for up to six hours of audio.
    // Timeout or process interruption is inconclusive, never evidence of damage.
    match tokio::time::timeout(Duration::from_secs(120), cmd.status()).await {
        Ok(Ok(s)) if s.success() => "ok",
        Ok(Ok(s)) if s.code().is_some() => "decode",
        _ => "unknown",
    }
}
