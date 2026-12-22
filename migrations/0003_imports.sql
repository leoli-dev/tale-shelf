CREATE TABLE imports (
 id TEXT PRIMARY KEY,
 owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 target_book_id TEXT REFERENCES books(id) ON DELETE CASCADE,
 book_title TEXT CHECK(book_title IS NULL OR length(book_title) BETWEEN 1 AND 200),
 book_author TEXT NOT NULL DEFAULT '',
 status TEXT NOT NULL CHECK(status IN ('uploading','committed')),
 committed_book_id TEXT,
 file_count INTEGER NOT NULL,
 total_bytes INTEGER NOT NULL,
 created_at_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 CHECK((target_book_id IS NULL) <> (book_title IS NULL))
) STRICT;
CREATE INDEX imports_owner_status ON imports(owner_id,status,created_at_ms DESC,id DESC);
CREATE TABLE import_chapters (
 import_id TEXT NOT NULL REFERENCES imports(id) ON DELETE CASCADE,
 idx INTEGER NOT NULL CHECK(idx >= 0),
 title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
 PRIMARY KEY(import_id,idx)
) STRICT;
CREATE TABLE import_files (
 import_id TEXT NOT NULL REFERENCES imports(id) ON DELETE CASCADE,
 idx INTEGER NOT NULL CHECK(idx >= 0),
 chapter_idx INTEGER NOT NULL,
 position INTEGER NOT NULL CHECK(position >= 0),
 rel_path TEXT NOT NULL,
 title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
 byte_size INTEGER NOT NULL CHECK(byte_size BETWEEN 1 AND 5242880),
 sha256 TEXT NOT NULL CHECK(length(sha256)=64),
 requested_encoding TEXT NOT NULL DEFAULT 'auto',
 status TEXT NOT NULL CHECK(status IN ('pending','ready','needs_encoding','failed')),
 encoding TEXT,
 text TEXT,
 char_count INTEGER,
 error_code TEXT,
 candidates_json TEXT,
 PRIMARY KEY(import_id,idx),
 FOREIGN KEY(import_id,chapter_idx) REFERENCES import_chapters(import_id,idx),
 UNIQUE(import_id,chapter_idx,position)
) STRICT;
-- Each manifest row owns its deterministic raw path even before upload. Queueing
-- an absent file is safe and covers rollback/crash after rename, before row update.
CREATE TRIGGER import_file_deleted AFTER DELETE ON import_files BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms)
 VALUES('tmp/imports/' || old.import_id || '/' || old.idx,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER import_committed AFTER UPDATE OF status ON imports
WHEN old.status='uploading' AND new.status='committed' BEGIN
 INSERT INTO file_deletions(rel_path,queued_at_ms)
 SELECT 'tmp/imports/' || import_id || '/' || idx,CAST(unixepoch('subsec')*1000 AS INTEGER)
 FROM import_files WHERE import_id=new.id;
END;
