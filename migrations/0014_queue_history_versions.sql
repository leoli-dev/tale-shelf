-- A terminal-history revision avoids scanning and hashing every retained row on
-- each facet poll. Only history-visible metadata invalidates admitted pages.
CREATE TABLE queue_history_versions (
 owner_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
 version INTEGER NOT NULL DEFAULT 0 CHECK(version>=0)
) STRICT;
INSERT INTO queue_history_versions(owner_id,version) SELECT id,0 FROM users;
CREATE INDEX tts_jobs_owner_history ON tts_jobs(owner_id,kind,status,finished_at_ms,id);
CREATE INDEX tts_jobs_book_history ON tts_jobs(book_id,kind,status);
CREATE TRIGGER queue_history_job_insert AFTER INSERT ON tts_jobs
WHEN NEW.kind='section' AND NEW.status IN ('completed','failed') BEGIN
 INSERT INTO queue_history_versions(owner_id,version) SELECT id,1 FROM users WHERE id=NEW.owner_id
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;
CREATE TRIGGER queue_history_job_update AFTER UPDATE ON tts_jobs
WHEN (OLD.kind='section' OR NEW.kind='section') AND (OLD.status IN ('completed','failed') OR NEW.status IN ('completed','failed'))
 AND (OLD.status IS NOT NEW.status OR OLD.kind IS NOT NEW.kind OR OLD.owner_id IS NOT NEW.owner_id OR OLD.finished_at_ms IS NOT NEW.finished_at_ms OR OLD.section_id IS NOT NEW.section_id OR OLD.book_id IS NOT NEW.book_id OR OLD.result_rendition_id IS NOT NEW.result_rendition_id OR OLD.error_code IS NOT NEW.error_code OR OLD.error_message IS NOT NEW.error_message) BEGIN
 INSERT INTO queue_history_versions(owner_id,version) SELECT id,1 FROM users WHERE id IN (OLD.owner_id,NEW.owner_id)
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;
CREATE TRIGGER queue_history_job_delete AFTER DELETE ON tts_jobs
WHEN OLD.kind='section' AND OLD.status IN ('completed','failed') BEGIN
 INSERT INTO queue_history_versions(owner_id,version) SELECT id,1 FROM users WHERE id=OLD.owner_id
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;
CREATE TRIGGER queue_history_section_update AFTER UPDATE OF chapter_id,position,title ON sections
WHEN OLD.chapter_id IS NOT NEW.chapter_id OR OLD.position IS NOT NEW.position OR OLD.title IS NOT NEW.title BEGIN
 INSERT INTO queue_history_versions(owner_id,version)
 SELECT DISTINCT j.owner_id,1 FROM tts_jobs j JOIN users u ON u.id=j.owner_id
 WHERE j.section_id=NEW.id AND j.kind='section' AND j.status IN ('completed','failed')
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;
CREATE TRIGGER queue_history_chapter_update AFTER UPDATE OF book_id,position,title ON chapters
WHEN OLD.book_id IS NOT NEW.book_id OR OLD.position IS NOT NEW.position OR OLD.title IS NOT NEW.title BEGIN
 INSERT INTO queue_history_versions(owner_id,version)
 SELECT DISTINCT j.owner_id,1 FROM sections s JOIN tts_jobs j ON j.section_id=s.id JOIN users u ON u.id=j.owner_id
 WHERE s.chapter_id=NEW.id AND j.kind='section' AND j.status IN ('completed','failed')
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;
CREATE TRIGGER queue_history_book_update AFTER UPDATE OF owner_id,title,cover_updated_at_ms,trashed_at_ms ON books
WHEN OLD.owner_id IS NOT NEW.owner_id OR OLD.title IS NOT NEW.title OR OLD.cover_updated_at_ms IS NOT NEW.cover_updated_at_ms OR OLD.trashed_at_ms IS NOT NEW.trashed_at_ms BEGIN
 INSERT INTO queue_history_versions(owner_id,version)
 SELECT u.id,1 FROM users u WHERE u.id IN (OLD.owner_id,NEW.owner_id)
 AND EXISTS(SELECT 1 FROM tts_jobs j WHERE j.book_id=NEW.id AND j.owner_id=u.id AND j.kind='section' AND j.status IN ('completed','failed'))
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER queue_history_rendition_delete AFTER DELETE ON audio_renditions BEGIN
 INSERT INTO queue_history_versions(owner_id,version)
 SELECT DISTINCT j.owner_id,1 FROM tts_jobs j JOIN users u ON u.id=j.owner_id
 WHERE j.result_rendition_id=OLD.id AND j.kind='section' AND j.status IN ('completed','failed')
 ON CONFLICT(owner_id) DO UPDATE SET version=version+1;
END;
