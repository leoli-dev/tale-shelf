ALTER TABLE sections ADD COLUMN selected_rendition_id TEXT REFERENCES audio_renditions(id) ON DELETE SET NULL;

CREATE TABLE book_tts_defaults (
  book_id TEXT PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
  model_id TEXT REFERENCES tts_models(id) ON DELETE SET NULL,
  voice_key TEXT,
  options_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(options_json)),
  updated_at_ms INTEGER NOT NULL
) STRICT;
