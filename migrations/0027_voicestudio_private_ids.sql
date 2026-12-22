-- A remote profile can outlive a local binding (including during rebind).
-- Remember exclusions only, never ownership or permission to use a profile.
-- The trim character set matches Rust str::trim (Unicode White_Space),
-- as used in the voice catalog. Leave the binding's wire ID intact.
CREATE TABLE tts_private_voice_ids (
    provider_id TEXT NOT NULL REFERENCES tts_providers(id) ON DELETE CASCADE,
    remote_voice_id TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY(provider_id, remote_voice_id)
) STRICT;

-- Remove even manual and model-specific cache entries atomically. Saved
-- presets/defaults keep their identity but cannot resolve without a voice.
CREATE TRIGGER hide_private_voice AFTER INSERT ON tts_private_voice_ids
BEGIN
    DELETE FROM tts_voices WHERE provider_id=NEW.provider_id
        AND NEW.remote_voice_id=trim(voice_key, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)) COLLATE NOCASE;
END;

INSERT OR IGNORE INTO tts_private_voice_ids
SELECT v.provider_id,trim(v.voice_key, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)) FROM tts_voices v
JOIN tts_providers p ON p.id=v.provider_id
WHERE p.kind='voicestudio' AND (lower(trim(v.voice_key, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) GLOB 'ts_ref_*'
    OR (v.kind='profile' AND lower(trim(v.display_name, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288))) GLOB 'ts_ref_*'));

INSERT OR IGNORE INTO tts_private_voice_ids
SELECT b.provider_id,trim(b.remote_voice_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)) FROM reference_voice_bindings b
JOIN tts_providers p ON p.id=b.provider_id WHERE p.kind='voicestudio';

CREATE TRIGGER hide_bound_voice AFTER INSERT ON reference_voice_bindings
WHEN (SELECT kind FROM tts_providers WHERE id=NEW.provider_id)='voicestudio'
BEGIN
    INSERT INTO tts_private_voice_ids VALUES(NEW.provider_id,trim(NEW.remote_voice_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)))
        ON CONFLICT DO NOTHING;
END;

-- Delayed discovery must not overwrite a newer registration or observation.
ALTER TABLE reference_voice_bindings ADD COLUMN engines_checked_at_ms INTEGER;
