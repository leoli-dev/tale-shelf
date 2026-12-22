use super::unavailable;
use crate::{
    files::Files,
    http::ApiError,
    library::{begin_preview, internal, missing, LibraryState},
    tts::{queue::cloning, worker::reference::content_hash},
};
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::{
    io::{self, Read, Seek},
    os::unix::fs::MetadataExt,
    sync::Arc,
};
use tokio::sync::SemaphorePermit;

#[derive(PartialEq)]
pub(super) struct Snapshot {
    pub audio: Media,
    pub reference: Option<Media>,
    chars: i64,
    map: String,
    owner: String,
    section: String,
    book: String,
    current: String,
    identity: Option<String>,
}
#[derive(PartialEq)]
pub(super) struct Media {
    path: String,
    bytes: i64,
    digest: String,
    duration: i64,
}

pub(super) async fn snapshot(
    s: &LibraryState,
    h: &HeaderMap,
    id: &str,
    revision: &str,
) -> Result<Snapshot, ApiError> {
    let (mut tx, owner) = begin_preview(s, h).await?;
    let a=sqlx::query("SELECT a.book_id,a.section_id,a.file_path,a.byte_size,a.media_sha256,a.duration_ms,
 s.current_revision_id,a.section_revision_id,r.char_count,a.synthesis_identity,
 CASE WHEN length(a.chunk_map_json)<=1048576 THEN a.chunk_map_json ELSE '[]' END AS map
 FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id AND r.section_id=a.section_id
 JOIN sections s ON s.id=a.section_id JOIN chapters c ON c.id=s.chapter_id
 JOIN books b ON b.id=c.book_id AND b.id=a.book_id
 WHERE a.id=? AND b.owner_id=? AND a.created_by=b.owner_id AND b.trashed_at_ms IS NULL")
 .bind(id).bind(&owner).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
    let book: String = a.get("book_id");
    let section: String = a.get("section_id");
    let path: String = a.get("file_path");
    if revision != a.get::<&str, _>("section_revision_id")
        || path != format!("audio/{book}/{section}/{id}.mp3")
        || !(1..=600000).contains(&a.get::<i64, _>("duration_ms"))
    {
        return Err(unavailable());
    }
    let audio = Media {
        path,
        bytes: a.get("byte_size"),
        duration: a.get("duration_ms"),
        digest: a
            .get::<Option<String>, _>("media_sha256")
            .ok_or_else(unavailable)?,
    };
    let reference = reference(&mut tx, id, &owner).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Snapshot {
        audio,
        reference,
        chars: a.get("char_count"),
        map: a.get("map"),
        owner,
        section,
        book,
        current: a.get("current_revision_id"),
        identity: a.get("synthesis_identity"),
    })
}

