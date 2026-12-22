-- Keep provenance and the last original check with the media, independent of
-- job retention. Deleting a parent must never promote a repaired copy.
ALTER TABLE audio_renditions ADD COLUMN repair_root TEXT;
ALTER TABLE audio_renditions ADD COLUMN repair_budget TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(repair_budget));
ALTER TABLE audio_renditions ADD COLUMN repair_of TEXT;
ALTER TABLE audio_renditions ADD COLUMN media_sha256 TEXT;
ALTER TABLE audio_renditions ADD COLUMN synthesis_identity TEXT CHECK(json_valid(synthesis_identity));
ALTER TABLE audio_renditions ADD COLUMN media_check TEXT CHECK(json_valid(media_check));

-- Generation zero needs no provider, even if the catalog has been removed.
DROP INDEX tts_jobs_exact_active;
ALTER TABLE tts_jobs RENAME COLUMN provider_id TO old_provider;
ALTER TABLE tts_jobs ADD COLUMN provider_id TEXT REFERENCES tts_providers(id) ON DELETE CASCADE;
UPDATE tts_jobs SET provider_id=old_provider;
ALTER TABLE tts_jobs DROP COLUMN old_provider;
CREATE INDEX tts_jobs_exact_active ON tts_jobs(owner_id,section_revision_id,provider_id,model_key,voice_key,id)
 WHERE status IN ('queued','running','paused','retry_wait');
ALTER TABLE tts_jobs ADD COLUMN check_source TEXT REFERENCES audio_renditions(id) ON DELETE CASCADE;
CREATE UNIQUE INDEX active_media_check ON tts_jobs(check_source)
 WHERE status IN ('queued','running','paused','retry_wait');
ALTER TABLE tts_quality ADD COLUMN source_digest TEXT;
ALTER TABLE tts_quality ADD COLUMN listened_digest TEXT;
ALTER TABLE tts_quality ADD COLUMN listened_stamp TEXT;
ALTER TABLE tts_quality ADD COLUMN prior_rounds TEXT NOT NULL DEFAULT '[]';

-- One global recognition slot, independent of all synthesis providers.
CREATE VIEW tts_slots AS
 SELECT j.*, CASE WHEN j.check_source IS NOT NULL AND q.generation=0
 THEN NULL ELSE j.provider_id END AS slot
 FROM tts_jobs j LEFT JOIN tts_quality q ON q.job_id=j.id;

CREATE VIEW eligible_recordings AS SELECT a.* FROM audio_renditions a
 JOIN sections s ON s.id=a.section_id
 WHERE a.repair_of IS NULL OR a.id=s.selected_rendition_id;
ALTER TABLE tts_job_chunks ADD COLUMN dispatch_identity TEXT;
ALTER TABLE tts_job_chunks ADD COLUMN source_start INTEGER;
ALTER TABLE tts_job_chunks ADD COLUMN source_end INTEGER;
ALTER TABLE tts_quality_segments ADD COLUMN safe_cut INTEGER NOT NULL DEFAULT 1;

CREATE TRIGGER remember_media_check AFTER UPDATE OF state ON tts_quality
WHEN new.source_digest IS NOT NULL AND new.generation=0 AND new.digest=new.source_digest
 AND new.state IN ('review','missing','repeat')
BEGIN
 UPDATE audio_renditions SET media_check=json_object('digest',new.digest,'state',new.state,
 'extra_tts',new.extra_tts,'requests',new.requests,'stt_version',new.stt_version,'diagnostic',json(new.diagnostic))
 WHERE id=(SELECT check_source FROM tts_jobs WHERE id=new.job_id) AND media_sha256=new.digest;
