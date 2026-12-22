-- Audio leaves the installation only after an independent admin grant and
-- a revision-bound opt-in. A value of zero keeps existing profiles text-only.
ALTER TABLE reading_models ADD COLUMN repair_limit INTEGER NOT NULL DEFAULT 0
 CHECK (repair_limit BETWEEN 0 AND 6);

CREATE TABLE tts_auto_jobs (
 job_id TEXT PRIMARY KEY REFERENCES tts_jobs(id) ON DELETE CASCADE,
 profile_id TEXT NOT NULL,
 profile_version INTEGER NOT NULL,
 provider_version INTEGER NOT NULL,
 repair_limit INTEGER NOT NULL CHECK (repair_limit BETWEEN 1 AND 6),
 effective_plan TEXT CHECK (json_valid(effective_plan)),
 readings INTEGER NOT NULL DEFAULT 0,
 checked INTEGER NOT NULL DEFAULT 0,
 replaced INTEGER NOT NULL DEFAULT 0,
 extra_tts INTEGER NOT NULL DEFAULT 0 CHECK (extra_tts BETWEEN 0 AND repair_limit),
 phase TEXT NOT NULL DEFAULT 'reading',
 issue TEXT,
 current_part INTEGER,
 review_digest TEXT CHECK(length(review_digest)=64),
 CHECK (checked>=0 AND replaced BETWEEN 0 AND checked)
) STRICT;

-- A reserved call is never replayed after a lost lease or uncertain reply.
-- No transcripts, provider output, API keys or binary audio are stored here.
CREATE TABLE tts_auto_calls (
 job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
 ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN -1 AND 127),
 attempt INTEGER NOT NULL CHECK(attempt BETWEEN 0 AND 2),
 kind TEXT NOT NULL CHECK(kind IN ('reading','asr','listen','synthesis','second','ab','ba','decision')),
 fingerprint TEXT NOT NULL,
 result TEXT CHECK(json_valid(result)),
 file_path TEXT UNIQUE,
 PRIMARY KEY(job_id,ordinal,attempt,kind)
) STRICT;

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
