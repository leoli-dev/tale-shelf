CREATE TABLE stt_settings (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1)),
 endpoint_url TEXT NOT NULL DEFAULT '',
 model TEXT NOT NULL DEFAULT '',
 secret_envelope BLOB,
 segment_max_seconds INTEGER NOT NULL DEFAULT 30 CHECK(segment_max_seconds BETWEEN 10 AND 300),
 timeout_seconds INTEGER NOT NULL DEFAULT 300 CHECK(timeout_seconds BETWEEN 15 AND 1800),
 health_status TEXT NOT NULL DEFAULT 'unknown' CHECK(health_status IN ('unknown','ok','offline','auth_failed','error')),
 last_checked_at_ms INTEGER,
 last_latency_ms INTEGER,
 version INTEGER NOT NULL DEFAULT 1 CHECK(version>=1),
 updated_at_ms INTEGER NOT NULL
) STRICT;
INSERT INTO stt_settings(singleton,updated_at_ms) VALUES(1,0);
ALTER TABLE rendition_alignments ADD COLUMN stt_version INTEGER;
ALTER TABLE rendition_alignments ADD COLUMN suspend_count INTEGER NOT NULL DEFAULT 0;
