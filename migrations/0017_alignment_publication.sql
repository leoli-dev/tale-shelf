-- Job identity may advance while an acknowledged publication awaits cleanup.
-- Keep its acknowledgement until another publication completes in SQLite.
ALTER TABLE rendition_alignments ADD COLUMN completed_generation INTEGER
 CHECK(completed_generation>=1 AND completed_generation<=generation);
UPDATE rendition_alignments SET completed_generation=generation
 WHERE status='done' AND granularity='word' AND artifacts_ready=1;
