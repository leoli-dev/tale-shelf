CREATE TABLE user_preferences (
 user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
 prefs_json TEXT NOT NULL CHECK(json_valid(prefs_json)),
 version INTEGER NOT NULL DEFAULT 1,
 updated_at_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE bookmarks (
 id TEXT PRIMARY KEY,
 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
 section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
 revision_id TEXT NOT NULL REFERENCES section_revisions(id) ON DELETE CASCADE,
 char_offset INTEGER NOT NULL CHECK(char_offset >= 0),
 excerpt TEXT NOT NULL CHECK(length(excerpt) <= 120),
 note TEXT NOT NULL DEFAULT '' CHECK(length(note) <= 500),
 created_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX bookmarks_by_user ON bookmarks(user_id, created_at_ms DESC);
CREATE TABLE reading_progress (
 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
 section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
 revision_id TEXT NOT NULL REFERENCES section_revisions(id) ON DELETE CASCADE,
 char_offset INTEGER NOT NULL CHECK(char_offset >= 0),
 client_ts_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(user_id, book_id)
) STRICT;
