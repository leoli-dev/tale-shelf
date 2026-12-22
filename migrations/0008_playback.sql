CREATE TABLE playback_progress (
 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 rendition_id TEXT NOT NULL REFERENCES audio_renditions(id) ON DELETE CASCADE,
 position_ms INTEGER NOT NULL CHECK(position_ms >= 0),
 duration_ms INTEGER NOT NULL CHECK(duration_ms > 0),
 completed INTEGER NOT NULL DEFAULT 0 CHECK(completed IN (0,1)),
 client_ts_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(user_id, rendition_id)
) STRICT;
CREATE TABLE listening_state (
 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
 section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
 rendition_id TEXT NOT NULL REFERENCES audio_renditions(id) ON DELETE CASCADE,
 position_ms INTEGER NOT NULL,
 client_ts_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(user_id, book_id)
) STRICT;
