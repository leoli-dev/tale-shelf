-- Retain independent candidate tracks for uncertain parts. Attempts 1–2 are
-- automatic. Attempts 3–5 require individual owner actions.
ALTER TABLE tts_auto_jobs ADD COLUMN manual_part INTEGER;
ALTER TABLE tts_auto_jobs ADD COLUMN manual_attempt INTEGER;
ALTER TABLE tts_auto_jobs ADD COLUMN manual_rule TEXT;
ALTER TABLE tts_auto_jobs ADD COLUMN expected_readings TEXT;
ALTER TABLE tts_auto_jobs ADD COLUMN retake_enabled INTEGER NOT NULL DEFAULT 1 CHECK(retake_enabled IN (0,1));
DROP TRIGGER auto_take_release;
DROP TRIGGER auto_take_delete;
DROP TRIGGER auto_finish;
ALTER TABLE tts_auto_calls RENAME TO prior_auto_calls;
CREATE TABLE tts_auto_calls (
 job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
 ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN -1 AND 127),
 attempt INTEGER NOT NULL CHECK(attempt BETWEEN 0 AND 5),
 kind TEXT NOT NULL CHECK(kind IN ('reading','asr','listen','synthesis','second','ab','ba','decision','annotation','tone','analysis','candidate')),
 fingerprint TEXT NOT NULL,
 result TEXT CHECK(json_valid(result)),
 file_path TEXT UNIQUE,
 PRIMARY KEY(job_id,ordinal,attempt,kind)
) STRICT;

INSERT INTO tts_auto_calls SELECT * FROM prior_auto_calls;
DROP TABLE prior_auto_calls;
CREATE UNIQUE INDEX auto_one_decision ON tts_auto_calls(job_id,ordinal) WHERE kind='decision';
CREATE INDEX auto_pending ON tts_auto_calls(job_id,ordinal,attempt) WHERE kind='candidate' AND file_path IS NOT NULL;

CREATE TRIGGER auto_take_release AFTER UPDATE OF file_path ON tts_auto_calls
WHEN old.file_path IS NOT NULL AND old.file_path IS NOT new.file_path
 AND NOT EXISTS(SELECT 1 FROM tts_job_chunks WHERE job_id=old.job_id AND file_path=old.file_path)
BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER auto_take_delete AFTER DELETE ON tts_auto_calls
WHEN old.file_path IS NOT NULL
BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER auto_finish AFTER UPDATE OF status ON tts_jobs
WHEN new.status IN ('canceled','completed','failed')
 AND EXISTS(SELECT 1 FROM tts_auto_jobs WHERE job_id=new.id)
BEGIN
 UPDATE tts_auto_calls SET file_path=NULL WHERE job_id=new.id AND file_path IS NOT NULL;
 UPDATE tts_auto_jobs SET review_digest=NULL WHERE job_id=new.id;
 DELETE FROM tts_job_chunks WHERE job_id=new.id AND new.status='failed';
END;
