-- Persist the single subdivision across pauses, worker restarts and manual retry.
ALTER TABLE tts_job_chunks ADD COLUMN qwen_split INTEGER NOT NULL DEFAULT 0 CHECK(qwen_split IN (0,1));
