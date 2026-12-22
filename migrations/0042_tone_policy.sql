-- Existing jobs keep the strict checks that were active at enrollment.
ALTER TABLE tts_auto_jobs ADD COLUMN tone_policy TEXT NOT NULL DEFAULT 'strict'
    CHECK(tone_policy IN ('lenient','strict'));

-- Enabling cloud review must never silently opt in existing jobs.
ALTER TABLE tts_auto_jobs ADD COLUMN listen_allowed INTEGER NOT NULL DEFAULT 0
    CHECK(listen_allowed IN (0,1));
UPDATE tts_auto_jobs SET listen_allowed=1
WHERE profile_id='site-workflow' AND EXISTS (
    SELECT 1 FROM speech_workflow WHERE settings->>'listen'!='off'
        AND profile_version BETWEEN valid_from AND version
);

-- A new grant must see the updated policy. Existing grants and held recordings
-- remain valid because the change does not replace a service or a permission.
UPDATE speech_workflow
SET settings=json_set(settings,'$.tone_policy','lenient'), version=version+1;

-- Explicit owner consent for already held takes. Each row pins the last
-- append-only attempt. An unresolved set cannot be sent again on replay.
CREATE TABLE tts_review_listens (
    job_id TEXT NOT NULL REFERENCES tts_auto_jobs(job_id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 0 AND 127),
    last_attempt INTEGER NOT NULL CHECK(last_attempt BETWEEN 0 AND 5),
    workflow_version INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('pending','selected','unavailable','blocked','undecided','interrupted')),
    PRIMARY KEY(job_id,ordinal)
) STRICT;
