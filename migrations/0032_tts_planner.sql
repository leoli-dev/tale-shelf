-- NULL retains pre-planner identity, segmentation and recognition semantics.
ALTER TABLE tts_job_chunks ADD COLUMN planner_sends INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_jobs ADD COLUMN planner_json TEXT;
ALTER TABLE audio_renditions ADD COLUMN planner_json TEXT;
