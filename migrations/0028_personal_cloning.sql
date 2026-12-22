-- NULL preserves access through an available public preset. Discovery and
-- the deprecated model/demo flag alone never grant cloning permission.
ALTER TABLE tts_models ADD COLUMN clone_enabled INTEGER CHECK(clone_enabled IN (0,1));
ALTER TABLE tts_jobs ADD COLUMN reference_version INTEGER;
-- Pin the fingerprint atomically with the first non-silent chunk. A legacy
-- partial job with ambiguous provenance must restart before adding audio.
ALTER TABLE tts_jobs ADD COLUMN reference_hash TEXT;
UPDATE tts_jobs SET reference_hash=coalesce((
 SELECT min(content_hash) FROM reference_voice_bindings b
 WHERE b.provider_id=tts_jobs.provider_id AND b.reference_voice_id=tts_jobs.reference_voice_id
 HAVING count(*)=1
),'unknown')
WHERE reference_voice_id IS NOT NULL AND status!='completed'
 AND EXISTS(SELECT 1 FROM tts_job_chunks c WHERE c.job_id=tts_jobs.id AND c.file_path IS NOT NULL);
CREATE TRIGGER reset_reference_hash AFTER UPDATE OF chunks_done ON tts_jobs
WHEN NEW.chunks_done=0 AND NEW.reference_hash IS NOT NULL BEGIN
 UPDATE tts_jobs SET reference_hash=NULL WHERE id=NEW.id;
END;
-- A deleted reference must not turn a legacy mixed default into a public one.
CREATE TRIGGER clear_reference_default BEFORE DELETE ON reference_voices BEGIN
 UPDATE book_tts_defaults SET model_id=NULL,preset_id=NULL,voice_key=NULL,options_json='{}'
 WHERE reference_voice_id=OLD.id;
END;
