CREATE TABLE books (
 id TEXT PRIMARY KEY,
 owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
 author TEXT NOT NULL DEFAULT '' CHECK(length(author) <= 200),
 cover_path TEXT UNIQUE, cover_updated_at_ms INTEGER,
 version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1), trashed_at_ms INTEGER,
 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX books_owner_list ON books(owner_id, trashed_at_ms, updated_at_ms DESC);
CREATE TABLE chapters (
 id TEXT PRIMARY KEY, book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
 position INTEGER NOT NULL CHECK(position >= 0),
 title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
 version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1),
 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
 UNIQUE(book_id, position)
) STRICT;
CREATE TABLE sections (
 id TEXT PRIMARY KEY, chapter_id TEXT NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
 position INTEGER NOT NULL CHECK(position >= 0),
 title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
 current_revision_id TEXT NOT NULL REFERENCES section_revisions(id) DEFERRABLE INITIALLY DEFERRED,
 version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1),
 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
 UNIQUE(chapter_id, position)
) STRICT;
CREATE TABLE section_revisions (
 id TEXT PRIMARY KEY, section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
 number INTEGER NOT NULL CHECK(number >= 1), text TEXT NOT NULL,
 char_count INTEGER NOT NULL CHECK(char_count BETWEEN 0 AND 500000),
 sha256 TEXT NOT NULL CHECK(length(sha256) = 64),
 origin TEXT NOT NULL CHECK(origin IN ('import_txt','paste','edit','restore')),
 source_name TEXT, source_encoding TEXT, restored_from_revision_id TEXT,
 created_by TEXT NOT NULL REFERENCES users(id), created_at_ms INTEGER NOT NULL,
 UNIQUE(section_id, number)
) STRICT;
CREATE INDEX section_revisions_by_section ON section_revisions(section_id, number DESC);
CREATE TRIGGER books_cover_deleted AFTER DELETE ON books
WHEN old.cover_path IS NOT NULL BEGIN
 INSERT INTO file_deletions(rel_path, queued_at_ms) VALUES(old.cover_path, CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER books_cover_replaced AFTER UPDATE OF cover_path ON books
WHEN old.cover_path IS NOT NULL AND old.cover_path IS NOT new.cover_path BEGIN
 INSERT INTO file_deletions(rel_path, queued_at_ms) VALUES(old.cover_path, CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
