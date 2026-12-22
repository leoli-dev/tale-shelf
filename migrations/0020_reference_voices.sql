CREATE TABLE reference_voices (
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 40),
  language TEXT NOT NULL DEFAULT 'zh' CHECK (language IN ('zh','yue','en','ja','ko')),
  file_path TEXT NOT NULL UNIQUE,
  byte_size INTEGER NOT NULL CHECK (byte_size > 0),
  file_sha256 TEXT NOT NULL CHECK (length(file_sha256) = 64),
  duration_ms INTEGER NOT NULL CHECK (duration_ms BETWEEN 3000 AND 300000),
  transcript TEXT NOT NULL DEFAULT '' CHECK (length(transcript) <= 2000),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX reference_voices_owner_name ON reference_voices(owner_id, lower(name));
CREATE INDEX reference_voices_owner_updated ON reference_voices(owner_id, updated_at_ms DESC);

CREATE TRIGGER reference_voice_file_deleted AFTER DELETE ON reference_voices BEGIN
  INSERT INTO file_deletions(rel_path, queued_at_ms)
  VALUES (old.file_path, CAST(unixepoch('subsec') * 1000 AS INTEGER));
END;

-- 任务、音频版本与书籍默认偏好增加可选参考声音关联与名称快照
ALTER TABLE tts_jobs ADD COLUMN reference_voice_id TEXT REFERENCES reference_voices(id) ON DELETE SET NULL;
ALTER TABLE tts_jobs ADD COLUMN reference_voice_name TEXT;
ALTER TABLE audio_renditions ADD COLUMN reference_voice_id TEXT REFERENCES reference_voices(id) ON DELETE SET NULL;
ALTER TABLE audio_renditions ADD COLUMN reference_voice_name TEXT;
ALTER TABLE book_tts_defaults ADD COLUMN reference_voice_id TEXT REFERENCES reference_voices(id) ON DELETE SET NULL;
