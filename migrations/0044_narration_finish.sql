-- Existing and legacy grants keep their old stop-for-review behaviour.
-- Only the owner can opt into finishing an unresolved recording.
ALTER TABLE tts_auto_jobs ADD COLUMN finish_mode TEXT
    CHECK(finish_mode IN ('best','local','text'));

-- One immutable grant per unresolved part. Attempts 3..5 share the existing
-- owner-authorized retake slots. An empty range means no new synthesis.
CREATE TABLE tts_finish_parts (
    job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 0 AND 511),
    first_try INTEGER NOT NULL CHECK(first_try BETWEEN 3 AND 6),
    tries INTEGER NOT NULL CHECK(tries BETWEEN 0 AND 2 AND first_try+tries<=6),
    -- One optional text comparison of the retained evidence. Reserve first
    -- so a restart cannot bill a second comparison on a lost response.
    use_text INTEGER NOT NULL CHECK(use_text IN (0,1)),
    comparison_hash TEXT CHECK(comparison_hash IS NULL OR (use_text AND length(comparison_hash)=64)),
    winner INTEGER CHECK(winner IS NULL OR (comparison_hash IS NOT NULL AND winner BETWEEN 0 AND 5)),
    PRIMARY KEY(job_id,ordinal)
) STRICT;
