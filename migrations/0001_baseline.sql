CREATE TABLE users (
 id TEXT PRIMARY KEY, username TEXT NOT NULL, username_normalized TEXT NOT NULL UNIQUE,
 display_name TEXT NOT NULL, password_hash TEXT NOT NULL,
 role TEXT NOT NULL CHECK(role IN ('admin','user')),
 active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0,1)),
 must_change_password INTEGER NOT NULL DEFAULT 0 CHECK(must_change_password IN (0,1)),
 version INTEGER NOT NULL DEFAULT 1 CHECK(version>0),
 auth_version INTEGER NOT NULL DEFAULT 1 CHECK(auth_version>0),
 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE auth_sessions (
 id TEXT PRIMARY KEY, user_id TEXT REFERENCES users(id),
 token_hash BLOB NOT NULL UNIQUE CHECK(length(token_hash)=32),
 csrf_hash BLOB NOT NULL CHECK(length(csrf_hash)=32), auth_version INTEGER,
 created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL, revoked_at_ms INTEGER,
 CHECK(expires_at_ms>created_at_ms), CHECK(user_id IS NULL OR auth_version IS NOT NULL)
) STRICT;
CREATE INDEX auth_sessions_user_expiry ON auth_sessions(user_id,expires_at_ms);
CREATE TABLE file_deletions (
 id INTEGER PRIMARY KEY,
 rel_path TEXT NOT NULL CHECK(substr(rel_path,1,1) <> '/' AND instr(rel_path,'..') = 0),
 queued_at_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE idempotency_keys (
 user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
 key TEXT NOT NULL CHECK(length(key) BETWEEN 8 AND 128),
 request_sha256 TEXT NOT NULL CHECK(length(request_sha256) = 64),
 response_status INTEGER NOT NULL, response_body TEXT NOT NULL,
 created_at_ms INTEGER NOT NULL, PRIMARY KEY(user_id, key)
) STRICT;
