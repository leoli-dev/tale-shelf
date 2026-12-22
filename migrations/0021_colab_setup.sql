-- TTS-17: Admin Colab setup state and the compile-time-fixed model whitelist.
-- The CHECK on colab_model_configs.model_key locks the five adapted standalone
-- models at the database layer; no migration or runtime path may add a sixth.
-- Ciphertext columns store the master-keyring AES-256-GCM envelope (the
-- envelope JSON carries its own nonce, auth tag and key version, mirroring
-- stt_settings.secret_envelope) so the existing rewrap rotator applies.
CREATE TABLE colab_settings (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  workspace_path TEXT NOT NULL DEFAULT 'ColabWorkspace/TaleShelf',
  workspace_folder_id TEXT,
  notebook_url TEXT NOT NULL DEFAULT 'https://colab.research.google.com/github/leoli-dev/colab-toolkit/blob/main/taleshelf/taleshelf_worker.ipynb',
  oauth_client_id TEXT NOT NULL DEFAULT '',
  client_secret_envelope BLOB,
  refresh_token_envelope BLOB,
  health_status TEXT NOT NULL DEFAULT 'unconfigured' CHECK (health_status IN ('unconfigured', 'connected', 'auth_failed', 'error')),
  quota_limit_bytes INTEGER,
  quota_usage_bytes INTEGER,
  last_checked_at_ms INTEGER,
  last_latency_ms INTEGER,
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  updated_at_ms INTEGER NOT NULL
) STRICT;

INSERT INTO colab_settings (singleton, updated_at_ms) VALUES (1, 0);

CREATE TABLE colab_model_configs (
  model_key TEXT PRIMARY KEY CHECK (model_key IN ('cosyvoice3', 'voxcpm2', 'indextts2', 'qwen3-tts', 'omnivoice')),
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  chunk_chars INTEGER NOT NULL CHECK (chunk_chars BETWEEN 200 AND 2000),
  sort_order INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
) STRICT;

INSERT INTO colab_model_configs (model_key, enabled, chunk_chars, sort_order, updated_at_ms) VALUES
  ('cosyvoice3', 0, 600, 1, 0),
  ('voxcpm2',    0, 600, 2, 0),
  ('indextts2',  0, 600, 3, 0),
  ('qwen3-tts',  0, 800, 4, 0),
  ('omnivoice',  0, 1000, 5, 0);
