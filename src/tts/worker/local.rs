use super::*;
use crate::{
    audio::{
        merge::{decode_pcm, DELAY},
        timings,
    },
    files::Stage,
    tts::queue::quality::{invalid_snapshot, invalidate},
};
use sha2::{Digest, Sha256};
use std::{fs::File, os::unix::fs::FileExt};

fn quiet(file: &File, point: u64, radius: u64) -> bool {
    if point < radius || radius > 24000 {
        return false;
    }
    let mut buf = vec![0; 4 * radius as usize];
    file.read_exact_at(&mut buf, 2 * (point - radius)).is_ok()
        && buf
            .chunks_exact(2)
            .all(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() < 104)
}

pub(super) use crate::audio::merge::offset;

impl Worker {
    // Measure encoder+decoder latency through the same pipe path once per
    // worker process. An unfamiliar codec build can still publish originals.
    pub(super) async fn calibrated(&self) -> bool {
        static VERIFIED: tokio::sync::OnceCell<bool> = tokio::sync::OnceCell::const_new();
        *VERIFIED
            .get_or_init(|| async { self.probe_delay().await.unwrap_or(false) })
            .await
    }
    async fn probe_delay(&self) -> Result<bool> {
        use crate::audio::merge::{merge_parts, Cancellation, OperationBudget, Part};
        let (raw, f) = self.files.stage_file()?;
        f.set_len(48000)?;
        f.write_all_at(&24000i16.to_le_bytes(), 12000)?;
        let (encoded, out) = self.files.stage_file()?;
        merge_parts(
            vec![Part::Pcm(File::open(raw.path.as_path())?, 0, 24000)],
            tokio::fs::File::from_std(out),
            OperationBudget::from_plan(1, 100000, 100000)?,
            Cancellation::new(),
        )
        .await?;
        let (decoded, n) = self.pcm(&encoded).await?;
        let bytes = std::fs::read(&decoded.path)?;
        let peak = bytes
            .chunks_exact(2)
            .enumerate()
            .max_by_key(|(_, s)| i16::from_le_bytes([s[0], s[1]]).unsigned_abs())
            .map(|(i, _)| i as u64);
        Ok(peak == Some(6000 + DELAY) && offset(&File::open(&encoded.path)?, n) == Some(DELAY))
    }

