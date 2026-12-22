-- SQLx runs this migration in a transaction. Repeat the preflight here:
-- a writer could have committed after the operator-facing counts were read.
CREATE TEMP TABLE retirement_guard (
    blocked INTEGER CONSTRAINT unresolved_colab_work CHECK (blocked = 0)
);
INSERT INTO retirement_guard
SELECT EXISTS (
    SELECT 1 FROM colab_staged_jobs
    WHERE status IN ('pending_batch', 'dispatched', 'running_remote')
) OR EXISTS (
    SELECT 1 FROM colab_batches
    WHERE status IN ('uploading', 'waiting_colab', 'running_colab') OR cleanup_pending = 1
);
DROP TABLE retirement_guard;

-- Only dispatch wrote this 201 snapshot in the same transaction as its batch.
-- The SHA-256 of '{}' alone cannot identify a route in this shared cache.
DELETE FROM idempotency_keys AS k
WHERE k.response_status = 201
  AND k.request_sha256 = '44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a'
  AND CASE WHEN json_valid(k.response_body) THEN EXISTS (
      SELECT 1 FROM colab_batches AS b
      WHERE b.id = json_extract(k.response_body, '$.id')
        AND b.owner_id = k.user_id
        AND b.created_at_ms = k.created_at_ms
        AND b.created_at_ms = json_extract(k.response_body, '$.created_at_ms')
        AND b.drive_rel_path = json_extract(k.response_body, '$.drive_rel_path')
        AND json_extract(k.response_body, '$.status') = 'uploading'
        AND json_type(k.response_body, '$.jobs') = 'array'
  ) ELSE 0 END;

DROP TABLE colab_staged_jobs;
DROP TABLE colab_batches;
DROP TABLE colab_model_configs;
DROP TABLE colab_settings;
