//! 使用已保存的精确分块边界。不推算块内位置，也不拉伸分块时长来匹配单独测量的合并 MP3 时长。
use crate::library::{begin, internal, missing, LibraryState};
use axum::{
    extract::{rejection::QueryRejection, Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;

pub(super) fn routes() -> Router<LibraryState> {
    Router::new().route("/api/v1/audio/{id}/timings", get(read))
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Chunk {
    pub start_char: i64,
    pub end_char: i64,
    pub start_ms: i64,
    pub end_ms: i64,
}

pub(crate) fn chunks(raw: &str, chars: i64) -> Option<Vec<Chunk>> {
    let chunks = stored_chunks(raw, chars)?;
    (!chunks.is_empty() && chunks.last()?.end_ms > 0).then_some(chunks)
}
/// 与语音识别共用的校验逻辑。区分旧版空映射、允许的不可朗读区间，以及格式错误或不完整的映射。
pub(super) fn stored_chunks(raw: &str, chars: i64) -> Option<Vec<Chunk>> {
    let chunks: Vec<Chunk> = serde_json::from_str(raw).ok()?;
    if chunks.is_empty() {
        return Some(chunks);
    }
    let mut character = 0;
    let mut time = 0;
    for c in &chunks {
        if c.start_char != character
            || c.end_char <= c.start_char
            || c.end_char > chars
            || c.start_ms != time
            || c.end_ms < c.start_ms
            || c.end_ms > 9_007_199_254_740_991
        {
            return None;
        }
        character = c.end_char;
        time = c.end_ms;
    }
    // Zero-duration (unreadable) chunks remain in the map but cannot become an
    // active cue or seek target. Gaps/partial legacy maps are not reconstructed.
    (character == chars).then_some(chunks)
}

async fn read(
    State(s): State<LibraryState>,
    h: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<TimingsQuery>, QueryRejection>,
) -> Result<Response, crate::error::ApiError> {
    // Resolve once: the omitted default must hold exactly the same media
    // snapshot lease as an explicit v1 read, including artifact recovery.
    let format = query.as_ref().ok().and_then(|q| match q.format.as_deref() {
        None | Some("audio-timings-v1") => Some("audio-timings-v1"),
        Some("stored-chunks-v1") => Some("stored-chunks-v1"),
        _ => None,
    });
    let (_snapshot, mut tx, u) = if format == Some("audio-timings-v1") {
        let (media, tx, user) = super::alignment::begin_snapshot(&s, &h).await?;
        (Some(media), tx, user)
    } else {
        let (tx, user) = begin(&s, &h, false).await?;
        (None, tx, user)
    };
    let a = super::renditions::owned(&mut tx, &u, &id).await?;
    // Authentication and ownership errors retain precedence over query errors.
    let format = format.ok_or_else(crate::library::invalid)?;
    // Resolve current location through the section: a moved section must not
    // expose an asset through its previous book's ownership.
    let r = sqlx::query("SELECT r.char_count,r.text,s.current_revision_id,b.id book_id FROM section_revisions r JOIN sections s ON s.id=r.section_id JOIN chapters c ON c.id=s.chapter_id JOIN books b ON b.id=c.book_id WHERE r.id=? AND s.id=? AND b.id=? AND b.owner_id=? AND b.trashed_at_ms IS NULL")
        .bind(a.get::<&str,_>("section_revision_id")).bind(a.get::<&str,_>("section_id"))
        .bind(a.get::<&str,_>("book_id")).bind(&u).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
    // This projection needs only size/type, never media bytes. Opening first can
    // block indefinitely on a FIFO before its type can be checked.
    let metadata = tokio::fs::metadata(s.files.resolve(a.get("file_path")).map_err(|_| missing())?)
        .await
        .map_err(|_| missing())?;
    if !metadata.is_file() {
        return Err(missing());
    }
    let available = metadata.len() > 0;
    if format == "audio-timings-v1" {
        let (_, mut triple) =
            super::alignment::load_in(&mut tx, &s.files, &id, a.get("file_path"), r.get("text"))
                .await
                .map_err(|_| missing())?;
        let bytes = std::mem::take(&mut triple[0]);
        let (status, diagnostic): (String, Option<String>) = sqlx::query_as(
            "SELECT status,audio_incomplete FROM rendition_alignments WHERE rendition_id=?",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        // the reader's primary path never calls /alignment, so the
        // completeness verdict travels as a fixed-value header.
        let mut parts: Vec<(&str, String)> = vec![
            ("content-type", "application/json".to_owned()),
            ("vary", "Cookie".to_owned()),
            ("x-alignment-status", status),
            ("x-rendition-id", id.clone()),
            ("x-revision-id", a.get::<String, _>("section_revision_id")),
            (
                "x-current-revision-id",
                r.get::<String, _>("current_revision_id"),
            ),
            ("x-section-id", a.get::<String, _>("section_id")),
        ];
        if let Some(level) = diagnostic
            .as_deref()
            .and_then(super::alignment::AudioIncomplete::parse)
            .map(|d| match d.level {
                super::alignment::Completeness::Reject => "reject",
                super::alignment::Completeness::Warn => "warning",
                super::alignment::Completeness::Pass => "pass",
            })
        {
            parts.push(("x-audio-incomplete", level.to_owned()));
        }
        let mut headers = axum::http::HeaderMap::new();
        for (name, value) in parts {
            // Static ASCII names and already-validated values: parsing cannot fail.
            headers.insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).expect("static header name"),
                axum::http::HeaderValue::from_str(&value).expect("header value"),
            );
        }
        return Ok((headers, bytes).into_response());
    }
    let cues = available
        .then(|| chunks(a.get("chunk_map_json"), r.get("char_count")))
        .flatten();
    Ok(Json(
        json!({"rendition_id":id,"section_id":a.get::<&str,_>("section_id"),
        "revision_id":a.get::<&str,_>("section_revision_id"),"current_revision_id":r.get::<&str,_>("current_revision_id"),
        "cue_version":"stored-chunks-v1","offset_unit":"unicode_codepoint","time_unit":"millisecond",
        "quality":if cues.is_some(){"chunk"}else{"unavailable"},
        "duration_ms":a.get::<i64,_>("duration_ms"),"chunks":cues.unwrap_or_default()}),
    ).into_response())
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TimingsQuery {
    format: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_stored_boundaries_and_zero_duration_are_preserved() {
        let raw = r#"[{"start_char":0,"end_char":2,"start_ms":0,"end_ms":1234},{"start_char":2,"end_char":3,"start_ms":1234,"end_ms":1234},{"start_char":3,"end_char":6,"start_ms":1234,"end_ms":4321}]"#;
        let map = chunks(raw, "中😀\nÁ。".chars().count() as i64).unwrap();
        assert_eq!(map[1].start_ms, map[1].end_ms);
        assert_eq!(map[2].end_ms, 4321);
        assert!(chunks(raw, 5).is_none());
    }
    #[test]
    fn missing_empty_partial_or_invalid_maps_have_no_speculative_fallback() {
        for raw in [
            "null",
            "{}",
            "[]",
            "bad",
            r#"[{"start_char":1,"end_char":2,"start_ms":0,"end_ms":10}]"#,
            r#"[{"start_char":0,"end_char":2,"start_ms":0,"end_ms":0}]"#,
            r#"[{"start_char":0,"end_char":2,"start_ms":0,"end_ms":-1}]"#,
        ] {
            assert!(chunks(raw, 2).is_none(), "{raw}");
        }
    }
}
