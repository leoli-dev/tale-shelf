-- TTS-14b alignment completeness gate. Persists the audio_incomplete
-- diagnostic (level reject|warning plus the measured unspoken ratios) of the
-- most recent alignment analysis. NULL means clean or never analyzed.
-- Written by the alignment worker only, as
-- {"level":"reject"|"warning","unspoken_ratio":<0..1>,"worst_chunk_ratio":<0..1>,
--  "unspoken_units":<int>,"units":<int>}.
-- Numbered 0022 because 0021 is taken by the unmerged TTS-17 colab setup.
ALTER TABLE rendition_alignments ADD COLUMN audio_incomplete TEXT;
