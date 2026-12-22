CREATE TABLE tts_presets (
 id TEXT PRIMARY KEY,
 provider_id TEXT NOT NULL REFERENCES tts_providers(id) ON DELETE CASCADE,
 model_key TEXT NOT NULL,
 voice_key TEXT NOT NULL,
 options_json TEXT NOT NULL CHECK(json_valid(options_json)),
 name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 40),
 note TEXT NOT NULL DEFAULT '' CHECK(length(note)<=60),
 enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
 is_site_default INTEGER NOT NULL DEFAULT 0 CHECK(is_site_default IN (0,1)),
 sort_order INTEGER NOT NULL DEFAULT 0,
 version INTEGER NOT NULL DEFAULT 1,
 created_at_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 migration_book_id TEXT REFERENCES books(id) ON DELETE CASCADE,
 FOREIGN KEY(provider_id,model_key) REFERENCES tts_models(provider_id,model_key) ON DELETE CASCADE,
 CHECK(migration_book_id IS NULL OR (enabled=0 AND is_site_default=0)),
 CHECK(is_site_default=0 OR enabled=1)
) STRICT;
CREATE UNIQUE INDEX tts_presets_name ON tts_presets(lower(name)) WHERE migration_book_id IS NULL;
CREATE UNIQUE INDEX tts_presets_site_default ON tts_presets(is_site_default) WHERE is_site_default=1;
ALTER TABLE tts_jobs ADD COLUMN preset_id TEXT REFERENCES tts_presets(id) ON DELETE SET NULL;
ALTER TABLE tts_jobs ADD COLUMN preset_name TEXT;
ALTER TABLE audio_renditions ADD COLUMN preset_id TEXT REFERENCES tts_presets(id) ON DELETE SET NULL;
ALTER TABLE audio_renditions ADD COLUMN preset_name TEXT;
ALTER TABLE book_tts_defaults ADD COLUMN preset_id TEXT REFERENCES tts_presets(id) ON DELETE SET NULL;
-- Keep legacy demo visibility while admitting previews of present models whose
-- deprecated model switch is off. Cache identity itself remains unchanged.
ALTER TABLE tts_demo_clips ADD COLUMN preset_preview INTEGER NOT NULL DEFAULT 0 CHECK(preset_preview IN (0,1));

-- Allocate names in stable order, checking each suffix against every previously
-- allocated name (including legacy names which already end with that suffix).
CREATE TEMP TABLE preset_candidates AS
SELECT row_number() OVER (ORDER BY p.created_at_ms,p.id,m.sort_order,m.model_key,m.id) AS seq,
 'legacy-model-'||m.id AS id,m.provider_id,m.model_key,m.default_voice_key AS voice_key,
 m.default_options_json AS options_json,
 m.display_name||' · '||coalesce((SELECT v.display_name FROM tts_voices v WHERE v.provider_id=m.provider_id AND v.voice_key=m.default_voice_key AND v.model_key IN ('',m.model_key) ORDER BY v.model_key DESC LIMIT 1),m.default_voice_key) AS base,
 1 AS enabled,NULL AS book_id,m.created_at_ms,m.updated_at_ms
FROM tts_models m JOIN tts_providers p ON p.id=m.provider_id
WHERE m.enabled=1 AND m.default_voice_key IS NOT NULL;

-- Exact JSON value equality ignores object key order and numeric spelling,
-- without rewriting the original persisted options or historical records.
CREATE TEMP TABLE preset_book_matches AS
SELECT d.book_id,min(c.seq) AS seq FROM book_tts_defaults d
JOIN tts_models m ON m.id=d.model_id
JOIN preset_candidates c ON c.provider_id=m.provider_id AND c.model_key=m.model_key AND c.voice_key=d.voice_key
WHERE NOT EXISTS (SELECT fullkey,CASE type WHEN 'integer' THEN 'real' ELSE type END,atom FROM json_tree(d.options_json) EXCEPT SELECT fullkey,CASE type WHEN 'integer' THEN 'real' ELSE type END,atom FROM json_tree(c.options_json))
AND NOT EXISTS (SELECT fullkey,CASE type WHEN 'integer' THEN 'real' ELSE type END,atom FROM json_tree(c.options_json) EXCEPT SELECT fullkey,CASE type WHEN 'integer' THEN 'real' ELSE type END,atom FROM json_tree(d.options_json))
GROUP BY d.book_id;
INSERT INTO preset_candidates
SELECT (SELECT count(*) FROM preset_candidates)+row_number() OVER (ORDER BY b.created_at_ms,b.id),
 'legacy-book-'||b.id,m.provider_id,m.model_key,d.voice_key,d.options_json,b.title||' 默认',0,b.id,d.updated_at_ms,d.updated_at_ms
FROM book_tts_defaults d JOIN books b ON b.id=d.book_id JOIN tts_models m ON m.id=d.model_id
WHERE d.voice_key IS NOT NULL AND NOT EXISTS (SELECT 1 FROM preset_book_matches x WHERE x.book_id=d.book_id);

WITH RECURSIVE allocation(seq,attempt,candidate,used,accepted,chosen) AS (
 SELECT 1,1,substr(base,1,40),json_array(),0,NULL FROM preset_candidates WHERE seq=1
 UNION ALL
 SELECT CASE WHEN EXISTS(SELECT 1 FROM json_each(a.used) WHERE value=lower(a.candidate)) THEN a.seq ELSE a.seq+1 END,
 CASE WHEN EXISTS(SELECT 1 FROM json_each(a.used) WHERE value=lower(a.candidate)) THEN a.attempt+1 ELSE 1 END,
 CASE WHEN EXISTS(SELECT 1 FROM json_each(a.used) WHERE value=lower(a.candidate))
 THEN substr(c.base,1,40-length('（'||(a.attempt+1)||'）'))||'（'||(a.attempt+1)||'）'
 ELSE substr(n.base,1,40) END,
 CASE WHEN EXISTS(SELECT 1 FROM json_each(a.used) WHERE value=lower(a.candidate)) THEN a.used ELSE json_insert(a.used,'$[#]',lower(a.candidate)) END,
 CASE WHEN EXISTS(SELECT 1 FROM json_each(a.used) WHERE value=lower(a.candidate)) THEN 0 ELSE a.seq END,
 CASE WHEN EXISTS(SELECT 1 FROM json_each(a.used) WHERE value=lower(a.candidate)) THEN NULL ELSE a.candidate END
 FROM allocation a JOIN preset_candidates c ON c.seq=a.seq LEFT JOIN preset_candidates n ON n.seq=a.seq+1
)
INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,enabled,is_site_default,sort_order,created_at_ms,updated_at_ms,migration_book_id)
SELECT c.id,c.provider_id,c.model_key,c.voice_key,c.options_json,
 a.chosen,c.enabled,c.seq=1 AND c.enabled=1,c.seq,c.created_at_ms,c.updated_at_ms,c.book_id
FROM allocation a JOIN preset_candidates c ON c.seq=a.accepted;
UPDATE book_tts_defaults SET preset_id=coalesce(
 (SELECT c.id FROM preset_book_matches x JOIN preset_candidates c ON c.seq=x.seq WHERE x.book_id=book_tts_defaults.book_id),
 (SELECT id FROM tts_presets WHERE migration_book_id=book_tts_defaults.book_id));
DROP TABLE preset_book_matches;
DROP TABLE preset_candidates;
