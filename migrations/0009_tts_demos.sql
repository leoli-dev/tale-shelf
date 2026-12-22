CREATE TABLE tts_demo_clips (
  id TEXT PRIMARY KEY,
  provider_id TEXT NOT NULL REFERENCES tts_providers(id) ON DELETE CASCADE,
  model_key TEXT NOT NULL,
  voice_key TEXT NOT NULL,
  options_json TEXT NOT NULL CHECK(json_valid(options_json)),
  options_sha256 TEXT NOT NULL,
  sample_lang TEXT NOT NULL CHECK(sample_lang IN ('zh','en','ja','ko','yue')),
  sample_sha256 TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('pending','ready','failed')),
  job_id TEXT REFERENCES tts_jobs(id) ON DELETE SET NULL,
  file_path TEXT UNIQUE,
  duration_ms INTEGER CHECK(duration_ms > 0),
  error_message TEXT,
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL,
  UNIQUE(provider_id,model_key,voice_key,options_sha256,sample_sha256)
) STRICT;
CREATE TRIGGER tts_demo_clips_file_deleted AFTER DELETE ON tts_demo_clips
WHEN old.file_path IS NOT NULL
BEGIN INSERT INTO file_deletions(rel_path,queued_at_ms) VALUES(old.file_path,CAST(unixepoch('subsec')*1000 AS INTEGER)); END;
ALTER TABLE tts_jobs ADD COLUMN demo_clip_id TEXT REFERENCES tts_demo_clips(id) ON DELETE CASCADE;
CREATE INDEX tts_jobs_demo_owner ON tts_jobs(owner_id,status) WHERE kind='demo';
CREATE TRIGGER tts_demo_job_status AFTER UPDATE OF status ON tts_jobs
WHEN new.kind='demo' AND new.status IN ('failed','canceled')
BEGIN
  UPDATE tts_demo_clips SET status='failed',error_message=coalesce(new.error_message,'试听生成已取消'),updated_at_ms=new.updated_at_ms
  WHERE id=new.demo_clip_id AND job_id=new.id;
END;
CREATE TRIGGER tts_demo_job_deleted BEFORE DELETE ON tts_jobs
WHEN old.kind='demo'
BEGIN
  UPDATE tts_demo_clips SET status='failed',error_message='试听任务已结束，请重试',updated_at_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
  WHERE id=old.demo_clip_id AND job_id=old.id AND status='pending';
END;
