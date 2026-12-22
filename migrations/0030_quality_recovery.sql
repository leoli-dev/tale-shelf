ALTER TABLE tts_quality ADD COLUMN generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_quality ADD COLUMN identity_hash TEXT;
ALTER TABLE tts_quality ADD COLUMN provider_version INTEGER;
ALTER TABLE tts_quality ADD COLUMN original_windows INTEGER;
ALTER TABLE tts_quality ADD COLUMN candidate_ms INTEGER;
ALTER TABLE tts_quality ADD COLUMN extra_stt INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_quality ADD COLUMN extra_tts INTEGER NOT NULL DEFAULT 0 CHECK(extra_tts BETWEEN 0 AND 6);
ALTER TABLE tts_quality ADD COLUMN inflight INTEGER;
ALTER TABLE tts_quality ADD COLUMN confirmed_start INTEGER;
ALTER TABLE tts_quality ADD COLUMN confirmed_defect TEXT CHECK(confirmed_defect IN ('missing','repeat'));
ALTER TABLE tts_quality ADD COLUMN exhausted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_quality ADD COLUMN batch_hold INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_quality ADD COLUMN replacement TEXT;
ALTER TABLE tts_job_chunks ADD COLUMN repair_seed INTEGER;
ALTER TABLE tts_job_chunks ADD COLUMN repair_steps INTEGER;
ALTER TABLE file_deletions ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE file_deletions ADD COLUMN retry_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE audio_renditions ADD COLUMN synthesis_report TEXT CHECK(json_valid(synthesis_report));

CREATE TABLE tts_quality_segments (
 job_id TEXT NOT NULL REFERENCES tts_quality(job_id) ON DELETE CASCADE,
 start_char INTEGER NOT NULL,
 end_char INTEGER NOT NULL,
 PRIMARY KEY(job_id,start_char)
) STRICT;
INSERT INTO tts_quality_segments
 SELECT job_id,start_char,end_char FROM tts_job_chunks JOIN tts_quality USING(job_id);
CREATE TRIGGER quality_original AFTER INSERT ON tts_job_chunks
WHEN EXISTS(SELECT 1 FROM tts_quality WHERE job_id=new.job_id AND generation=0)
BEGIN
 INSERT OR IGNORE INTO tts_quality_segments VALUES(new.job_id,new.start_char,new.end_char);
END;

CREATE TABLE tts_quality_rounds (
 job_id TEXT NOT NULL,
 generation INTEGER NOT NULL,
 start_char INTEGER NOT NULL,
 defect TEXT NOT NULL CHECK(defect IN ('missing','repeat')),
 strategy TEXT NOT NULL CHECK(strategy IN ('seed','steps','split')),
 digest TEXT NOT NULL,
 seed INTEGER,
 steps INTEGER,
 leaves INTEGER NOT NULL,
 PRIMARY KEY(job_id,generation),
 FOREIGN KEY(job_id,start_char) REFERENCES tts_quality_segments(job_id,start_char) ON DELETE CASCADE
) STRICT;
CREATE TABLE tts_quality_sends (
 job_id TEXT NOT NULL,
 generation INTEGER NOT NULL,
 request INTEGER NOT NULL,
 ordinal INTEGER NOT NULL,
 outcome TEXT NOT NULL DEFAULT 'uncertain',
 PRIMARY KEY(job_id,request),
 FOREIGN KEY(job_id,generation) REFERENCES tts_quality_rounds(job_id,generation) ON DELETE CASCADE
) STRICT;

DROP TRIGGER reset_reference_hash;
CREATE TRIGGER reset_reference_hash AFTER UPDATE OF chunks_done ON tts_jobs
WHEN NEW.chunks_done=0 AND NEW.reference_hash IS NOT NULL
 AND NOT EXISTS(SELECT 1 FROM tts_quality WHERE job_id=new.id AND generation>0)
BEGIN
 UPDATE tts_jobs SET reference_hash=NULL WHERE id=NEW.id;
END;
CREATE TRIGGER quality_chunk_released AFTER UPDATE OF file_path ON tts_job_chunks
WHEN old.file_path IS NOT NULL AND old.file_path IS NOT new.file_path
BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER quality_terminal AFTER UPDATE OF status ON tts_jobs
WHEN new.status IN ('failed','canceled') AND EXISTS(
 SELECT 1 FROM tts_quality WHERE job_id=new.id AND (generation>0 OR exhausted))
BEGIN
 DELETE FROM tts_job_chunks WHERE job_id=new.id;
 UPDATE tts_quality SET inflight=NULL,state='invalidated' WHERE job_id=new.id AND state NOT IN ('missing','repeat');
END;
