ALTER TABLE stt_settings ADD COLUMN last_successful_test_at_ms INTEGER;
ALTER TABLE stt_settings ADD COLUMN last_observation_id TEXT;
ALTER TABLE stt_settings ADD COLUMN auth_failed_at_ms INTEGER;
ALTER TABLE stt_settings ADD COLUMN connectivity_status TEXT NOT NULL DEFAULT 'unknown';
UPDATE stt_settings SET connectivity_status=CASE WHEN health_status='auth_failed' THEN 'unknown' ELSE health_status END,auth_failed_at_ms=CASE WHEN health_status='auth_failed' THEN coalesce(last_checked_at_ms,0) END;