END;
-- A locally approved check is final only after the worker rehashes the
-- original under its lease. Cancellation before then keeps the last review.
CREATE TRIGGER finish_media_check AFTER UPDATE OF status ON tts_jobs
WHEN new.check_source IS NOT NULL AND new.status='completed'
BEGIN
 UPDATE audio_renditions SET media_check=json_object('digest',q.digest,'state',q.state,
 'extra_tts',q.extra_tts,'requests',q.requests,'stt_version',q.stt_version,'diagnostic',json(q.diagnostic))
 FROM tts_quality q WHERE q.job_id=new.id AND q.generation=0 AND q.state IN ('approved','passed')
 AND audio_renditions.id=new.check_source AND media_sha256=q.digest AND q.digest=q.source_digest;
END;
-- Admission serializes a lineage. Mirror reservations on every surviving
-- member so that deleting a parent or a job never restores credit.
CREATE INDEX repair_family ON audio_renditions(coalesce(repair_root,id));
CREATE TRIGGER remember_repair_usage AFTER UPDATE OF extra_tts,extra_stt,original_windows ON tts_quality
WHEN new.source_digest IS NOT NULL
BEGIN
 UPDATE audio_renditions SET repair_budget=json_set(repair_budget,
 '$.tts',new.extra_tts,'$.stt',new.extra_stt,'$.windows',new.original_windows),
 media_check=CASE WHEN media_check->>'digest'=media_sha256 THEN json_set(media_check,'$.extra_tts',new.extra_tts) ELSE media_check END
 WHERE coalesce(repair_root,id)=(SELECT coalesce(a.repair_root,a.id)
 FROM tts_jobs j JOIN audio_renditions a ON j.check_source=a.id WHERE j.id=new.job_id);
END;
CREATE TRIGGER remember_round AFTER INSERT ON tts_quality_rounds
BEGIN
 UPDATE audio_renditions SET repair_budget=json_insert(
 json_set(repair_budget,'$.rounds',json(coalesce(json_extract(repair_budget,'$.rounds'),'[]'))),
 '$.rounds[#]',json_object('start',new.start_char,'end',
 (SELECT end_char FROM tts_quality_segments WHERE job_id=new.job_id AND start_char=new.start_char),
 'strategy',new.strategy,'seed',new.seed,'steps',new.steps))
 WHERE coalesce(repair_root,id)=(SELECT coalesce(a.repair_root,a.id)
 FROM tts_jobs j JOIN audio_renditions a ON j.check_source=a.id WHERE j.id=new.job_id);
END;
DROP TRIGGER quality_original;
CREATE TRIGGER quality_original AFTER INSERT ON tts_job_chunks
WHEN EXISTS(SELECT 1 FROM tts_quality WHERE job_id=new.job_id AND generation=0)
BEGIN
 INSERT OR IGNORE INTO tts_quality_segments(job_id,start_char,end_char)
 VALUES(new.job_id,new.start_char,new.end_char);
END;

-- Older checked public recordings can prove identity through the frozen
-- generation snapshot. Never reconstruct a lost private binding by name.
UPDATE audio_renditions AS a SET
 media_sha256=q.digest,
 repair_budget=json_object('tts',q.extra_tts,'stt',q.extra_stt,'windows',q.original_windows,
 'locked',q.generation>0 OR q.extra_tts>0 OR q.extra_stt>0),
 media_check=json_object('digest',q.digest,'state',q.state,'stt_version',q.stt_version,
 'requests',q.requests,'diagnostic',json(q.diagnostic),'extra_tts',q.extra_tts),
 synthesis_identity=CASE WHEN q.identity_hash IS NOT NULL AND q.provider_version IS NOT NULL
 AND j.reference_voice_id IS NULL AND j.reference_voice_name IS NULL
 THEN json_object('version',q.provider_version,'hash',q.identity_hash,
 'reference_version',NULL,'reference_hash',NULL,'binding',NULL,'remote_hash',NULL) END
 FROM tts_jobs j JOIN tts_quality q ON j.id=q.job_id
 WHERE j.status='completed' AND q.state IN ('approved','passed') AND q.digest IS NOT NULL
 AND j.result_rendition_id=a.id AND j.section_revision_id=a.section_revision_id
 AND j.section_id=a.section_id AND j.book_id=a.book_id AND j.owner_id=a.created_by;
