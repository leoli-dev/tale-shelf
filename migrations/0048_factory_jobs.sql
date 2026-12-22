-- One owner-visible queue entry, one immutable source, possibly several
-- user-authorized attempts. Never store a token, WAV or transcript here.
CREATE TABLE tts_factory_jobs (
    job_id TEXT PRIMARY KEY REFERENCES tts_jobs(id) ON DELETE CASCADE,
    owner_id TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    provider_version INTEGER NOT NULL,
    model_id TEXT NOT NULL,
    model_key TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    reference_version INTEGER NOT NULL,
    reference_hash TEXT NOT NULL,
    origin TEXT NOT NULL,
    ca_sha256 TEXT NOT NULL,
    text_sha256 TEXT NOT NULL,
    config_sha256 TEXT NOT NULL,
    options TEXT NOT NULL CHECK(json_valid(options)),
    readings TEXT NOT NULL CHECK(json_valid(readings)),
    breaks TEXT NOT NULL CHECK(json_valid(breaks))
) STRICT;
CREATE INDEX factory_provider ON tts_factory_jobs(provider_id);
CREATE INDEX factory_reference ON tts_factory_jobs(reference_id);

CREATE TABLE tts_factory_attempts (
    task_id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES tts_factory_jobs(job_id) ON DELETE CASCADE,
    attempt_no INTEGER NOT NULL CHECK(attempt_no>0),
    current INTEGER NOT NULL DEFAULT 1 CHECK(current IN (0,1)),
    retry_of TEXT,
    phase TEXT NOT NULL DEFAULT 'pending' CHECK(phase IN
      ('pending','uncertain','resend','poll','ready','reusable','rejected','retired','conflict','restored')),
    expected_sha256 TEXT,
    request_sha256 TEXT CHECK(request_sha256 IS NULL OR request_sha256=expected_sha256),
    remote_phase TEXT,
    failure_code TEXT,
    failure_preview TEXT CHECK(failure_preview IS NULL OR (json_valid(failure_preview) AND length(failure_preview)<=8192)),
    percent INTEGER NOT NULL DEFAULT 0 CHECK(percent BETWEEN 0 AND 100),
    resource_id TEXT,
    reuse_until_ms INTEGER,
    failures INTEGER NOT NULL DEFAULT 0,
    dispatch INTEGER NOT NULL DEFAULT 0,
    CHECK(phase NOT IN ('poll','ready','reusable') OR request_sha256 IS NOT NULL),
    CHECK(phase!='ready' OR resource_id IS NOT NULL)
) STRICT;
CREATE UNIQUE INDEX factory_current ON tts_factory_attempts(job_id) WHERE current=1;
CREATE UNIQUE INDEX factory_attempts_job ON tts_factory_attempts(job_id,attempt_no);

-- This outbox must survive every owner/book/history cascade. Its only
-- dependency is the original target, protected by provider edit/remove.
CREATE TABLE tts_factory_deletions (
    task_id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL,
    origin TEXT NOT NULL,
    ca_sha256 TEXT NOT NULL,
    expected_sha256 TEXT NOT NULL,
    holds_slot INTEGER NOT NULL,
    due_ms INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX factory_deletions_due ON tts_factory_deletions(due_ms);

CREATE VIEW tts_factory_live AS
 SELECT f.job_id,f.owner_id,f.provider_id,f.provider_version,f.model_id,f.reference_id,f.origin,f.ca_sha256,
        a.task_id,a.phase FROM tts_factory_jobs f JOIN tts_factory_attempts a USING(job_id)
 WHERE a.phase NOT IN ('retired','conflict','rejected','restored');

CREATE TRIGGER factory_retire AFTER UPDATE OF phase ON tts_factory_attempts
WHEN NEW.phase='retired' AND OLD.phase IN ('uncertain','resend','poll','ready','reusable')
BEGIN
 INSERT INTO tts_factory_deletions(task_id,provider_id,origin,ca_sha256,expected_sha256,holds_slot)
 SELECT OLD.task_id,provider_id,origin,ca_sha256,OLD.expected_sha256,
        OLD.phase IN ('uncertain','resend','poll') AND NEW.remote_phase IS NOT 'failed'
 FROM tts_factory_jobs
 WHERE job_id=OLD.job_id;
END;

CREATE TRIGGER factory_forget BEFORE DELETE ON tts_jobs BEGIN
 UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=OLD.id
 AND phase NOT IN ('retired','conflict','restored');
END;
CREATE TRIGGER factory_cancel AFTER UPDATE OF status,control ON tts_jobs
WHEN NEW.status='canceled' OR NEW.control='cancel' BEGIN
 UPDATE tts_factory_attempts SET phase='retired' WHERE job_id=NEW.id
 AND phase NOT IN ('retired','conflict','restored');
END;

-- Revoke in the same write as the destructive action. This also fences a
-- late worker, even if the account/grant is immediately re-enabled.
CREATE TRIGGER factory_revoke INSTEAD OF DELETE ON tts_factory_live BEGIN
 UPDATE tts_jobs SET status='canceled',control=NULL,lease_owner=NULL,lease_expires_at_ms=NULL,
    finished_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER),
    updated_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER),next_attempt_at_ms=NULL
 WHERE id=OLD.job_id AND status NOT IN ('canceled','completed');
