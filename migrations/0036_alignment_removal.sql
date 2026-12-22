-- Immutable events survive book/media deletion. Only the inbox belongs to a user.
CREATE TABLE alignment_removals (
 id TEXT PRIMARY KEY,
 actor_id TEXT NOT NULL,
 owner_id TEXT NOT NULL,
 rendition_id TEXT NOT NULL UNIQUE,
 generation INTEGER NOT NULL,
 reason TEXT NOT NULL CHECK(reason IN ('decode_failed','audio_incomplete','content_mismatch','audio_missing')),
 created_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE removal_receipts (
 actor_id TEXT NOT NULL,
 key_hash BLOB NOT NULL,
 request_hash BLOB NOT NULL,
 removal_id TEXT NOT NULL UNIQUE REFERENCES alignment_removals(id),
 PRIMARY KEY(actor_id,key_hash)
) STRICT;

CREATE TABLE notifications (
 id TEXT PRIMARY KEY REFERENCES alignment_removals(id),
 owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 created_at_ms INTEGER NOT NULL,
 read_at_ms INTEGER,
 book_id TEXT NOT NULL,
 chapter_id TEXT NOT NULL,
 section_id TEXT NOT NULL,
 book_title TEXT NOT NULL,
 chapter_title TEXT NOT NULL,
 section_title TEXT NOT NULL,
 voice_display_name TEXT NOT NULL,
 generated_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX inbox ON notifications(owner_id,created_at_ms DESC,id DESC);
CREATE INDEX unread ON notifications(owner_id) WHERE read_at_ms IS NULL;

-- Pending iff queue rows exist. Restore already drops the entire transient queue.
ALTER TABLE file_deletions ADD COLUMN removal_id TEXT REFERENCES alignment_removals(id);
CREATE INDEX removal_cleanup ON file_deletions(removal_id) WHERE removal_id IS NOT NULL;
