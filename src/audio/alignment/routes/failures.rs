use super::*;
use crate::library::{cursor, invalid, Page};
use axum::extract::{rejection::QueryRejection, Query};
use sha2::{Digest, Sha256};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Filters {
    #[serde(default)]
    user: String,
    #[serde(default)]
    book: String,
    category: Option<Category>,
    limit: Option<i64>,
    cursor: Option<String>,
}

fn normalize(value: &str) -> std::result::Result<String, ApiError> {
    if value.chars().count() > 200 || value.chars().any(|c| c.is_control() || c == '\u{fffd}') {
        return Err(invalid());
    }
    Ok(value.trim().to_lowercase())
}

pub(super) async fn list(
    State(s): State<LibraryState>,
    h: HeaderMap,
    query: std::result::Result<Query<Filters>, QueryRejection>,
) -> std::result::Result<Json<Value>, ApiError> {
    let _snapshot = s.files.snapshot_guard().await.map_err(internal)?;
    let (mut tx, actor) = admin(&s, &h, false).await?;
    let Query(q) = query.map_err(|_| invalid())?;
    let user = normalize(&q.user)?;
    let book = normalize(&q.book)?;
    if q.cursor.as_ref().is_some_and(|s| s.len() > 512) {
        return Err(invalid());
    }
    let page = Page {
        cursor: q.cursor,
        limit: Some(q.limit.unwrap_or(20)),
    };
    let limit = page.limit()? as usize;
    let scope = format!(
        "alignment:{:x}",
        Sha256::digest(json!([actor, user, book, q.category]).to_string())
    );
    let boundary = page.decode(&scope)?;
    let (stats, eligible) = summary(&mut tx, &s.files, None).await?;
    let failed: Vec<_> = eligible
        .into_iter()
        .filter(|v| v.status == "failed")
        .map(|v| v.id)
        .collect();
    let mut filtered_total = 0;
    let mut keys = Vec::with_capacity(limit + 1);
    // Only inspect search fields and bounded error codes before pagination.
    let rows = sqlx::query(
        "SELECT r.rendition_id,r.updated_at_ms,CASE WHEN length(CAST(r.last_error AS BLOB))<=160 THEN r.last_error END AS error,
        u.username,u.display_name,b.title FROM json_each(?) f
        JOIN rendition_alignments r ON r.rendition_id=f.value
        JOIN audio_renditions a ON a.id=r.rendition_id JOIN books b ON b.id=a.book_id
        JOIN users u ON u.id=b.owner_id ORDER BY r.updated_at_ms DESC,r.rendition_id DESC",
    )
    .bind(json!(failed).to_string())
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    for row in rows {
        let matches = |key, term: &str| {
            term.is_empty() || row.get::<&str, _>(key).to_lowercase().contains(term)
        };
        if !matches("title", &book)
            || !(matches("username", &user) || matches("display_name", &user))
            || q.category.is_some_and(|v| category(row.get("error")) != v)
        {
            continue;
        }
        filtered_total += 1;
        let key = (
            row.get::<i64, _>("updated_at_ms"),
            row.get::<String, _>("rendition_id"),
        );
        if keys.len() <= limit && boundary.as_ref().is_none_or(|b| key < *b) {
            keys.push(key);
        }
    }
    let next_cursor =
        (keys.len() > limit).then(|| cursor(&scope, keys[limit - 1].0, &keys[limit - 1].1));
    let ids: Vec<_> = keys.iter().take(limit).map(|k| &k.1).collect();
    let items = details(&mut tx, &ids).await?;
    let probe = sqlx::query(
        "SELECT version,last_successful_test_at_ms,last_test_at_ms,last_test_result FROM stt_settings WHERE singleton=1",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    Ok(Json(
        json!({"stats":stats,"filtered_total":filtered_total,"next_cursor":next_cursor,"items":items,
        "current_stt_version":probe.get::<i64,_>("version"),"last_successful_test_at_ms":probe.get::<Option<i64>,_>("last_successful_test_at_ms"),
        "last_test_at_ms":probe.get::<Option<i64>,_>("last_test_at_ms"),"last_test_result":probe.get::<Option<&str>,_>("last_test_result")}),
    ))
}

// Match renditions::view: explicit selection (even historical or repair)
// wins, otherwise newest current non-repair, with id as the tie breaker.
pub(super) async fn details(
    c: &mut sqlx::SqliteConnection,
    ids: &[&String],
) -> std::result::Result<Vec<Value>, ApiError> {
    let rows=sqlx::query("WITH page AS MATERIALIZED (
        SELECT f.key,a.id,a.section_id FROM json_each(?) f JOIN audio_renditions a ON a.id=f.value
    ), ranked AS (
        SELECT x.id,x.section_id,row_number() OVER(PARTITION BY x.section_id ORDER BY
            (x.id IS s.selected_rendition_id) DESC,x.created_at_ms DESC,x.id DESC) AS rank
        FROM audio_renditions x JOIN sections s ON s.id=x.section_id
        WHERE x.section_id IN (SELECT section_id FROM page)
         AND (x.id=s.selected_rendition_id OR (x.section_revision_id=s.current_revision_id AND x.repair_of IS NULL))
    )
    SELECT b.owner_id,u.username,u.display_name,a.book_id,b.title AS book_title,b.trashed_at_ms IS NOT NULL AS trashed,
        ch.id AS chapter_id,ch.title AS chapter_title,s.id AS section_id,s.title AS section_title,
        t.number AS revision_number,t.id=s.current_revision_id AS is_current_revision,
        a.id AS rendition_id,a.created_at_ms,a.duration_ms,a.model_display_name,
        a.voice_key,a.voice_display_name,
        (a.reference_voice_id IS NOT NULL OR a.reference_voice_name IS NOT NULL OR EXISTS(
            SELECT 1 FROM tts_private_voice_ids pv WHERE pv.provider_id=a.provider_id AND pv.remote_voice_id=a.voice_key
        )) AS private_voice,
        a.id IS s.selected_rendition_id AS selected,k.rank IS 1 AS effective,
        r.generation,r.latest_failure,r.previous_failure,r.updated_at_ms,r.attempts,r.stt_version,CASE WHEN length(CAST(r.last_error AS BLOB))<=160 THEN r.last_error END AS error,CASE WHEN length(CAST(r.audio_incomplete AS BLOB))<=1024 THEN r.audio_incomplete END AS diagnostic
    FROM page p JOIN audio_renditions a ON a.id=p.id JOIN rendition_alignments r ON r.rendition_id=a.id
    JOIN books b ON b.id=a.book_id JOIN users u ON u.id=b.owner_id
    JOIN sections s ON s.id=a.section_id JOIN chapters ch ON ch.id=s.chapter_id AND ch.book_id=b.id
    JOIN section_revisions t ON t.id=a.section_revision_id AND t.section_id=s.id
    LEFT JOIN ranked k ON k.id=a.id ORDER BY p.key")
        .bind(json!(ids).to_string()).fetch_all(c).await.map_err(internal)?;
    if rows.len() != ids.len() {
        return Err(ApiError::internal(RequestId));
    }
    Ok(rows.into_iter().map(project).collect())
}

// Legacy profiles can outlive both reference and provider mappings. Old
// notifications retain only the display name after the rendition is gone.
pub(super) fn voice_label<'a>(name: &'a str, key: Option<&str>, private: bool) -> &'a str {
    if private
        || crate::tts::adapters::voicestudio::is_clone_profile(Some(name), key.unwrap_or_default())
    {
        "参考声音"
    } else {
        name
    }
}

fn project(row: sqlx::sqlite::SqliteRow) -> Value {
    let mut item = diagnostic(&row, "unchecked");
    let latest = history(row.get("latest_failure"));
    if let Some(v) = latest.filter(|v| v["generation"] == item["generation"]) {
        item["media"] = v["media"].clone();
        item["previous"] = json!(history(row.get("previous_failure")));
    } else {
        item["previous"] = json!(history(row.get("latest_failure")));
    }
    for key in [
        "owner_id",
        "username",
        "display_name",
        "book_id",
        "book_title",
        "chapter_id",
        "chapter_title",
        "section_id",
        "section_title",
        "rendition_id",
        "model_display_name",
    ] {
        item[key] = json!(row.get::<&str, _>(key));
    }
    item["voice_display_name"] = json!(voice_label(
        row.get("voice_display_name"),
        row.get("voice_key"),
        row.get("private_voice"),
    ));
    for key in ["trashed", "is_current_revision", "selected", "effective"] {
        item[key] = json!(row.get::<bool, _>(key));
    }
    for key in [
        "revision_number",
        "created_at_ms",
        "duration_ms",
        "updated_at_ms",
        "attempts",
    ] {
        item[key] = json!(row.get::<i64, _>(key));
    }
    item
}
