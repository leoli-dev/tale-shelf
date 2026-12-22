-- Never change a job already approved by the owner. Fast jobs use the
-- existing-only completion grant and local checks on the first pass.
ALTER TABLE tts_auto_jobs ADD COLUMN quick INTEGER NOT NULL DEFAULT 0
    CHECK(quick IN (0,1) AND (quick=0 OR (profile_id='site-workflow' AND finish_mode IS 'best')));

-- Count reservations once, even when a grant is later withdrawn or the
-- worker returns unusable takes for review. Do not count manual retakes.
ALTER TABLE tts_auto_jobs ADD COLUMN finish_tts INTEGER NOT NULL DEFAULT 0 CHECK(finish_tts>=0);
ALTER TABLE tts_auto_jobs ADD COLUMN comparisons INTEGER NOT NULL DEFAULT 0 CHECK(comparisons>=0);
UPDATE tts_auto_jobs AS a SET
 finish_tts=(SELECT count(*) FROM tts_finish_parts f JOIN tts_auto_calls t
             ON t.job_id=f.job_id AND t.ordinal=f.ordinal
             WHERE f.job_id=a.job_id AND t.kind='synthesis'
               AND t.attempt>=f.first_try AND t.attempt<f.first_try+f.tries),
 comparisons=(SELECT count(*) FROM tts_finish_parts f
              WHERE f.job_id=a.job_id AND f.comparison_hash IS NOT NULL);

CREATE TRIGGER count_finish_synthesis AFTER INSERT ON tts_auto_calls
WHEN NEW.kind='synthesis' AND NEW.attempt>=3
 AND EXISTS(SELECT 1 FROM tts_finish_parts f WHERE f.job_id=NEW.job_id AND f.ordinal=NEW.ordinal
            AND NEW.attempt>=f.first_try AND NEW.attempt<f.first_try+f.tries)
BEGIN
 UPDATE tts_auto_jobs SET finish_tts=finish_tts+1 WHERE job_id=NEW.job_id;
END;

CREATE TRIGGER count_finish_comparison AFTER UPDATE OF comparison_hash ON tts_finish_parts
WHEN OLD.comparison_hash IS NULL AND NEW.comparison_hash IS NOT NULL
BEGIN
 UPDATE tts_auto_jobs SET comparisons=comparisons+1 WHERE job_id=NEW.job_id;
END;
