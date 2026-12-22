-- Connections and the site-wide policy have different lifetimes. Preserve
-- credential IDs (they are authenticated data for the existing key envelopes).
ALTER TABLE reading_models RENAME TO prior_reading_models;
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
    repair_limit INTEGER NOT NULL DEFAULT 0 CHECK(repair_limit BETWEEN 0 AND 6),
    service TEXT NOT NULL DEFAULT 'openai' CHECK(service IN ('openai','deepseek','local','hanziflow','archived')),
    base_url TEXT NOT NULL DEFAULT 'https://api.openai.com/v1',
    CHECK (enabled = 0 OR service='hanziflow' OR secret_envelope IS NOT NULL),
    CHECK (shared = 0 OR enabled = 1)
);
INSERT INTO reading_models(id,name,model,max_output_tokens,timeout_seconds,secret_envelope,enabled,shared,version,repair_limit)
 SELECT id,name,model,max_output_tokens,timeout_seconds,secret_envelope,enabled,shared,version,repair_limit FROM prior_reading_models;
DROP TABLE prior_reading_models;
UPDATE reading_models SET service='archived',enabled=0,shared=0
WHERE id NOT IN (SELECT id FROM reading_models ORDER BY enabled DESC,shared DESC,repair_limit DESC,name,id LIMIT 1);
-- A pre-upgrade grant must not continue paid listening after migration.
UPDATE reading_models SET repair_limit=0,version=version+1;
CREATE UNIQUE INDEX speech_service_once ON reading_models(service) WHERE service!='archived';

CREATE TABLE speech_workflow (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 version INTEGER NOT NULL DEFAULT 1,
 valid_from INTEGER NOT NULL DEFAULT 1,
 settings TEXT NOT NULL CHECK(json_valid(settings))
) STRICT;
INSERT INTO speech_workflow(singleton,settings)
 SELECT 1,json_object('mode','disabled','limit',2,'listen','off',
 'segment',json((SELECT json_object('service','openai','model',model) FROM reading_models WHERE service='openai' AND enabled)),
 'annotate',json((SELECT json_object('service','openai','model',model) FROM reading_models WHERE service='openai' AND enabled)),
 'analyze',NULL,'transcribe',json(CASE WHEN enabled AND generation_quality THEN 'true' ELSE 'false' END),
 'tones',json('false'),'acoustic',json('true'),'retake',json('true'))
 FROM stt_settings;
-- The original row remains the local STT connection, including reference-voice
-- transcription. Empty model overrides follow the configured local model.
ALTER TABLE stt_settings ADD COLUMN routes TEXT NOT NULL DEFAULT
 '{"alignment":{"service":"local","model":""},"manual":{"service":"local","model":""},"automatic":{"service":"local","model":""}}'
 CHECK(json_valid(routes));

CREATE VIEW speech_stt AS
 SELECT s.singleton,r.key AS purpose,s.version,s.generation_quality,
   r.value->>'service' AS service,
   CASE WHEN r.value->>'service'='openai' THEN coalesce(p.enabled AND p.shared,0) ELSE s.enabled END AS enabled,
   CASE WHEN r.value->>'service'='openai' THEN 'https://api.openai.com/v1/audio/transcriptions' ELSE s.endpoint_url END AS endpoint_url,
   CASE WHEN r.value->>'service'='openai' THEN 'unknown' ELSE s.health_status END AS health_status,
   coalesce(nullif(r.value->>'model',''),s.model) AS model,
   CASE WHEN r.value->>'service'='openai' THEN p.secret_envelope ELSE s.secret_envelope END AS secret_envelope,
   CASE WHEN r.value->>'service'='openai' THEN p.id END AS credential_id
 FROM stt_settings s JOIN json_each(s.routes) r LEFT JOIN reading_models p ON p.service='openai';
CREATE VIEW alignment_stt AS SELECT * FROM speech_stt WHERE purpose='alignment';
CREATE VIEW manual_stt AS SELECT * FROM speech_stt WHERE purpose='manual';

-- The editor sees every change. In-flight grants only stop when an
-- actual dependency changes, including a key replaced at the same URL.
CREATE VIEW workflow_connections AS
 SELECT json_extract(settings,'$.'||key||'.service') AS service FROM speech_workflow,json_each(settings)
  WHERE key IN ('segment','annotate','analyze') AND type='object'
 UNION SELECT 'hanziflow' FROM speech_workflow WHERE settings->>'tones'
 UNION SELECT 'openai' FROM speech_workflow WHERE settings->>'listen'!='off'
 UNION SELECT s.routes->>'$.automatic.service' FROM speech_workflow w,stt_settings s
  WHERE w.settings->>'transcribe' AND s.routes->>'$.automatic.service'='openai';

CREATE TRIGGER stt_workflow_version AFTER UPDATE OF version ON stt_settings
 WHEN old.version!=new.version BEGIN
 UPDATE speech_workflow SET version=version+1,
 valid_from=CASE WHEN settings->>'transcribe' AND (
    old.routes->>'automatic' IS NOT new.routes->>'automatic'
    OR old.generation_quality!=new.generation_quality
    OR old.timeout_seconds!=new.timeout_seconds
    OR (new.routes->>'$.automatic.service'='local' AND (
      old.endpoint_url!=new.endpoint_url OR old.enabled!=new.enabled
      OR old.model!=new.model OR old.secret_envelope IS NOT new.secret_envelope
    ))
 ) THEN version+1 ELSE valid_from END;
END;
CREATE TRIGGER connection_created AFTER INSERT ON reading_models BEGIN
 UPDATE speech_workflow SET version=version+1,valid_from=CASE
   WHEN new.service IN (SELECT service FROM workflow_connections) THEN version+1 ELSE valid_from END;
 UPDATE stt_settings SET version=version+1 WHERE new.service='openai' AND EXISTS(SELECT 1 FROM json_each(routes) WHERE value->>'service'='openai');
END;
CREATE TRIGGER connection_changed AFTER UPDATE OF version ON reading_models WHEN new.version!=old.version BEGIN
 UPDATE speech_workflow SET version=version+1,valid_from=CASE
   WHEN new.service IN (SELECT service FROM workflow_connections) THEN version+1 ELSE valid_from END;
 UPDATE stt_settings SET version=version+1 WHERE new.service='openai' AND EXISTS(SELECT 1 FROM json_each(routes) WHERE value->>'service'='openai');
END;
CREATE TRIGGER connection_deleted AFTER DELETE ON reading_models BEGIN
 UPDATE speech_workflow SET version=version+1,valid_from=CASE
   WHEN old.service IN (SELECT service FROM workflow_connections) THEN version+1 ELSE valid_from END;
 UPDATE stt_settings SET version=version+1 WHERE old.service='openai' AND EXISTS(SELECT 1 FROM json_each(routes) WHERE value->>'service'='openai');
END;
