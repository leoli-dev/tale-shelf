ALTER TABLE tts_voices ADD COLUMN language_override TEXT;
ALTER TABLE tts_voices ADD COLUMN gender_override TEXT;
-- NULL follows discovery; 'unknown' explicitly suppresses inferred metadata.
