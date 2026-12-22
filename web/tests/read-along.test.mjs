import { test } from "node:test";
import assert from "node:assert/strict";
import {
  cueAt,
  overlaps,
  paragraphCue,
  timingsView,
} from "../src/features/reading/read-along-data.ts";
import { paragraphs } from "../src/features/history/paragraph-offsets.ts";
const chunks = [
  { start_char: 0, end_char: 5, start_ms: 0, end_ms: 1234 },
  { start_char: 5, end_char: 6, start_ms: 1234, end_ms: 1234 },
  { start_char: 6, end_char: 10, start_ms: 1234, end_ms: 5678 },
];
test("codepoint paragraph overlap includes both sides of a mid-paragraph chunk boundary", () => {
  const ps = paragraphs("中😀Á\n。\n尾文字");
  assert.deepEqual(
    ps.map((p) => p.start),
    [0, 5, 7],
  );
  assert.equal(overlaps(chunks[0], ps[0].start, ps[0].text), true);
  assert.equal(overlaps(chunks[0], ps[1].start, ps[1].text), false);
  assert.equal(overlaps(chunks[2], ps[2].start, ps[2].text), true);
  assert.equal(
    paragraphCue(chunks, 5, "。"),
    -1,
    "zero duration text is not a seek target",
  );
  assert.equal(
    paragraphCue(chunks, 3, "跨界文字"),
    0,
    "jump to original chunk start, never estimate",
  );
});
test("native clock uses exact half-open boundaries without merged-duration rescaling or last-cue invention", () => {
  assert.equal(cueAt(chunks, 0), 0);
  assert.equal(cueAt(chunks, 1233.999), 0);
  assert.equal(cueAt(chunks, 1234), 2);
  assert.equal(cueAt(chunks, 5678), -1);
  assert.equal(cueAt(chunks, -1), -1);
  assert.equal(cueAt(chunks, 100000), -1);
});
test("timing projection rejects rendition races, unsupported units, malformed maps and unsafe offsets", () => {
  const v = {
    rendition_id: "a",
    section_id: "s",
    revision_id: "old",
    current_revision_id: "new",
    cue_version: "stored-chunks-v1",
    offset_unit: "unicode_codepoint",
    time_unit: "millisecond",
    quality: "chunk",
    duration_ms: 5600,
    chunks,
  };
  assert.deepEqual(timingsView(v, "a").chunks, chunks);
  for (const bad of [
    { ...v, rendition_id: "b" },
    { ...v, offset_unit: "utf16" },
    { ...v, cue_version: "future" },
    { ...v, chunks: [] },
    { ...v, chunks: [{ ...chunks[0], end_char: Number.MAX_SAFE_INTEGER + 1 }] },
    { ...v, quality: "unavailable" },
  ])
    assert.throws(() => timingsView(bad, "a"));
  assert.deepEqual(
    timingsView({ ...v, quality: "unavailable", chunks: [] }, "a").chunks,
    [],
  );
});
