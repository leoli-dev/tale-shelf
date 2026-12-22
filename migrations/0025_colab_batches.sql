-- TTS-18: user-side Batch Process staging pool and dispatched Colab batches.
-- The staged pool is deliberately independent of the realtime tts_jobs table:
-- nothing here may ever trigger local synthesis. Owner isolation is carried by
-- owner_id on both tables, so two accounts can never see each other's pool or
-- batches. Migration number stays 0025 even if TTS-16 (0023/0024) lands first;
-- the five model keys repeat the 0021 whitelist CHECK verbatim.
CREATE TABLE colab_batches (
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK (status IN ('uploading', 'waiting_colab', 'running_colab', 'completed', 'failed', 'canceled')),
  drive_folder_id TEXT,
  drive_rel_path TEXT NOT NULL,
  total_jobs INTEGER NOT NULL CHECK (total_jobs >= 1),
  completed_jobs INTEGER NOT NULL DEFAULT 0 CHECK (completed_jobs >= 0),
  active_model_key TEXT,
  remote_heartbeat_at_ms INTEGER,
  last_polled_at_ms INTEGER,
  error_message TEXT,
  created_at_ms INTEGER NOT NULL,
  finished_at_ms INTEGER,
  -- Set once the batch holds private content on Drive and cleared only after
  -- the recursive folder delete is confirmed, so a crash can never leave the
  -- exchange directory behind silently.
  cleanup_pending INTEGER NOT NULL DEFAULT 0 CHECK (cleanup_pending IN (0, 1))
) STRICT;

CREATE INDEX colab_batches_active ON colab_batches(status, last_polled_at_ms);
CREATE INDEX colab_batches_owner ON colab_batches(owner_id, created_at_ms DESC);
CREATE INDEX colab_batches_cleanup ON colab_batches(cleanup_pending) WHERE cleanup_pending = 1;

CREATE TABLE colab_staged_jobs (
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  colab_batch_id TEXT REFERENCES colab_batches(id) ON DELETE CASCADE,
  section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
  section_revision_id TEXT NOT NULL REFERENCES section_revisions(id) ON DELETE CASCADE,
  colab_model_key TEXT NOT NULL CHECK (colab_model_key IN ('cosyvoice3', 'voxcpm2', 'indextts2', 'qwen3-tts', 'omnivoice')),
  chunk_chars INTEGER NOT NULL CHECK (chunk_chars BETWEEN 200 AND 2000),
  reference_voice_id TEXT REFERENCES reference_voices(id) ON DELETE SET NULL,
  reference_voice_name TEXT,
  status TEXT NOT NULL CHECK (status IN ('pending_batch', 'dispatched', 'running_remote', 'downloaded', 'failed', 'canceled')),
  sort_order INTEGER NOT NULL,
  chunks_json TEXT NOT NULL CHECK (json_valid(chunks_json)),
  char_count INTEGER NOT NULL CHECK (char_count >= 0),
  rendition_id TEXT REFERENCES audio_renditions(id) ON DELETE SET NULL,
  error_message TEXT,
  retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
) STRICT;

CREATE INDEX colab_staged_owner ON colab_staged_jobs(owner_id, status, sort_order);
CREATE INDEX colab_staged_batch ON colab_staged_jobs(colab_batch_id, status);
