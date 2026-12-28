-- Factory catalogs are stored locally. Append Breeze without changing the
-- provider version, existing grants, defaults, or in-flight job bindings.
INSERT INTO tts_models (
    id, provider_id, model_key, display_name, sort_order,
    capabilities_json, option_schema_json, default_options_json,
    created_at_ms, updated_at_ms
)
SELECT
    lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' ||
          substr(hex(randomblob(2)), 2) || '-' || substr('89ab', 1 + (random() & 3), 1) ||
          substr(hex(randomblob(2)), 2) || '-' || hex(randomblob(6))),
    p.id, 'breeze-tts-2', 'Breeze TTS 2',
    (SELECT coalesce(max(sort_order), -1) + 1 FROM tts_models WHERE provider_id = p.id),
    '{"max_input_chars":16777216,"count_rule":"chars","timestamps":"sentence","languages":["zh"]}',
    '{"fields":[
        {"key":"speed","label":"语速","type":"number","default":1.0,"min":0.8,"max":1.3},
        {"key":"max_failed_char_percent","label":"未通过质检字数上限（%，留空采用服务设置）","type":"number","default":null,"min":0.0,"max":100.0}
    ]}',
    '{"speed":1.0}',
    CAST(unixepoch('subsec') * 1000 AS INTEGER),
    CAST(unixepoch('subsec') * 1000 AS INTEGER)
FROM tts_providers p
WHERE p.kind = 'factory'
ON CONFLICT(provider_id, model_key) DO NOTHING;
