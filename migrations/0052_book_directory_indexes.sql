-- A directory needs the revision number and length, not the pages holding
-- each revision's full text. Cover both join keys and the projected fields.
CREATE INDEX section_revisions_directory
    ON section_revisions(id, section_id, number, char_count);

-- A section may have no jobs even when its owner has a large queue history.
CREATE INDEX tts_jobs_directory ON tts_jobs(section_id, owner_id, status);
