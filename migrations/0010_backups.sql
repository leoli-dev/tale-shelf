CREATE TABLE backups (
 id TEXT PRIMARY KEY,
 status TEXT NOT NULL CHECK(status IN ('queued','running','ready','failed')),
 file_name TEXT UNIQUE,
 byte_size INTEGER,
 sha256 TEXT,
 error_message TEXT,
 requested_by TEXT REFERENCES users(id) ON DELETE SET NULL,
 created_at_ms INTEGER NOT NULL,
 finished_at_ms INTEGER
) STRICT;
CREATE UNIQUE INDEX backups_one_active ON backups((1)) WHERE status IN ('queued','running');
CREATE TABLE system_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL CHECK(json_valid(value_json))) STRICT;
INSERT INTO system_settings VALUES ('backup_keep_count','7');
INSERT INTO system_settings VALUES ('backup_delete_queue','[]');
