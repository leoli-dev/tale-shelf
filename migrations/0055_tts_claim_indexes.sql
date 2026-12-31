-- Keep TTS queue claiming fast without scanning tts_factory_live or
-- tts_factory_deletions, including after ANALYZE.
CREATE INDEX tts_factory_attempts_live_slot
    ON tts_factory_attempts(phase, job_id)
    WHERE phase IN ('uncertain', 'resend', 'poll');

CREATE INDEX tts_factory_deletions_slot
    ON tts_factory_deletions(provider_id)
    WHERE holds_slot != 0;
