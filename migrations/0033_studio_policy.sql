-- Requests already admitted keep their wire contract across pause and repair.
ALTER TABLE tts_jobs ADD COLUMN studio_policy INTEGER NOT NULL DEFAULT 1 CHECK(studio_policy IN (0,1));
UPDATE tts_jobs SET studio_policy=0 WHERE provider_id IN (SELECT id FROM tts_providers WHERE kind='voicestudio');
UPDATE tts_models SET display_name='IndexTTS' WHERE model_key='indextts2' AND display_name='IndexTTS 2.5'
 AND provider_id IN (SELECT id FROM tts_providers WHERE kind='voicestudio');
