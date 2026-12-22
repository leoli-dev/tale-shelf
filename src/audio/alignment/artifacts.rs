//! 支持中断恢复的三文件发布。修改操作需同时持有 SQLite 写锁和媒体锁。读取前须完成恢复，
//! 或找到与当前结果完全匹配的 SQLite 完成标记。
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
const LIMIT: u64 = 64 * 1024 * 1024;
const TXN: &str = ".alignment-txn";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    phase: String,
    old: [Option<String>; 3],
    new: [String; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<(String, i64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_generation: Option<(String, i64)>,
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn directory(path: &str) -> String {
    format!("{path}{TXN}")
}
pub(super) fn pending(files: &Files, path: &str) -> bool {
    files
        .resolve(&directory(path))
        .map_or(true, |p| pending_metadata(p.symlink_metadata()))
}
fn pending_metadata(metadata: std::io::Result<std::fs::Metadata>) -> bool {
    !matches!(metadata, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}
fn checked_directory(files: &Files, path: &str) -> Result<Option<std::path::PathBuf>> {
    let dir = files.resolve(&directory(path))?;
    match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) if !m.is_dir() => return Err("invalid artifact transaction".into()),
        _ => {}
    }
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if !entry.file_type()?.is_file()
            || ![
                "old0",
                "old1",
                "old2",
                "new0",
                "new1",
                "new2",
                "journal.json",
            ]
            .iter()
            .any(|n| name == *n)
        {
            return Err("unknown artifact transaction entry".into());
        }
    }
    Ok(Some(dir))
}
pub fn discard(files: &Files, path: &str) -> Result<()> {
    if let Some(dir) = checked_directory(files, path)? {
        std::fs::remove_dir_all(&dir)?;
        std::fs::File::open(dir.parent().ok_or("missing artifact parent")?)?.sync_all()?;
    }
    Ok(())
}
// Deletion can overlap a reader's older SQLite snapshot. Keep the transaction
// fence until no sidecar triple can be read, and persist removals before unlink.
pub fn delete_with_sync(
    files: &Files,
    path: &str,
    sync: impl Fn(&std::path::Path) -> std::io::Result<()>,
) -> Result<()> {
    for suffix in SUFFIXES {
        match std::fs::remove_file(files.resolve(&format!("{path}{suffix}"))?) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let audio = files.resolve(path)?;
    let parent = audio.parent().ok_or("missing artifact parent")?;
    match sync(parent) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    discard(files, path)
}
fn journal(files: &Files, path: &str, j: &Journal) -> Result<()> {
    files.write_atomic(
        &format!("{}/journal.json", directory(path)),
        &serde_json::to_vec(j)?,
    )?;
    Ok(())
}
// A committed journal remains durable until SQLite completion. A retry may
// adopt only the exact rendition/generation and byte images it published.
pub fn published(files: &Files, path: &str, text: &str, claim: &Claim) -> Result<bool> {
    if checked_directory(files, path)?.is_none() {
        return Ok(false);
    }
    let raw = match read_file(files, &format!("{}/journal.json", directory(path)), 4096) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let j: Journal = serde_json::from_slice(&raw)?;
    if j.phase != "committed"
        || j.generation.as_ref() != Some(&(claim.id.clone(), claim.generation))
    {
        return Ok(false);
    }
    let bytes = [
        read_file(files, &format!("{path}{}", SUFFIXES[0]), LIMIT)?,
        read_file(files, &format!("{path}{}", SUFFIXES[1]), LIMIT)?,
        read_file(files, &format!("{path}{}", SUFFIXES[2]), LIMIT)?,
    ];
    for (i, bytes) in bytes.iter().enumerate() {
        if hash(bytes) != j.new[i] {
            return Err("damaged committed artifact transaction".into());
        }
    }
    Ok(validate_bytes(text, &bytes)?.granularity == Granularity::Word)
}
// A previous write may have returned after rename but before directory sync.
// Under the same writer/media guards as `published`, make that verified marker
// durable again before SQLite acknowledges it. Reader paths never call this.
pub fn sync_published(files: &Files, path: &str) -> Result<()> {
    let marker = format!("{}/journal.json", directory(path));
    let bytes = read_file(files, &marker, 4096)?;
    files.write_atomic(&marker, &bytes)?;
    Ok(())
}
pub fn recover(files: &Files, path: &str) -> Result<()> {
    recover_after(files, path, None)
}
pub fn recover_after(files: &Files, path: &str, acknowledged: Option<(&str, i64)>) -> Result<()> {
    recover_after_with(files, path, acknowledged, |j| journal(files, path, j))
}
fn recover_after_with(
    files: &Files,
    path: &str,
    acknowledged: Option<(&str, i64)>,
    mut persist: impl FnMut(&Journal) -> Result<()>,
) -> Result<()> {
    if checked_directory(files, path)?.is_none() {
        return Ok(());
    }
    let raw = match read_file(files, &format!("{}/journal.json", directory(path)), 4096) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return discard(files, path),
        Err(e) => return Err(e.into()),
    };
    let mut j: Journal = serde_json::from_slice(&raw)?;
    match j.phase.as_str() {
        "prepared" => {
            if j.generation
                .as_ref()
                .is_some_and(|(id, generation)| Some((id.as_str(), *generation)) == acknowledged)
            {
                return Err("acknowledged publication has unexpected rollback intent".into());
            }
            verify_rollback_identity(&j, acknowledged)?;
            // Readable does not imply durable: an earlier marker rename may
            // have returned a directory-sync error. Re-persist intent before
            // touching any destination, including on a retry of rollback.
            persist(&j)?;
            // Read and verify every rescue copy before restoring the first target.
            let mut old = Vec::new();
            for (i, expected) in j.old.iter().enumerate() {
                old.push(if let Some(expected) = expected {
                    let bytes = read_file(files, &format!("{}/old{i}", directory(path)), LIMIT)?;
                    if hash(&bytes) != *expected {
                        return Err("damaged artifact rescue copy".into());
                    }
                    Some(bytes)
                } else {
                    None
                });
            }
            for (i, bytes) in old.iter().enumerate() {
                let target = format!("{path}{}", SUFFIXES[i]);
                if let Some(bytes) = bytes {
                    files.write_atomic(&target, bytes)?;
                } else {
                    match std::fs::remove_file(files.resolve(&target)?) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            std::fs::File::open(
                files
                    .resolve(path)?
                    .parent()
                    .ok_or("missing artifact parent")?,
            )?
            .sync_all()?;
            j.phase = "rolled_back".into();
            persist(&j)?;
        }
        "committed" => {
            for (i, expected) in j.new.iter().enumerate() {
                if hash(&read_file(files, &format!("{path}{}", SUFFIXES[i]), LIMIT)?) != *expected {
                    return Err("damaged committed artifact transaction".into());
                }
            }
            if j.generation
                .as_ref()
                .is_some_and(|(id, generation)| Some((id.as_str(), *generation)) != acknowledged)
            {
                verify_rollback_identity(&j, acknowledged)?;
                // A committed file marker alone does not acknowledge SQLite
                // completion. Before restoring any old destination, durably
                // record the rollback intent so interruption can resume it.
                j.phase = "prepared".into();
                persist(&j)?;
                return recover_after_with(files, path, acknowledged, persist);
            }
        }
        "rolled_back" => {
            verify_rollback_identity(&j, acknowledged)?;
            verify_old_destinations(files, path, &j)?;
        }
        _ => return Err("unknown artifact transaction phase".into()),
    }
    discard(files, path)
}
fn verify_old_destinations(files: &Files, path: &str, j: &Journal) -> Result<()> {
    for (i, expected) in j.old.iter().enumerate() {
        let target = format!("{path}{}", SUFFIXES[i]);
        if let Some(expected) = expected {
            if hash(&read_file(files, &target, LIMIT)?) != *expected {
                return Err("damaged restored artifact transaction".into());
            }
        } else {
            match files.resolve(&target)?.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err("unexpected restored artifact destination".into()),
            }
        }
    }
    Ok(())
}
fn verify_rollback_identity(j: &Journal, acknowledged: Option<(&str, i64)>) -> Result<()> {
    if acknowledged.is_some()
        && j.generation.is_some()
        && j.previous_generation
            .as_ref()
            .map(|(id, generation)| (id.as_str(), *generation))
            != acknowledged
    {
        return Err("restored publication acknowledgement mismatch".into());
    }
    Ok(())
}
// A durable rollback marker is safe to finish even if no completed word
// publication preceded it. Never apply this cleanup to an unacknowledged commit.
#[cfg(test)]
pub fn cleanup_rollback(files: &Files, path: &str) -> Result<bool> {
    cleanup_rollback_after(files, path, None)
}
pub fn cleanup_rollback_after(
    files: &Files,
    path: &str,
    acknowledged: Option<(&str, i64)>,
) -> Result<bool> {
    if checked_directory(files, path)?.is_none() {
        return Ok(false);
    }
    let raw = match read_file(files, &format!("{}/journal.json", directory(path)), 4096) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let j: Journal = serde_json::from_slice(&raw)?;
    if j.phase == "prepared" {
        // Maintenance holds the SQLite writer: no active publisher can still
        // be between these file operations. Finish only a verified rollback.
        recover_after(files, path, acknowledged)?;
        return Ok(true);
    }
    if j.phase != "rolled_back" {
        return Ok(false);
    }
    verify_rollback_identity(&j, acknowledged)?;
    verify_old_destinations(files, path, &j)?;
    discard(files, path)?;
    Ok(true)
}
pub fn cleanup_completed(files: &Files, path: &str, text: &str, claim: &Claim) -> Result<()> {
    if cleanup_rollback_after(files, path, Some((&claim.id, claim.generation)))? {
        return Ok(());
    }
    load_completed(files, path, text, claim)?;
    discard(files, path)
}
// Before the first marker no destination has changed. Untagged commits are
// legacy seed/repair writes, never a new recognition generation. Validate the
// bound triple (and committed hashes when present) before clearing either form.
pub fn cleanup_staging(files: &Files, path: &str, text: &str) -> Result<Option<Granularity>> {
    if checked_directory(files, path)?.is_none() {
        return Ok(None);
    }
    let marker = match read_file(files, &format!("{}/journal.json", directory(path)), 4096) {
        Ok(raw) => Some(serde_json::from_slice::<Journal>(&raw)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if marker
        .as_ref()
        .is_some_and(|j| j.phase != "committed" || j.generation.is_some())
    {
        return Ok(None);
    }
    let (bytes, handles) = read_images(files, path)?;
    let timings = validate_bytes(text, &bytes)?;
    if marker.as_ref().is_some_and(|j| {
        bytes
            .iter()
            .enumerate()
            .any(|(i, bytes)| hash(bytes) != j.new[i])
    }) {
        return Err("damaged legacy committed artifact transaction".into());
    }
    verify_images(files, path, &bytes, &handles)?;
    discard(files, path)?;
    Ok(Some(timings.granularity))
}
pub fn cleanup_failed(
    files: &Files,
    path: &str,
    text: &str,
    claim: &Claim,
    acknowledged: Option<i64>,
) -> Result<Option<Granularity>> {
    if checked_directory(files, path)?.is_none() {
        return Ok(None);
    }
    let raw = match read_file(files, &format!("{}/journal.json", directory(path)), 4096) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let j: Journal = serde_json::from_slice(&raw)?;
    let Some((id, published)) = &j.generation else {
        return Ok(None);
    };
    if j.phase != "committed"
        || id != &claim.id
        || *published < 1
        || *published > claim.generation
        || acknowledged.is_some_and(|generation| *published <= generation)
    {
        return Ok(None);
    }
    if j.previous_generation
        .as_ref()
        .map(|(id, generation)| (id.as_str(), *generation))
        != acknowledged.map(|generation| (claim.id.as_str(), generation))
    {
        return Err("failed publication prior acknowledgement mismatch".into());
    }
    // This caller has established terminal failure under the SQLite writer.
    // Running/queued work retains its new images for same-generation adoption.
    // A lower, still-unacknowledged identity is also terminal: force can only
    // advance an inactive job, and completion would advance the acknowledgement.
    let mut old: [Vec<u8>; 3] = std::array::from_fn(|_| Vec::new());
    for (i, bytes) in old.iter_mut().enumerate() {
        let expected = j.old[i]
            .as_ref()
            .ok_or("failed publication has no prior triple")?;
        *bytes = read_file(files, &format!("{}/old{i}", directory(path)), LIMIT)?;
        if hash(bytes) != *expected {
            return Err("damaged artifact rescue copy".into());
        }
    }
    let timings = validate_bytes(text, &old)?;
    if acknowledged.is_some() && timings.granularity != Granularity::Word {
        return Err("acknowledged prior publication is not word aligned".into());
    }
    recover_after(
        files,
        path,
        acknowledged.map(|generation| (claim.id.as_str(), generation)),
    )?;
    Ok(Some(timings.granularity))
}
#[cfg(test)]
fn prepare(files: &Files, path: &str, bytes: &[Vec<u8>; 3]) -> Result<Journal> {
    prepare_after(files, path, bytes, None, None)
}
fn prepare_after(
    files: &Files,
    path: &str,
    bytes: &[Vec<u8>; 3],
    generation: Option<(String, i64)>,
    previous_generation: Option<(String, i64)>,
) -> Result<Journal> {
    recover(files, path)?;
    // Preflight all destinations before touching any of them (including VTT).
    let mut old: Vec<Option<Vec<u8>>> = Vec::new();
    for suffix in SUFFIXES {
        let target = format!("{path}{suffix}");
        match files.resolve(&target)?.symlink_metadata() {
            Ok(m) if m.is_file() => old.push(Some(read_file(files, &target, LIMIT)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => old.push(None),
            _ => return Err("artifact destination is not a regular file".into()),
        }
    }
    let j = Journal {
        phase: "prepared".into(),
        old: std::array::from_fn(|i| old[i].as_ref().map(|b| hash(b))),
        new: std::array::from_fn(|i| hash(&bytes[i])),
        generation,
        previous_generation,
    };
    for i in 0..3 {
        files.write_atomic(&format!("{}/new{i}", directory(path)), &bytes[i])?;
        if let Some(old) = &old[i] {
            files.write_atomic(&format!("{}/old{i}", directory(path)), old)?;
        }
    }
    journal(files, path, &j)?;
    Ok(j)
}
pub fn write(files: &Files, path: &str, text: &str, timings: &AudioTimings) -> Result<()> {
    write_inner(files, path, text, timings, None, None)
}
#[cfg(test)]
pub fn write_generation(
    files: &Files,
    path: &str,
    text: &str,
    timings: &AudioTimings,
    claim: &Claim,
) -> Result<()> {
    write_generation_after(files, path, text, timings, claim, None)
}
pub fn write_generation_after(
    files: &Files,
    path: &str,
    text: &str,
    timings: &AudioTimings,
    claim: &Claim,
    previous: Option<i64>,
) -> Result<()> {
    write_inner(
        files,
        path,
        text,
        timings,
        Some((claim.id.clone(), claim.generation)),
        previous.map(|generation| (claim.id.clone(), generation)),
    )
}
fn write_inner(
    files: &Files,
    path: &str,
    text: &str,
    timings: &AudioTimings,
    generation: Option<(String, i64)>,
    previous_generation: Option<(String, i64)>,
) -> Result<()> {
    write_inner_with(
        files,
        path,
        text,
        timings,
        generation,
        previous_generation,
        |j| journal(files, path, j),
    )
}
fn write_inner_with(
    files: &Files,
    path: &str,
    text: &str,
    timings: &AudioTimings,
    generation: Option<(String, i64)>,
    previous_generation: Option<(String, i64)>,
    publish_marker: impl FnOnce(&Journal) -> Result<()>,
) -> Result<()> {
    valid_timings(text, timings)?;
    let bytes = render(text, timings)?;
    let mut j = prepare_after(files, path, &bytes, generation, previous_generation)?;
    let result = (|| -> Result<()> {
        // JSON is last, but the journal protects readers throughout all renames.
        for i in [1, 2, 0] {
            files.write_atomic(&format!("{path}{}", SUFFIXES[i]), &bytes[i])?;
        }
        j.phase = "committed".into();
        publish_marker(&j)?;
        if j.generation.is_none() {
            discard(files, path)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = recover_after(
            files,
            path,
            j.previous_generation
                .as_ref()
                .map(|(id, generation)| (id.as_str(), *generation)),
        );
    }
    result
}
#[cfg(test)]
pub fn write_generation_with_marker_sync(
    files: &Files,
    path: &str,
    text: &str,
    timings: &AudioTimings,
    publication: (&Claim, Option<i64>),
    sync: impl FnMut(&std::path::Path) -> std::io::Result<()>,
) -> Result<()> {
    let (claim, previous) = publication;
    write_inner_with(
        files,
        path,
        text,
        timings,
        Some((claim.id.clone(), claim.generation)),
        previous.map(|generation| (claim.id.clone(), generation)),
        |j| {
            files.write_atomic_with_sync(
                &format!("{}/journal.json", directory(path)),
                &serde_json::to_vec(j)?,
                sync,
            )?;
            Ok(())
        },
    )
}
fn render(text: &str, timings: &AudioTimings) -> Result<[Vec<u8>; 3]> {
    Ok([
        serde_json::to_vec(timings)?,
        subtitle::export(timings, text, subtitle::Format::Srt)
            .unwrap_or_default()
            .into_bytes(),
        subtitle::export(timings, text, subtitle::Format::Vtt)
            .unwrap_or_else(|| "WEBVTT\n\n".into())
            .into_bytes(),
    ])
}
pub fn validate_bytes(text: &str, bytes: &[Vec<u8>; 3]) -> Result<AudioTimings> {
    let timings: AudioTimings = serde_json::from_slice(&bytes[0])?;
    valid_timings(text, &timings)?;
    let expected = render(text, &timings)?;
    if bytes[1] != expected[1] || bytes[2] != expected[2] {
        return Err("inconsistent subtitle generation".into());
    }
    Ok(timings)
}
pub fn valid_timings(text: &str, timings: &AudioTimings) -> Result<()> {
    if timings.version != 1 {
        return Err("unsupported artifact version".into());
    }
    let length = text.encode_utf16().count() as i64;
    for spans in [
        &timings.chunks,
        timings.words.as_ref().unwrap_or(&timings.chunks),
    ] {
        let mut floor = 0.;
        let mut position = 0;
        for span in spans {
            if span.range.len() != 2
                || span.lower() < position
                || span.upper() <= span.lower()
                || span.upper() > length
                || !span.start.is_finite()
                || !span.end.is_finite()
                || span.start < floor
                || span.end < span.start
            {
                return Err("invalid artifact span".into());
            }
            floor = span.start;
            position = span.lower();
        }
    }
    if timings.granularity == Granularity::Word
        && timings.words.as_ref().is_none_or(|w| w.is_empty())
    {
        return Err("missing word spans".into());
    }
    Ok(())
}
fn read_images(files: &Files, path: &str) -> Result<([Vec<u8>; 3], [std::fs::File; 3])> {
    let (json, json_file) = read_file_handle(files, &format!("{path}{}", SUFFIXES[0]), LIMIT)?;
    let (srt, srt_file) = read_file_handle(files, &format!("{path}{}", SUFFIXES[1]), LIMIT)?;
    let (vtt, vtt_file) = read_file_handle(files, &format!("{path}{}", SUFFIXES[2]), LIMIT)?;
    Ok(([json, srt, vtt], [json_file, srt_file, vtt_file]))
}
fn verify_images(
    files: &Files,
    path: &str,
    bytes: &[Vec<u8>; 3],
    handles: &[std::fs::File; 3],
) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    for (i, suffix) in SUFFIXES.iter().enumerate() {
        let current = files
            .resolve(&format!("{path}{suffix}"))?
            .symlink_metadata()?;
        let opened = handles[i].metadata()?;
        if !current.is_file()
            || current.len() != bytes[i].len() as u64
            || current.ino() != opened.ino()
            || current.dev() != opened.dev()
        {
            return Err("artifact generation changed during read".into());
        }
    }
    Ok(())
}
pub fn load(files: &Files, path: &str, text: &str) -> Result<(AudioTimings, [Vec<u8>; 3])> {
    load_with(files, path, text, || {}, || {})
}
fn load_with(
    files: &Files,
    path: &str,
    text: &str,
    before_read: impl FnOnce(),
    after_read: impl FnOnce(),
) -> Result<(AudioTimings, [Vec<u8>; 3])> {
    if pending(files, path) {
        return Err("artifact transaction pending recovery".into());
    }
    before_read();
    let (bytes, handles) = read_images(files, path)?;
    let timings = validate_bytes(text, &bytes)?;
    after_read();
    if pending(files, path) {
        return Err("artifact transaction pending recovery".into());
    }
    // An older SQLite reader can span both creation and deletion of a fence.
    // Keep descriptors open so inode reuse cannot mask deletion or rollback.
    // Revalidate identity after the final absence check, without rereading bytes.
    verify_images(files, path, &bytes, &handles)?;
    Ok((timings, bytes))
}

// SQLite has already acknowledged this publication, even if a later force job
// has advanced its own identity. Cleanup failure must
// not hide its bytes. A missing journal is safe only here: preparation writes
// the journal before changing destinations, and cleanup can unlink it first.
pub fn load_completed(
    files: &Files,
    path: &str,
    text: &str,
    claim: &Claim,
) -> Result<(AudioTimings, [Vec<u8>; 3])> {
    load_completed_with(files, path, text, claim, || {})
}
fn load_completed_with(
    files: &Files,
    path: &str,
    text: &str,
    claim: &Claim,
    after_read: impl FnOnce(),
) -> Result<(AudioTimings, [Vec<u8>; 3])> {
    if !pending(files, path) {
        return load(files, path, text);
    }
    let marker = || -> Result<Option<Vec<u8>>> {
        // A normal cleanup can remove an entry or the directory while it is
        // being enumerated. Reclassify that disappearance once, never a changed
        // or malformed marker. Other filesystem errors remain unavailable.
        if let Err(e) = checked_directory(files, path) {
            if e.downcast_ref::<std::io::Error>()
                .is_none_or(|e| e.kind() != std::io::ErrorKind::NotFound)
            {
                return Err(e);
            }
            checked_directory(files, path)?;
        }
        match read_file(files, &format!("{}/journal.json", directory(path)), 4096) {
            Ok(raw) => Ok(Some(raw)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let before = marker()?;
    let (bytes, handles) = read_images(files, path)?;
    let timings = validate_bytes(text, &bytes)?;
    if timings.granularity != Granularity::Word {
        return Err("completed publication is not word aligned".into());
    }
    if let Some(raw) = &before {
        let j: Journal = serde_json::from_slice(raw)?;
        let identity = (claim.id.clone(), claim.generation);
        let committed = j.phase == "committed"
            && j.generation.as_ref() == Some(&identity)
            && bytes.iter().enumerate().all(|(i, b)| hash(b) == j.new[i]);
        let restored = matches!(j.phase.as_str(), "prepared" | "rolled_back")
            && j.previous_generation.as_ref() == Some(&identity)
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| j.old[i].as_ref().is_some_and(|h| hash(b) == *h));
        if !committed && !restored {
            return Err("completed publication marker mismatch".into());
        }
    }
    after_read();
    let after = marker()?;
    if before != after {
        // These owned bytes already matched the exact acknowledged hashes.
        // Cleanup may remove that marker, but cannot authorize a replacement.
        // Recheck disappearance once to avoid a transient 404 during unlink.
        if before.is_none() || after.is_some() || marker()?.is_some() {
            return Err("artifact transaction changed".into());
        }
    }
    verify_images(files, path, &bytes, &handles)?;
    Ok((timings, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chunk() -> AudioTimings {
        AudioTimings::new(Granularity::Chunk, vec![Span::new(0, 4, 0., 4.)], None)
    }
    fn word() -> AudioTimings {
        AudioTimings::new(
            Granularity::Word,
            chunk().chunks,
            Some(
                (0..4)
                    .map(|i| Span::new(i, i + 1, i as f64, (i + 1) as f64))
                    .collect(),
            ),
        )
    }
    // Evenly spread word times from a 6844 s publication. Each start sits one
    // ULP below a half millisecond, so an inexact JSON float parse rounds the
    // re-rendered cue the other way and rejects the committed subtitles.
    #[test]
    fn completed_publication_survives_json_float_round_trip_at_half_milliseconds() {
        let starts: [f64; 12] = [
            1974.3074999999997,
            1974.3209999999997,
            1974.3344999999997,
            1974.3479999999997,
            1974.3614999999998,
            1974.3749999999998,
            1974.3884999999998,
            1974.4019999999998,
            1974.4154999999998,
            1974.4289999999999,
            1974.4424999999999,
            1974.456,
        ];
        let text = "靠近发射两枚导弹的位置看";
        let words: Vec<Span> = starts
            .windows(2)
            .enumerate()
            .map(|(i, w)| Span::new(i as i64, i as i64 + 1, w[0], w[1]))
            .collect();
        let end = words.len() as i64;
        let timings = AudioTimings::new(
            Granularity::Word,
            vec![Span::new(0, end, starts[0], starts[starts.len() - 1])],
            Some(words),
        );
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let claim = Claim {
            id: "rendition".into(),
            generation: 3,
            owner: String::new(),
        };
        write_generation_after(&files, path, text, &timings, &claim, None).unwrap();
        assert!(pending(&files, path));
        assert_eq!(
            load_completed(&files, path, text, &claim).unwrap().0,
            timings
        );
        cleanup_completed(&files, path, text, &claim).unwrap();
        assert!(!pending(&files, path));
        assert_eq!(load(&files, path, text).unwrap().0, timings);
        for value in starts {
            let parsed: f64 = serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_eq!(parsed.to_bits(), value.to_bits(), "{value}");
        }
    }
    #[test]
    fn directory_vtt_failure_never_replaces_srt_and_interrupted_generation_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        write(&files, path, "合成正文", &chunk()).unwrap();
        let old = load(&files, path, "合成正文").unwrap().1;
        std::fs::remove_file(files.resolve("audio/test.mp3.vtt").unwrap()).unwrap();
        std::fs::create_dir(files.resolve("audio/test.mp3.vtt").unwrap()).unwrap();
        assert!(write(&files, path, "合成正文", &word()).is_err());
        assert_eq!(
            read_file(&files, "audio/test.mp3.srt", LIMIT).unwrap(),
            old[1]
        );
        assert_eq!(
            read_file(&files, "audio/test.mp3.timings.json", LIMIT).unwrap(),
            old[0]
        );
        std::fs::remove_dir(files.resolve("audio/test.mp3.vtt").unwrap()).unwrap();
        files.write_atomic("audio/test.mp3.vtt", &old[2]).unwrap();
        let new = render("合成正文", &word()).unwrap();
        prepare(&files, path, &new).unwrap();
        files.write_atomic("audio/test.mp3.srt", &new[1]).unwrap(); // simulated kill after first rename
        assert!(load(&files, path, "合成正文").is_err());
        recover(&files, path).unwrap();
        assert_eq!(load(&files, path, "合成正文").unwrap().1, old);
        write(&files, path, "合成正文", &word()).unwrap();
        assert_eq!(load(&files, path, "合成正文").unwrap().0, word());
    }
    #[test]
    fn failed_cleanup_keeps_future_ambiguous_and_damaged_publications_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let prior = Claim {
            id: "rendition".into(),
            generation: 1,
            owner: String::new(),
        };
        let next = Claim {
            generation: 2,
            ..prior.clone()
        };
        write(&files, path, "合成正文", &word()).unwrap();
        let mut changed = word();
        changed.words.as_mut().unwrap()[0].start = 0.1;
        write_generation_after(&files, path, "合成正文", &changed, &next, Some(1)).unwrap();
        assert!(
            cleanup_failed(&files, path, "合成正文", &prior, Some(1))
                .unwrap()
                .is_none(),
            "future marker is not the failed job"
        );
        assert!(
            cleanup_failed(&files, path, "合成正文", &next, None).is_err(),
            "prior acknowledgement must match exactly"
        );
        files
            .write_atomic(&format!("{}/old0", directory(path)), b"damaged")
            .unwrap();
        assert!(cleanup_failed(&files, path, "合成正文", &next, Some(1)).is_err());
        assert!(pending(&files, path));
        assert!(published(&files, path, "合成正文", &next).unwrap());
    }
    #[test]
    fn read_crossing_publication_and_cleanup_never_returns_unacknowledged_buffers() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        write(&files, path, "合成正文", &word()).unwrap();
        let next = Claim {
            id: "rendition".into(),
            generation: 2,
            owner: String::new(),
        };
        let mut changed = word();
        changed.words.as_mut().unwrap()[0].start = 0.1;
        let old = render("合成正文", &word()).unwrap();
        let new = render("合成正文", &changed).unwrap();
        for i in 0..3 {
            assert_eq!(old[i].len(), new[i].len());
        }
        for rollback in [true, false] {
            write(&files, path, "合成正文", &word()).unwrap();
            assert!(load_with(
                &files,
                path,
                "合成正文",
                || {
                    write_generation_after(&files, path, "合成正文", &changed, &next, Some(1))
                        .unwrap();
                },
                || {
                    if rollback {
                        recover_after(&files, path, Some((&next.id, 1))).unwrap();
                    } else {
                        delete_with_sync(&files, path, |parent| {
                            std::fs::File::open(parent)?.sync_all()
                        })
                        .unwrap();
                    }
                }
            )
            .is_err());
            assert!(!pending(&files, path));
        }
    }
    #[test]
    fn transaction_metadata_errors_are_pending_and_only_not_found_is_absent() {
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::Other,
            std::io::ErrorKind::NotADirectory,
        ] {
            assert!(pending_metadata(Err(std::io::Error::from(kind))));
        }
        assert!(!pending_metadata(Err(std::io::Error::from(
            std::io::ErrorKind::NotFound
        ))));
        let dir = tempfile::tempdir().unwrap();
        assert!(pending_metadata(dir.path().metadata()));
    }
    #[test]
    fn prepared_intent_is_identified_and_resynced_before_every_restore_attempt() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let prior = Claim {
            id: "rendition".into(),
            generation: 1,
            owner: String::new(),
        };
        let next = Claim {
            generation: 2,
            ..prior.clone()
        };
        write(&files, path, "合成正文", &word()).unwrap();
        let old = load(&files, path, "合成正文").unwrap().1;
        let mut changed = word();
        changed.words.as_mut().unwrap()[0].start = 0.01;
        let new = render("合成正文", &changed).unwrap();
        prepare_after(
            &files,
            path,
            &new,
            Some((next.id.clone(), 2)),
            Some((prior.id.clone(), 1)),
        )
        .unwrap();
        let marker = format!("{}/journal.json", directory(path));
        let raw = read_file(&files, &marker, 4096).unwrap();
        let first: Journal = serde_json::from_slice(&raw).unwrap();
        assert_eq!(first.phase, "prepared");
        assert_eq!(first.generation, Some((next.id.clone(), 2)));
        assert_eq!(first.previous_generation, Some((prior.id.clone(), 1)));
        let txn = files.resolve(&directory(path)).unwrap();
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o500)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(cleanup_rollback_after(&files, path, Some((&prior.id, 1))).is_err());
            assert_eq!(
                load_completed(&files, path, "合成正文", &prior).unwrap().1,
                old
            );
        }
        std::fs::set_permissions(&txn, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(cleanup_rollback_after(&files, path, Some((&prior.id, 1))).unwrap());
        write_generation_after(&files, path, "合成正文", &changed, &next, Some(1)).unwrap();
        for _ in 0..2 {
            let mut observed = false;
            assert!(recover_after_with(&files, path, Some((&prior.id, 1)), |j| {
                assert_eq!(j.phase, "prepared");
                files.write_atomic_with_sync(&marker, &serde_json::to_vec(j)?, |_| {
                    observed = true;
                    Err(std::io::Error::other(
                        "injected prepared directory sync failure",
                    ))
                })?;
                Ok(())
            })
            .is_err());
            assert!(observed);
            for (i, bytes) in new.iter().enumerate() {
                assert_eq!(
                    read_file(&files, &format!("{path}{}", SUFFIXES[i]), LIMIT).unwrap(),
                    *bytes,
                    "no restoration before durable intent"
                );
            }
        }
        recover_after(&files, path, Some((&prior.id, 1))).unwrap();
        assert_eq!(load(&files, path, "合成正文").unwrap().1, old);
    }
    #[test]
    fn deletion_removes_and_syncs_every_sidecar_before_discarding_the_fence() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let prior = Claim {
            id: "rendition".into(),
            generation: 1,
            owner: String::new(),
        };
        write(&files, path, "合成正文", &word()).unwrap();
        let next = Claim {
            generation: 2,
            ..prior.clone()
        };
        let mut changed = word();
        changed.words.as_mut().unwrap()[0].start = 0.01;
        write_generation_after(&files, path, "合成正文", &changed, &next, Some(1)).unwrap();
        assert!(delete_with_sync(&files, path, |_| {
            assert!(pending(&files, path));
            for suffix in SUFFIXES {
                assert!(!files.resolve(&format!("{path}{suffix}")).unwrap().exists());
            }
            assert!(load_completed(&files, path, "合成正文", &prior).is_err());
            Err(std::io::Error::other("injected deletion sync failure"))
        })
        .is_err());
        assert!(pending(&files, path));
        delete_with_sync(&files, path, |parent| {
            std::fs::File::open(parent)?.sync_all()
        })
        .unwrap();
        assert!(!pending(&files, path));
        assert!(load_completed(&files, path, "合成正文", &prior).is_err());
    }
    #[test]
    fn unacknowledged_commit_rollback_is_resumable_and_checks_restored_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let old_claim = Claim {
            id: "rendition".into(),
            generation: 1,
            owner: String::new(),
        };
        let new_claim = Claim {
            generation: 2,
            ..old_claim.clone()
        };
        write(&files, path, "合成正文", &word()).unwrap();
        let old = load(&files, path, "合成正文").unwrap().1;
        let mut changed = word();
        changed.words.as_mut().unwrap()[0].start = 0.01;
        for partial in [true, false] {
            write_generation_after(&files, path, "合成正文", &changed, &new_claim, Some(1))
                .unwrap();
            let raw =
                read_file(&files, &format!("{}/journal.json", directory(path)), 4096).unwrap();
            let mut j: Journal = serde_json::from_slice(&raw).unwrap();
            j.phase = "prepared".into();
            journal(&files, path, &j).unwrap();
            for (i, bytes) in old.iter().enumerate().take(if partial { 1 } else { 3 }) {
                files
                    .write_atomic(&format!("{path}{}", SUFFIXES[i]), bytes)
                    .unwrap();
            }
            if partial {
                assert!(load_completed(&files, path, "合成正文", &old_claim).is_err());
                recover_after(&files, path, Some((&old_claim.id, 1))).unwrap();
            } else {
                j.phase = "rolled_back".into();
                journal(&files, path, &j).unwrap();
                assert_eq!(
                    load_completed(&files, path, "合成正文", &old_claim)
                        .unwrap()
                        .1,
                    old
                );
                files
                    .write_atomic(&format!("{path}.vtt"), b"damaged")
                    .unwrap();
                assert!(cleanup_rollback(&files, path).is_err());
                assert!(pending(&files, path));
                files.write_atomic(&format!("{path}.vtt"), &old[2]).unwrap();
                assert!(cleanup_rollback(&files, path).unwrap());
            }
            assert_eq!(load(&files, path, "合成正文").unwrap().1, old);
        }
    }
    #[test]
    fn completed_reads_tolerate_marker_unlink_but_reject_replacement_during_read() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let claim = Claim {
            id: "rendition".into(),
            generation: 7,
            owner: String::new(),
        };
        for remove_directory in [false, true] {
            write_generation(&files, path, "合成正文", &word(), &claim).unwrap();
            let (timings, _) = load_completed_with(&files, path, "合成正文", &claim, || {
                if remove_directory {
                    discard(&files, path).unwrap();
                } else {
                    std::fs::remove_file(
                        files
                            .resolve(&format!("{}/journal.json", directory(path)))
                            .unwrap(),
                    )
                    .unwrap();
                }
            })
            .unwrap();
            assert_eq!(timings, word());
            discard(&files, path).unwrap();
        }
        write_generation(&files, path, "合成正文", &word(), &claim).unwrap();
        assert!(load_completed_with(&files, path, "合成正文", &claim, || {
            let raw =
                read_file(&files, &format!("{}/journal.json", directory(path)), 4096).unwrap();
            let mut j: Journal = serde_json::from_slice(&raw).unwrap();
            j.generation.as_mut().unwrap().1 += 1;
            journal(&files, path, &j).unwrap();
        })
        .is_err());
    }
    #[test]
    fn completed_marker_requires_exact_generation_and_intact_word_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        let claim = Claim {
            id: "rendition".into(),
            generation: 7,
            owner: "old-worker".into(),
        };
        write_generation(&files, path, "合成正文", &word(), &claim).unwrap();
        assert_eq!(
            load_completed(&files, path, "合成正文", &claim).unwrap().0,
            word()
        );
        for wrong in [
            Claim {
                generation: 8,
                ..claim.clone()
            },
            Claim {
                id: "other".into(),
                ..claim.clone()
            },
        ] {
            assert!(load_completed(&files, path, "合成正文", &wrong).is_err());
        }
        let marker = format!("{}/journal.json", directory(path));
        let raw = read_file(&files, &marker, 4096).unwrap();
        let mut j: Journal = serde_json::from_slice(&raw).unwrap();
        j.phase = "prepared".into();
        journal(&files, path, &j).unwrap();
        assert!(load_completed(&files, path, "合成正文", &claim).is_err());
        files.write_atomic(&marker, b"malformed").unwrap();
        assert!(load_completed(&files, path, "合成正文", &claim).is_err());
        files.write_atomic(&marker, &raw).unwrap();
        // Internally valid but different word bytes cannot satisfy a marker.
        let mut changed = word();
        changed.words.as_mut().unwrap()[0].start = 0.01;
        let bytes = render("合成正文", &changed).unwrap();
        for (i, suffix) in SUFFIXES.iter().enumerate() {
            files
                .write_atomic(&format!("{path}{suffix}"), &bytes[i])
                .unwrap();
        }
        assert!(load_completed(&files, path, "合成正文", &claim).is_err());
        assert!(pending(&files, path));
    }
    #[test]
    fn committed_journal_cleanup_recovers_and_damaged_rescue_never_exposes_mixed_files() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::open(dir.path()).unwrap();
        let path = "audio/test.mp3";
        write(&files, path, "合成正文", &chunk()).unwrap();
        let new = render("合成正文", &word()).unwrap();
        let mut j = prepare(&files, path, &new).unwrap();
        for i in [1, 2, 0] {
            files
                .write_atomic(&format!("{path}{}", SUFFIXES[i]), &new[i])
                .unwrap();
        }
        j.phase = "committed".into();
        journal(&files, path, &j).unwrap();
        assert!(load(&files, path, "合成正文").is_err());
        recover(&files, path).unwrap();
        assert_eq!(load(&files, path, "合成正文").unwrap().0, word());
        let old = load(&files, path, "合成正文").unwrap().1;
        let next = render("合成正文", &chunk()).unwrap();
        prepare(&files, path, &next).unwrap();
        files
            .write_atomic(&format!("{path}.srt"), &next[1])
            .unwrap();
        files
            .write_atomic(&format!("{}/old2", directory(path)), b"damaged")
            .unwrap();
        assert!(recover(&files, path).is_err());
        assert!(load(&files, path, "合成正文").is_err());
        // Verify all rescue copies before restoring any destination.
        assert_eq!(
            read_file(&files, &format!("{path}.srt"), LIMIT).unwrap(),
            next[1]
        );
        files
            .write_atomic(&format!("{}/old2", directory(path)), &old[2])
            .unwrap();
        recover(&files, path).unwrap();
        assert_eq!(load(&files, path, "合成正文").unwrap().1, old);
    }
}
