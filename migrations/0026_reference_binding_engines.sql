-- NULL keeps pre-existing or unreported engine compatibility unknown.
ALTER TABLE reference_voice_bindings ADD COLUMN engines_json TEXT
  CHECK (engines_json IS NULL OR json_type(engines_json) = 'array');
