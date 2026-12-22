-- TTS-16 review fix: the once-per-job reference-voice rebind limit must
-- survive lease restarts (retry_wait re-claims re-run execute_inner with a
-- fresh in-memory flag otherwise). Persisted counter, capped at one rebind
-- per job lifetime.
ALTER TABLE tts_jobs ADD COLUMN reference_rebind_count INTEGER NOT NULL DEFAULT 0 CHECK (reference_rebind_count BETWEEN 0 AND 1);
