ALTER TABLE rendition_alignments ADD COLUMN next_attempt_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE rendition_alignments ADD COLUMN speech_language TEXT NOT NULL DEFAULT '';
-- Existing request options remain authoritative. Preserve available voice metadata
-- now so later source/catalog deletion cannot change the recognition locale.
UPDATE rendition_alignments SET speech_language=coalesce((
 SELECT coalesce(v.language_override,v.language,'') FROM audio_renditions a
 JOIN tts_voices v ON v.provider_id=a.provider_id AND v.voice_key=a.voice_key
 AND (v.model_key='' OR v.model_key=a.model_key)
 WHERE a.id=rendition_alignments.rendition_id ORDER BY (v.model_key=a.model_key) DESC LIMIT 1
),'');