END;
CREATE TRIGGER factory_disable AFTER UPDATE OF active ON users WHEN NOT NEW.active BEGIN
 DELETE FROM tts_factory_live WHERE owner_id=NEW.id;
END;
CREATE TRIGGER factory_trash AFTER UPDATE OF trashed_at_ms,owner_id ON books
WHEN NEW.trashed_at_ms IS NOT NULL OR NEW.owner_id<>OLD.owner_id BEGIN
 DELETE FROM tts_factory_live WHERE job_id IN (SELECT id FROM tts_jobs WHERE book_id=NEW.id);
END;
CREATE TRIGGER factory_voice_delete BEFORE DELETE ON reference_voices BEGIN
 DELETE FROM tts_factory_live WHERE reference_id=OLD.id;
END;
CREATE TRIGGER factory_revision_edit AFTER UPDATE OF text,section_id ON section_revisions
WHEN OLD.text<>NEW.text OR OLD.section_id<>NEW.section_id BEGIN
 DELETE FROM tts_factory_live WHERE job_id IN (SELECT id FROM tts_jobs WHERE section_revision_id=OLD.id);
END;
CREATE TRIGGER factory_voice_edit AFTER UPDATE OF version,file_sha256,transcript,language,owner_id ON reference_voices
WHEN NEW.version<>OLD.version OR NEW.file_sha256<>OLD.file_sha256 OR NEW.transcript<>OLD.transcript
 OR NEW.language<>OLD.language OR NEW.owner_id<>OLD.owner_id BEGIN
 DELETE FROM tts_factory_live WHERE reference_id=OLD.id;
END;
CREATE TRIGGER factory_model_edit AFTER UPDATE OF clone_enabled ON tts_models
WHEN NEW.clone_enabled IS NOT 1 BEGIN
 DELETE FROM tts_factory_live WHERE model_id=OLD.id;
END;
CREATE TRIGGER factory_model_delete BEFORE DELETE ON tts_models BEGIN
 DELETE FROM tts_factory_live WHERE model_id=OLD.id;
END;
CREATE TRIGGER factory_provider_edit AFTER UPDATE OF version,enabled ON tts_providers
WHEN OLD.kind='factory' BEGIN
 DELETE FROM tts_factory_live WHERE provider_id=OLD.id AND (NOT NEW.enabled OR provider_version<>NEW.version);
END;

-- Rechecking this view never consults the current revision pointer: edits
-- advance that pointer while an earlier recording remains valid.
CREATE VIEW tts_factory_authorized AS
 SELECT f.job_id FROM tts_factory_jobs f
 JOIN tts_jobs j ON j.id=f.job_id AND j.owner_id=f.owner_id AND j.kind='section'
    AND j.check_source IS NULL AND j.voice_key='' AND j.model_key=f.model_key
    AND j.provider_id=f.provider_id AND j.section_revision_id=f.revision_id
    AND j.reference_voice_id=f.reference_id AND j.reference_version=f.reference_version
 JOIN users u ON u.id=f.owner_id AND u.active
 JOIN books b ON b.id=j.book_id AND b.owner_id=f.owner_id AND b.trashed_at_ms IS NULL
 JOIN chapters c ON c.book_id=b.id
 JOIN sections s ON s.chapter_id=c.id AND s.id=j.section_id
 JOIN section_revisions r ON r.id=f.revision_id AND r.section_id=s.id
 JOIN tts_providers p ON p.id=f.provider_id AND p.version=f.provider_version
    AND p.kind='factory' AND p.enabled AND p.secret_envelope IS NOT NULL AND p.base_url=f.origin
 JOIN tts_models m ON m.id=f.model_id AND m.provider_id=p.id AND m.model_key=f.model_key
    AND m.present AND m.clone_enabled=1
 JOIN reference_voices v ON v.id=f.reference_id AND v.owner_id=f.owner_id AND v.version=f.reference_version;