// Match the frozen dispatch identity, including remote registration. No
// lookup by display name and no registration or provider call on a miss.
async fn reference(
    c: &mut SqliteConnection,
    id: &str,
    owner: &str,
) -> Result<Option<Media>, ApiError> {
    let Some(r)=sqlx::query("SELECT a.provider_id,a.model_key,a.voice_key,a.preset_id,a.book_id,
 v.id,v.version AS reference_version,v.file_path,v.file_sha256,v.byte_size,v.duration_ms,v.language,v.transcript,
 b.content_hash,b.remote_voice_id,a.synthesis_identity->>'remote_hash' AS remote_hash,
 a.synthesis_identity->>'hash' AS expected,
 json_array(a.created_by,a.section_revision_id,a.provider_id,p.kind,m.id,a.model_key,a.voice_key,a.reference_voice_id,a.options_json,
 (SELECT t.id FROM tts_voices t WHERE t.provider_id=a.provider_id AND t.model_key IN ('',a.model_key)
 AND t.voice_key=a.voice_key AND t.present=1 ORDER BY t.model_key DESC LIMIT 1)) AS inputs
 FROM audio_renditions a JOIN reference_voices v ON v.id=a.reference_voice_id AND v.owner_id=a.created_by
 JOIN tts_providers p ON p.id=a.provider_id AND p.kind=a.provider_kind
 JOIN tts_models m ON m.provider_id=p.id AND m.model_key=a.model_key
 JOIN reference_voice_bindings b ON b.provider_id=p.id AND b.reference_voice_id=v.id
 WHERE a.id=? AND a.created_by=? AND p.version=(a.synthesis_identity->>'version')
 AND v.version=(a.synthesis_identity->>'reference_version') AND b.id=(a.synthesis_identity->>'binding')
 AND b.content_hash=(a.synthesis_identity->>'reference_hash') AND b.remote_voice_id<>''")
 .bind(id).bind(owner).fetch_optional(&mut *c).await.map_err(internal)? else{return Ok(None)};
    let voice: &str = r.get("id");
    let path: String = r.get("file_path");
    let digest: String = r.get("file_sha256");
    let hash = |s: &str| format!("{:x}", Sha256::digest(s));
    if path != format!("reference_voices/{owner}/{voice}.wav")
        || content_hash(&digest, r.get("language"), r.get("transcript"))
            != r.get::<&str, _>("content_hash")
        || Some(hash(r.get("remote_voice_id")))
            != r.try_get::<Option<String>, _>("remote_hash").ok().flatten()
        || Some(hash(r.get("inputs"))) != r.try_get::<Option<String>, _>("expected").ok().flatten()
        || cloning::check_grant(c, &r, owner, voice).await.is_err()
    {
        return Ok(None);
    }
    Ok(Some(Media {
        path,
        digest,
        bytes: r.get("byte_size"),
        duration: r.get("duration_ms"),
    }))
}

impl Snapshot {
    pub async fn recheck(
        &self,
        s: &LibraryState,
        h: &HeaderMap,
        id: &str,
        revision: &str,
    ) -> Result<(), ApiError> {
        if *self != snapshot(s, h, id, revision).await? {
            return Err(unavailable());
        }
        Ok(())
    }
    pub fn chunks(&self, files: &Files, samples: usize) -> Option<Vec<(usize, usize)>> {
        let file = files.media_input(&self.audio.path, MAX_BYTES).ok()?;
        if crate::audio::merge::offset(&file, samples as u64) != Some(crate::audio::merge::DELAY) {
            return None;
        }
        exact_ranges(&self.map, self.chars, samples)
    }
}
fn exact_ranges(raw: &str, chars: i64, samples: usize) -> Option<Vec<(usize, usize)>> {
    let chunks = crate::audio::timings::chunks(raw, chars)?;
    let entries: Vec<serde_json::Value> = serde_json::from_str(raw).ok()?;
    let delay = crate::audio::merge::DELAY;
    let mut start = delay;
    let mut ranges = vec![];
    for (c, e) in chunks.iter().zip(entries) {
        let end = e["end_sample"].as_u64()?;
        if e["start_sample"] != start
            || end < start
            || end > samples as u64
            || c.end_ms as u64 != if end == delay { 0 } else { end / 24 }
            || (end > start) != (c.end_ms > c.start_ms)
        {
            return None;
        }
        if end > start {
            ranges.push((c.start_ms as usize, c.end_ms as usize))
        }
        start = end;
    }
    (47..623)
        .contains(&(samples as u64).checked_sub(start)?)
        .then_some(ranges)
}

type Stamp = (u64, u64, u64, i64, i64);
fn stamp(file: &std::fs::File) -> io::Result<Stamp> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec()))
}
const MAX_BYTES: u64 = 32 * 1024 * 1024;
impl Media {
    pub fn verify(&self, files: &Files, expected: Stamp) -> Result<(), ApiError> {
        if files
            .media_input(&self.path, MAX_BYTES)
            .and_then(|file| stamp(&file))
            .ok()
            != Some(expected)
        {
            return Err(unavailable());
        }
        Ok(())
    }
    pub async fn decode(
        &self,
        files: &Files,
        format: &str,
        seconds: u64,
        slot: Arc<SemaphorePermit<'static>>,
    ) -> io::Result<(Vec<u8>, Stamp)> {
        let mut file = files.media_input(&self.path, MAX_BYTES)?;
        let before = stamp(&file)?;
        if before.2 as i64 != self.bytes {
            return Err(io::Error::other("source size"));
        }
        let (input, hash) = tokio::task::spawn_blocking(move || -> io::Result<_> {
            let _slot = slot;
            let mut h = Sha256::new();
            io::copy(&mut (&mut file).take(MAX_BYTES + 1), &mut h)?;
            file.rewind()?;
            Ok((file, format!("{:x}", h.finalize())))
        })
        .await??;
        if hash != self.digest || stamp(&input)? != before {
            return Err(io::Error::other("source changed"));
        }
        let mut pcm = Vec::new();
        let samples =
            crate::audio::merge::decode_bounded(input, &mut pcm, format, seconds * 48000).await?;
        if (samples as i64 / 24).abs_diff(self.duration) > 50 {
            return Err(io::Error::other("duration mismatch"));
        }
        Ok((pcm, before))
    }
}

#[cfg(test)]
#[test]
fn only_contiguous_sample_maps_with_encoder_padding() {
    let raw=serde_json::json!([
 {"start_char":0,"end_char":1,"start_ms":0,"end_ms":1000,"start_sample":1105,"end_sample":24000},
 {"start_char":1,"end_char":2,"start_ms":1000,"end_ms":2000,"start_sample":24000,"end_sample":48000}
 ]).to_string();
    assert_eq!(
        exact_ranges(&raw, 2, 48384).unwrap(),
        [(0, 1000), (1000, 2000)]
    );
    assert!(exact_ranges(&raw, 3, 48384).is_none());
    assert!(exact_ranges(&raw, 2, 49000).is_none());
    assert!(exact_ranges(&raw.replace("1105", "1106"), 2, 48384).is_none());
    assert!(exact_ranges("[]", 2, 48384).is_none());
}
