-- Factory 0.6 retains approved takes for at most 24 hours. Its absolute
-- deadline caps new submissions. Allow a full window from the first local
-- observation of failure before automatic cleanup, even across a restart.
ALTER TABLE tts_factory_attempts ADD COLUMN reclaim_after_ms INTEGER;
UPDATE tts_factory_attempts
   SET reclaim_after_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)+86400000
 WHERE phase='reusable';
