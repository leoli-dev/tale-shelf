-- Negative ordinals identify planning windows. Keep -1 for old reservations.
-- Preserve sparse rowids because pending review pagination uses them as cursors.
DROP TRIGGER auto_take_release;
DROP TRIGGER auto_take_delete;
DROP TRIGGER auto_finish;
ALTER TABLE tts_auto_calls RENAME TO prior_auto_calls;
CREATE TABLE tts_auto_calls (
 job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
 ordinal INTEGER NOT NULL,
 attempt INTEGER NOT NULL CHECK(attempt BETWEEN 0 AND 5),
 kind TEXT NOT NULL CHECK(kind IN ('reading','asr','listen','synthesis','second','ab','ba','decision','annotation','tone','analysis','candidate')),
 fingerprint TEXT NOT NULL,
 result TEXT CHECK(json_valid(result)),
 file_path TEXT UNIQUE,
 PRIMARY KEY(job_id,ordinal,attempt,kind)
) STRICT;

INSERT INTO tts_auto_calls(rowid,job_id,ordinal,attempt,kind,fingerprint,result,file_path) SELECT rowid,* FROM prior_auto_calls;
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

ALTER TABLE tts_review_listens RENAME TO prior_review_listens;
CREATE TABLE tts_review_listens (
    job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK(ordinal>=0),
    last_attempt INTEGER NOT NULL CHECK(last_attempt BETWEEN 0 AND 5),
    workflow_version INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('pending','selected','unavailable','blocked','undecided','interrupted')),
    PRIMARY KEY(job_id,ordinal)
) STRICT;
INSERT INTO tts_review_listens(rowid,job_id,ordinal,last_attempt,workflow_version,outcome) SELECT rowid,* FROM prior_review_listens;
DROP TABLE prior_review_listens;

-- The send flag and the recording are settled in the same transaction.
ALTER TABLE tts_job_chunks ADD COLUMN sending INTEGER NOT NULL DEFAULT 0 CHECK(sending IN (0,1));
ALTER TABLE tts_job_chunks ADD COLUMN recording_hash TEXT CHECK(length(recording_hash)=64);
-- A pending historic reservation may have reached the provider.
UPDATE tts_job_chunks SET sending=1 WHERE status='pending' AND planner_sends>0;
CREATE INDEX tts_pending_leaf ON tts_job_chunks(job_id,ordinal) WHERE status='pending';
CREATE INDEX tts_sending ON tts_job_chunks(job_id) WHERE sending=1;
CREATE INDEX tts_pending_source ON tts_job_chunks(job_id,start_char) WHERE status='pending';

ALTER TABLE tts_finish_parts RENAME TO prior_finish_parts;
CREATE TABLE tts_finish_parts (
    job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK(ordinal>=0),
    first_try INTEGER NOT NULL CHECK(first_try BETWEEN 3 AND 6),
    tries INTEGER NOT NULL CHECK(tries BETWEEN 0 AND 2 AND first_try+tries<=6),
    -- One optional text comparison of the retained evidence. Reserve first
    -- so a restart cannot bill a second comparison on a lost response.
    use_text INTEGER NOT NULL CHECK(use_text IN (0,1)),
    comparison_hash TEXT CHECK(comparison_hash IS NULL OR (use_text AND length(comparison_hash)=64)),
    winner INTEGER CHECK(winner IS NULL OR (comparison_hash IS NOT NULL AND winner BETWEEN 0 AND 5)),
    PRIMARY KEY(job_id,ordinal)
) STRICT;
INSERT INTO tts_finish_parts(rowid,job_id,ordinal,first_try,tries,use_text,comparison_hash,winner)
 SELECT rowid,* FROM prior_finish_parts;
DROP TABLE prior_finish_parts;
