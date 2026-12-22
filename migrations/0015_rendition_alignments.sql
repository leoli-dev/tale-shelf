CREATE TABLE rendition_alignments (
 rendition_id TEXT PRIMARY KEY REFERENCES audio_renditions(id) ON DELETE CASCADE,
 status TEXT NOT NULL CHECK(status IN ('queued','running','done','failed')),
 attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts>=0),
 generation INTEGER NOT NULL DEFAULT 1 CHECK(generation>=1),
 force INTEGER NOT NULL DEFAULT 0 CHECK(force IN (0,1)),
 lease_owner TEXT,
 lease_expires_at_ms INTEGER,
 last_error TEXT,
 granularity TEXT NOT NULL DEFAULT 'chunk' CHECK(granularity IN ('chunk','word')),
 artifacts_ready INTEGER NOT NULL DEFAULT 0 CHECK(artifacts_ready IN (0,1)),
 updated_at_ms INTEGER NOT NULL,
 CHECK((status='running') = (lease_owner IS NOT NULL AND lease_expires_at_ms IS NOT NULL)),
 CHECK(status='running' OR (lease_owner IS NULL AND lease_expires_at_ms IS NULL))
) STRICT;
CREATE INDEX rendition_alignments_queue ON rendition_alignments(status,updated_at_ms,rendition_id);
INSERT INTO rendition_alignments(rendition_id,status,updated_at_ms)
 SELECT id,'queued',created_at_ms FROM audio_renditions;
CREATE TRIGGER audio_alignment_created AFTER INSERT ON audio_renditions BEGIN
 INSERT INTO rendition_alignments(rendition_id,status,updated_at_ms) VALUES(new.id,'queued',new.created_at_ms);
END;
CREATE TRIGGER audio_alignment_files_deleted AFTER DELETE ON audio_renditions BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path||'.timings.json',CAST(unixepoch('subsec')*1000 AS INTEGER));
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path||'.srt',CAST(unixepoch('subsec')*1000 AS INTEGER));
 INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path||'.vtt',CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
