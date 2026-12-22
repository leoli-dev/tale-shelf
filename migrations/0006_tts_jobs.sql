CREATE TABLE tts_jobs (
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('section','demo')),
  book_id TEXT REFERENCES books(id) ON DELETE CASCADE,
  section_id TEXT REFERENCES sections(id) ON DELETE CASCADE,
  section_revision_id TEXT REFERENCES section_revisions(id) ON DELETE CASCADE,
  provider_id TEXT NOT NULL REFERENCES tts_providers(id) ON DELETE CASCADE,
  model_key TEXT NOT NULL,
  voice_key TEXT NOT NULL,
  options_json TEXT NOT NULL CHECK(json_valid(options_json)),
  status TEXT NOT NULL CHECK(status IN ('queued','running','paused','retry_wait','completed','failed','canceled')),
  control TEXT CHECK(control IN ('pause','cancel')),
  priority INTEGER NOT NULL DEFAULT 0,
  queue_rank INTEGER NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at_ms INTEGER,
  lease_owner TEXT,
  lease_expires_at_ms INTEGER,
  chunks_total INTEGER NOT NULL DEFAULT 0,
  chunks_done INTEGER NOT NULL DEFAULT 0,
  chars_total INTEGER NOT NULL DEFAULT 0,
  chars_done INTEGER NOT NULL DEFAULT 0,
  error_code TEXT,
  error_message TEXT,
  result_rendition_id TEXT,
  created_at_ms INTEGER NOT NULL,
  started_at_ms INTEGER,
  finished_at_ms INTEGER,
  updated_at_ms INTEGER NOT NULL,
  CHECK(kind = 'demo' OR (book_id IS NOT NULL AND section_id IS NOT NULL AND section_revision_id IS NOT NULL))
) STRICT;
CREATE INDEX tts_jobs_claim ON tts_jobs(status, priority DESC, queue_rank, created_at_ms);
CREATE INDEX tts_jobs_owner ON tts_jobs(owner_id, status, queue_rank);
CREATE INDEX tts_jobs_section ON tts_jobs(section_id, status);

CREATE TABLE tts_job_chunks (
  job_id TEXT NOT NULL REFERENCES tts_jobs(id) ON DELETE CASCADE,
  ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
  start_char INTEGER NOT NULL,
  end_char INTEGER NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('pending','done')),
  attempts INTEGER NOT NULL DEFAULT 0,
  file_path TEXT UNIQUE,
  duration_ms INTEGER,
  PRIMARY KEY(job_id, ordinal),
  CHECK(end_char > start_char)
) STRICT;
CREATE TRIGGER tts_job_chunks_file_deleted AFTER DELETE ON tts_job_chunks
WHEN old.file_path IS NOT NULL
BEGIN INSERT INTO file_deletions(rel_path, queued_at_ms) VALUES (old.file_path, CAST(unixepoch('subsec')*1000 AS INTEGER)); END;

CREATE TABLE tts_model_speed (
  provider_id TEXT NOT NULL REFERENCES tts_providers(id) ON DELETE CASCADE,
  model_key TEXT NOT NULL,
  chars_per_sec REAL NOT NULL CHECK(chars_per_sec > 0),
  samples INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL,
  PRIMARY KEY(provider_id, model_key)
) STRICT;

CREATE TABLE user_queue_state (
  user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
  paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1)),
  updated_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE audio_renditions (
  id TEXT PRIMARY KEY,
  book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
  section_revision_id TEXT NOT NULL REFERENCES section_revisions(id) ON DELETE CASCADE,
  provider_id TEXT REFERENCES tts_providers(id) ON DELETE SET NULL,
  provider_kind TEXT NOT NULL,
  provider_label TEXT NOT NULL,
  model_key TEXT NOT NULL,
  model_display_name TEXT NOT NULL,
  voice_key TEXT NOT NULL,
  voice_display_name TEXT NOT NULL,
  options_json TEXT NOT NULL,
  file_path TEXT NOT NULL UNIQUE,
  byte_size INTEGER NOT NULL CHECK(byte_size > 0),
  duration_ms INTEGER NOT NULL CHECK(duration_ms > 0),
  chunk_map_json TEXT NOT NULL CHECK(json_valid(chunk_map_json)),
  created_by TEXT NOT NULL REFERENCES users(id),
  created_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX audio_renditions_by_section ON audio_renditions(section_id, created_at_ms DESC);
CREATE TRIGGER audio_renditions_file_deleted AFTER DELETE ON audio_renditions
BEGIN INSERT INTO file_deletions(rel_path, queued_at_ms) VALUES (old.file_path, CAST(unixepoch('subsec')*1000 AS INTEGER)); END;
