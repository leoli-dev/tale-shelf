ALTER TABLE tts_batches ADD COLUMN admission_state TEXT NOT NULL DEFAULT 'committed'
  CHECK (admission_state IN ('admitting', 'committed', 'canceled'));
ALTER TABLE tts_batches ADD COLUMN control_intent TEXT
  CHECK (control_intent IN ('pause', 'cancel'));
ALTER TABLE tts_batches ADD COLUMN idempotency_key TEXT;
ALTER TABLE tts_batches ADD COLUMN request_sha256 TEXT;
ALTER TABLE tts_batches ADD COLUMN base_label TEXT;
ALTER TABLE tts_batches ADD COLUMN frozen_plan_json TEXT;
ALTER TABLE tts_batches ADD COLUMN plan_cursor INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_batches ADD COLUMN next_ordinal INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_batches ADD COLUMN skipped_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_batches ADD COLUMN already_queued_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_batches ADD COLUMN chunks_committed INTEGER NOT NULL DEFAULT 1;
ALTER TABLE tts_batches ADD COLUMN reserved_rank_start INTEGER;
ALTER TABLE tts_batches ADD COLUMN reserved_rank_end INTEGER;
ALTER TABLE tts_batches ADD COLUMN control_epoch INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tts_batches ADD COLUMN pending_control TEXT
  CHECK (pending_control IN ('pause', 'resume', 'cancel', 'retry'));
ALTER TABLE tts_batches ADD COLUMN pending_control_ord INTEGER NOT NULL DEFAULT -1;
ALTER TABLE tts_batches ADD COLUMN pending_control_job_id TEXT NOT NULL DEFAULT '';
ALTER TABLE tts_batches ADD COLUMN updated_at_ms INTEGER;

CREATE UNIQUE INDEX tts_batches_owner_idem
  ON tts_batches(owner_id, idempotency_key)
  WHERE idempotency_key IS NOT NULL;

CREATE INDEX tts_batches_owner_book_admitting
  ON tts_batches(owner_id, book_id)
  WHERE admission_state = 'admitting';

CREATE INDEX tts_batches_pending_control
  ON tts_batches(id)
  WHERE pending_control IS NOT NULL;

CREATE INDEX tts_jobs_batch_section
  ON tts_jobs(batch_id, section_id)
  WHERE batch_id IS NOT NULL;
