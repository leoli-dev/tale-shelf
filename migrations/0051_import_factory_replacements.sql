-- NULL distinguishes ready files staged before this migration. Their original
-- decoded text is still available for review until the import is committed.
ALTER TABLE import_files ADD COLUMN factory_replacement_count INTEGER
    CHECK (factory_replacement_count BETWEEN 0 AND 500000);
