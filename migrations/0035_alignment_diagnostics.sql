-- Both slots belong to the alignment row and share its rendition cascade.
ALTER TABLE rendition_alignments ADD COLUMN latest_failure TEXT CHECK(length(latest_failure)<=2048);
ALTER TABLE rendition_alignments ADD COLUMN previous_failure TEXT CHECK(length(previous_failure)<=2048);

-- A saved probe is independent of passive health observations and draft probes.
ALTER TABLE stt_settings ADD COLUMN probe_serial INTEGER NOT NULL DEFAULT 0;
ALTER TABLE stt_settings ADD COLUMN last_test_at_ms INTEGER;
ALTER TABLE stt_settings ADD COLUMN last_test_result TEXT CHECK(last_test_result IN ('ok','offline','auth_failed','timeout','error'));

-- Reject measurements are current alerts only in a failed generation.
-- Preserve an existing warning when repairing or recovering a publication.
UPDATE rendition_alignments SET audio_incomplete=NULL
WHERE audio_incomplete IS NOT NULL
 AND (status!='failed' OR coalesce(last_error,'') NOT GLOB 'audio incomplete: *% of text not heard (worst chunk *%)')
 AND CASE WHEN json_valid(audio_incomplete) THEN json_extract(audio_incomplete,'$.level') IS NOT 'warning' ELSE 1 END;

CREATE TRIGGER alignment_clear_rejection AFTER UPDATE OF status,last_error,audio_incomplete ON rendition_alignments
WHEN (NEW.status!='failed' OR coalesce(NEW.last_error,'') NOT GLOB 'audio incomplete: *% of text not heard (worst chunk *%)') AND NEW.audio_incomplete IS NOT NULL
 AND CASE WHEN json_valid(NEW.audio_incomplete) THEN json_extract(NEW.audio_incomplete,'$.level') IS NOT 'warning' ELSE 1 END
BEGIN
 UPDATE rendition_alignments SET audio_incomplete=NULL WHERE rendition_id=NEW.rendition_id;
END;
