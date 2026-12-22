CREATE TABLE tts_batches (
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  label TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
) STRICT;
ALTER TABLE tts_jobs ADD COLUMN batch_id TEXT REFERENCES tts_batches(id) ON DELETE SET NULL;
CREATE INDEX tts_jobs_batch ON tts_jobs(batch_id, queue_rank);
-- Stable directory membership is independent of subsequent queue reordering.
ALTER TABLE tts_jobs ADD COLUMN batch_ordinal INTEGER;
CREATE INDEX tts_jobs_batch_ordinal ON tts_jobs(batch_id,batch_ordinal);
CREATE INDEX tts_jobs_exact_active ON tts_jobs(owner_id,section_revision_id,provider_id,model_key,voice_key,id)
 WHERE status IN ('queued','running','paused','retry_wait');
CREATE INDEX audio_renditions_revision ON audio_renditions(section_id,section_revision_id);
CREATE INDEX tts_batches_owner_created ON tts_batches(owner_id,created_at_ms,id);
CREATE INDEX tts_jobs_owner_finished ON tts_jobs(owner_id,finished_at_ms);
