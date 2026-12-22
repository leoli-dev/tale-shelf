-- Both an administrator grant and an explicit, version-bound opt-in at
-- submission are required. Existing jobs have no row.
ALTER TABLE stt_settings ADD COLUMN generation_quality INTEGER NOT NULL DEFAULT 0
 CHECK(generation_quality IN (0,1));

CREATE TABLE tts_quality (
 job_id TEXT PRIMARY KEY REFERENCES tts_jobs(id) ON DELETE CASCADE,
 stt_version INTEGER NOT NULL,
 state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN
   ('pending','reserved','unavailable','review','passed','approved','invalidated','missing','repeat')),
 digest TEXT CHECK(length(digest)=64),
 windows_done INTEGER NOT NULL DEFAULT 0,
 matched_units INTEGER NOT NULL DEFAULT 0,
 last_anchor REAL NOT NULL DEFAULT 0,
 last_end REAL NOT NULL DEFAULT 0,
 anchor_run INTEGER NOT NULL DEFAULT 0,
 trailing_units INTEGER NOT NULL DEFAULT 0,
 requests INTEGER NOT NULL DEFAULT 0,
 diagnostic TEXT CHECK(json_valid(diagnostic)),
 preview_path TEXT UNIQUE
) STRICT;

CREATE TRIGGER quality_cancel AFTER UPDATE OF status ON tts_jobs
WHEN new.status IN ('canceled','completed','failed')
BEGIN
 UPDATE tts_quality SET preview_path=NULL WHERE job_id=new.id AND preview_path IS NOT NULL;
END;
CREATE TRIGGER quality_preview_released AFTER UPDATE OF preview_path ON tts_quality
WHEN old.preview_path IS NOT NULL AND new.preview_path IS NOT old.preview_path
BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.preview_path,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER quality_preview_deleted AFTER DELETE ON tts_quality
WHEN old.preview_path IS NOT NULL
BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.preview_path,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
