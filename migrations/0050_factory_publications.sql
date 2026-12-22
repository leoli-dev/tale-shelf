-- Whole-section Factory publications keep the exact source documents and a
-- bounded warning projection next to their rendition. Reports follow the
-- rendition on delete; job history cleanup never removes them.
CREATE TABLE tts_factory_reports (
    rendition_id TEXT PRIMARY KEY REFERENCES audio_renditions(id) ON DELETE CASCADE,
    job_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    request_sha256 TEXT NOT NULL CHECK(length(request_sha256)=64),
    text_sha256 TEXT NOT NULL CHECK(length(text_sha256)=64),
    audio_sha256 TEXT NOT NULL CHECK(length(audio_sha256)=64),
    timeline_sha256 TEXT NOT NULL CHECK(length(timeline_sha256)=64),
    quality_sha256 TEXT NOT NULL CHECK(length(quality_sha256)=64),
    timeline_json TEXT NOT NULL CHECK(json_valid(timeline_json)),
    quality_json TEXT NOT NULL CHECK(json_valid(quality_json)),
    summary_json TEXT NOT NULL CHECK(json_valid(summary_json)),
    verdict TEXT NOT NULL CHECK(verdict IN ('passed','passed_with_warnings')),
    warnings_json TEXT NOT NULL CHECK(json_valid(warnings_json)),
    warning_count INTEGER NOT NULL CHECK(warning_count>=0),
    duration_ms INTEGER NOT NULL CHECK(duration_ms>0),
    samples INTEGER NOT NULL CHECK(samples>0),
    created_at_ms INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX tts_factory_reports_job ON tts_factory_reports(job_id);
CREATE UNIQUE INDEX tts_factory_reports_task ON tts_factory_reports(task_id);
CREATE INDEX tts_factory_reports_revision ON tts_factory_reports(revision_id);

ALTER TABLE tts_factory_attempts ADD COLUMN publish_failures INTEGER NOT NULL DEFAULT 0
    CHECK(publish_failures>=0);
