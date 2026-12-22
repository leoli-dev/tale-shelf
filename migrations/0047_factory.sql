-- Keep the provider PK and every inbound FK intact. The replacement kind
-- moves to the end, so use named columns (including for the backfill).
DROP TRIGGER hide_bound_voice;
ALTER TABLE tts_providers RENAME COLUMN kind TO old_kind;

-- SQLite needs a non-null constant on ADD for populated tables. The empty
-- sentinel must *never* be a valid implicit kind. Skip the ADD-time scan
-- only, restoring checks before writing any rows, even on a fresh install.
PRAGMA ignore_check_constraints = ON;
ALTER TABLE tts_providers ADD COLUMN kind TEXT NOT NULL DEFAULT ''
 CHECK(kind IN ('minimax','xai','voicestudio','fake','factory'));
PRAGMA ignore_check_constraints = OFF;
UPDATE tts_providers SET kind=old_kind;
ALTER TABLE tts_providers DROP COLUMN old_kind;

CREATE TRIGGER hide_bound_voice AFTER INSERT ON reference_voice_bindings
WHEN (SELECT kind FROM tts_providers WHERE id=NEW.provider_id)='voicestudio'
BEGIN
    INSERT INTO tts_private_voice_ids VALUES(NEW.provider_id,trim(NEW.remote_voice_id, char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)))
        ON CONFLICT DO NOTHING;
END;
