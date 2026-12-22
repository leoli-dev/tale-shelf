-- TTS-16: lazy-sync bindings from an account-private reference voice to a
-- remote clone registration on a shared TTS provider. One row per
-- (reference voice, provider, content fingerprint); the fingerprint covers the
-- normalized audio bytes, language and transcript, so replacing any of them
-- transparently registers a new remote profile.
CREATE TABLE reference_voice_bindings (
  id TEXT PRIMARY KEY,
  reference_voice_id TEXT NOT NULL REFERENCES reference_voices(id) ON DELETE CASCADE,
  provider_id TEXT NOT NULL REFERENCES tts_providers(id) ON DELETE CASCADE,
  content_hash TEXT NOT NULL CHECK (length(content_hash) = 64),
  remote_voice_id TEXT NOT NULL,
  remote_file_id TEXT,
  created_at_ms INTEGER NOT NULL,
  last_used_at_ms INTEGER NOT NULL,
  UNIQUE (reference_voice_id, provider_id, content_hash)
) STRICT;

-- No separate lookup index: SQLite maintains an automatic index for the
-- UNIQUE constraint above with exactly the same columns (review Nit #9).