    pub(super) async fn fail_source(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if self.boundary_in(&mut tx, id).await? {
            invalidate(
                &mut tx,
                id,
                ("QUALITY_CHANGED", "音频或接缝无法验证，已停止"),
            )
            .await?
        }
        tx.commit().await?;
        Ok(())
    }
    pub(super) async fn source_copy(&self, source: &str) -> Result<(Stage, String)> {
        let (path, size): (String, i64) =
            sqlx::query_as("SELECT file_path,byte_size FROM audio_renditions WHERE id=?")
                .bind(source)
                .fetch_one(&self.pool)
                .await?;
        let mut input = self.files.media_input(&path, u64::try_from(size)?)?;
        let (stage, mut out) = self.files.stage_file()?;
        let hash = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            use std::io::{Read, Write};
            let mut h = Sha256::new();
            let mut buf = [0; 65536];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                out.write_all(&buf[..n])?;
            }
            out.sync_all()?;
            Ok(format!("{:x}", h.finalize()))
        })
        .await??;
        Ok((stage, hash))
    }

    pub(super) async fn pcm(&self, stage: &Stage) -> Result<(Stage, u64)> {
        let (pcm, out) = self.files.stage_file()?;
        let n = decode_pcm(File::open(&stage.path)?, out).await?;
        Ok((pcm, n))
    }

    pub(super) async fn detect(&self, id: &str, source: &str) -> Result<()> {
        let (stage, digest) = self.source_copy(source).await?;
        // A human approval is local. Verify the immutable source under the
        // lease without decoding or consulting the current STT recipient.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !self.boundary_in(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(());
        }
        if sqlx::query_scalar::<_,bool>("SELECT state='approved' AND generation=0 AND digest=?1 AND source_digest=?1 AND listened_digest=?1 FROM tts_quality WHERE job_id=?2")
         .bind(&digest).bind(id).fetch_one(&mut *tx).await? {
            if let Some(reason)=invalid_snapshot(&mut tx,id).await?{invalidate(&mut tx,id,reason).await?}
            else {Self::finish_check(&mut tx,id).await?}
            tx.commit().await?;
            return Ok(())
        }
        tx.commit().await?;
        let (pcm, samples) = self.pcm(&stage).await?;
        let file = File::open(&pcm.path)?;
        let observed = offset(&File::open(&stage.path)?, samples);
        let delay = observed.unwrap_or(0);
        let trusted = observed.is_some() && (delay == 0 || self.calibrated().await);
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !self.boundary_in(&mut tx, id).await? {
            tx.commit().await?;
            return Ok(());
        }
        let a=sqlx::query("SELECT a.*,r.char_count FROM audio_renditions a JOIN section_revisions r ON r.id=a.section_revision_id WHERE a.id=?").bind(source).fetch_one(&mut *tx).await?;
        if a.get::<Option<&str>, _>("media_sha256")
            .is_some_and(|d| d != digest)
            || invalid_snapshot(&mut tx, id).await?.is_some()
        {
            invalidate(&mut tx, id, ("QUALITY_CHANGED", "原音频或修订已变化")).await?;
            tx.commit().await?;
            return Ok(());
        }
        sqlx::query("UPDATE audio_renditions SET media_sha256=? WHERE id=?")
            .bind(&digest)
            .bind(source)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE tts_quality SET source_digest=?,digest=? WHERE job_id=? AND generation=0",
        )
        .bind(&digest)
        .bind(&digest)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        let raw = a.get::<&str, _>("chunk_map_json");
        let map = timings::chunks(raw, a.get("char_count")).unwrap_or_default();
        let entries: Vec<Value> = serde_json::from_str(raw).unwrap_or_default();
        let exact = entries.first().is_some_and(|x| x["start_sample"] == delay);
        let mut start = delay;
        let mut valid = trusted && !map.is_empty() && entries.len() == map.len();
        if !exact
            && entries
                .iter()
                .any(|e| e.get("start_sample").is_some() || e.get("end_sample").is_some())
        {
            valid = false;
        }
        let mut ranges = vec![];
        // Legacy anchors are per-chunk floored milliseconds. Require silence
        // throughout the accumulated uncertainty on both sides of each cut.
        for (i, c) in map.iter().enumerate() {
            let end = if exact {
                valid &= entries[i]["start_sample"] == start;
                entries[i]["end_sample"].as_u64().unwrap_or(0)
            } else {
                delay + 24 * c.end_ms as u64
            };
            if exact {
                valid &= c.end_ms as u64 == if end == delay { 0 } else { end / 24 };
            }
            valid &= end >= start && end <= samples && (end > start) == (c.end_ms > c.start_ms);
            let safe = end > start
                && (exact
                    || ((i == 0 || quiet(&file, start, 480 + 24 * i as u64))
                        && (i + 1 == map.len() || quiet(&file, end, 504 + 24 * i as u64))));
            ranges.push((start, end, safe));
            start = end;
        }
        // MPEG-2 frames have 576 samples. Minimum encoder padding is
        // 576, of which the decoder consumes 529 (47..=622 remain).
        valid &=
            samples.saturating_sub(start) < 623 + if exact { 0 } else { map.len() as u64 * 24 };
        // The last historical millisecond anchor can precede the last
        // spoken sample. Keep the entire decoded tail (including padding)
        // when copying it. Do not turn zero-duration text into an audio cue.
        if valid && !exact {
            if let Some((_, end, _)) = ranges.iter_mut().rev().find(|(start, end, _)| end > start) {
                *end = samples;
            }
        }
        if !valid || !crate::tts::queue::local::repairable(&mut tx, id).await? {
            sqlx::query("UPDATE tts_quality SET provider_version=NULL WHERE job_id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        } else {
            let leaves: Vec<Value> = a
                .get::<Option<&str>, _>("synthesis_report")
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            for (i, (c, (start, end, safe))) in map.iter().zip(ranges).enumerate() {
                sqlx::query("INSERT OR IGNORE INTO tts_job_chunks(job_id,ordinal,start_char,end_char,status,duration_ms,source_start,source_end,repair_seed,repair_steps)
 VALUES(?,?,?,?,'done',?,?,?,?,?)")
 .bind(id).bind(i as i64).bind(c.start_char).bind(c.end_char).bind(c.end_ms-c.start_ms).bind(start as i64).bind(end as i64).bind(leaves.get(i).and_then(|v|v["seed"].as_i64())).bind(leaves.get(i).and_then(|v|v["num_step"].as_i64())).execute(&mut *tx).await?;
                sqlx::query(
                    "UPDATE tts_quality_segments SET safe_cut=? WHERE job_id=? AND start_char=?",
                )
                .bind(safe)
                .bind(id)
                .bind(c.start_char)
                .execute(&mut *tx)
                .await?;
            }
            sqlx::query("UPDATE tts_jobs SET chunks_total=?,chunks_done=? WHERE id=?")
                .bind(map.len() as i64)
                .bind(map.len() as i64)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let candidate = self.check_quality(id, &stage, samples / 24).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if self.boundary_in(&mut tx, id).await?
            && self
                .quality_passed(&mut tx, id, &stage, candidate.as_ref())
                .await?
        {
            Self::finish_check(&mut tx, id).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn finish_check(tx: &mut sqlx::SqliteConnection, id: &str) -> Result<()> {
        let now = crate::auth::now_ms();
        sqlx::query("UPDATE tts_jobs SET status='completed',lease_owner=NULL,lease_expires_at_ms=NULL,finished_at_ms=?,updated_at_ms=? WHERE id=?").bind(now).bind(now).bind(id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM tts_job_chunks WHERE job_id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        Ok(())
    }

    pub(super) async fn repair_pcm(&self, id: &str) -> Result<Option<Stage>> {
        let Some((source,digest))=sqlx::query_as::<_,(String,String)>("SELECT j.check_source,q.source_digest FROM tts_jobs j JOIN tts_quality q ON q.job_id=j.id WHERE j.id=? AND j.check_source IS NOT NULL AND q.generation>0").bind(id).fetch_optional(&self.pool).await? else{return Ok(None)};
        let (stage, actual) = self.source_copy(&source).await?;
        if digest != actual {
            return Err("source changed".into());
        }
        Ok(Some(self.pcm(&stage).await?.0))
    }
}

// Inspect the decoded candidate at each join neighbouring new audio. Reject
// discontinuities and clipping, independently of the whole-section ASR gate.
pub(super) fn seams(file: &File, points: &[u64]) -> bool {
    points.iter().all(|point| {
        let mut buf = [0; 960];
        if *point < 240 || file.read_exact_at(&mut buf, 2 * (point - 240)).is_err() {
            return false;
        }
        let mut last = 0i32;
        for (i, s) in buf.chunks_exact(2).enumerate() {
            let n = i16::from_le_bytes([s[0], s[1]]) as i32;
            if n.abs() >= 32760 || (i > 0 && (n - last).abs() > 8192) {
                return false;
            }
            last = n;
        }
        true
    })
}

#[test]
fn reject_uncertain_legacy_cut_and_check_both_joins() {
    let pcm = tempfile::tempfile().unwrap();
    pcm.set_len(16_000).unwrap();
    let joins = [1_600, 6_000];
    assert!(seams(&pcm, &joins));
    assert!(quiet(&pcm, joins[0], 700));
    // A point may be quiet while an earlier rounded boundary crosses speech.
    pcm.write_all_at(&1000i16.to_le_bytes(), 2 * (joins[0] - 600))
        .unwrap();
    assert!(!quiet(&pcm, joins[0], 700));
    assert!(quiet(&pcm, joins[0], 480));
    for join in joins {
        pcm.write_all_at(&12000i16.to_le_bytes(), join * 2).unwrap();
        assert!(!seams(&pcm, &joins));
        pcm.write_all_at(&0i16.to_le_bytes(), join * 2).unwrap();
    }
}

#[tokio::test]
async fn gapless_header_preserves_leading_signal_and_unknown_stream_has_no_cut() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("probe.mp3");
    let status = tokio::process::Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=500:sample_rate=24000:duration=1",
            "-ac",
            "1",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "64k",
        ])
        .arg(&path)
        .status()
        .await
        .unwrap();
    assert!(status.success());
    let raw = tempfile::tempfile().unwrap();
    let n = decode_pcm(File::open(&path).unwrap(), raw.try_clone().unwrap())
        .await
        .unwrap();
    assert_eq!(offset(&File::open(&path).unwrap(), n), Some(0));
    assert!(!quiet(&raw, 400, 400));
    assert_eq!(offset(&File::open(&path).unwrap(), n + 1), None);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all_at(b"???", 0)
        .unwrap();
    assert_eq!(offset(&File::open(&path).unwrap(), n), None);
}
