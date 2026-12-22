-- Only administrator-managed connections. Suggestions and provider responses are ephemeral.
CREATE TABLE reading_models (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    model TEXT NOT NULL,
    max_output_tokens INTEGER NOT NULL CHECK (max_output_tokens BETWEEN 128 AND 8192),
    timeout_seconds INTEGER NOT NULL CHECK (timeout_seconds BETWEEN 5 AND 300),
    secret_envelope BLOB,
    enabled INTEGER NOT NULL CHECK (enabled IN (0,1)),
    shared INTEGER NOT NULL CHECK (shared IN (0,1)),
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    CHECK (enabled = 0 OR secret_envelope IS NOT NULL),
    CHECK (shared = 0 OR enabled = 1)
);
