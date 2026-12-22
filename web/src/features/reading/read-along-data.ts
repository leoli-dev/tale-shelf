import type { components } from "../../api/schema";
type LegacyTimings = components["schemas"]["PlaybackTimings"];
export type Cue = LegacyTimings["chunks"][number] & { range?: [number, number]; word?: boolean };
export type Timings = Omit<LegacyTimings, "chunks" | "quality"> & { chunks: Cue[]; fallbackChunks?: Cue[]; quality: "word" | "chunk" | "unavailable"; alignment?: string; audioIncomplete?: "reject" | "warning" };
export function timingsView(raw: unknown, rendition: string): Timings {
  const v = raw as LegacyTimings;
  if (
    !v ||
    v.rendition_id !== rendition ||
    typeof v.section_id !== "string" ||
    typeof v.revision_id !== "string" ||
    typeof v.current_revision_id !== "string" ||
    v.cue_version !== "stored-chunks-v1" ||
    v.offset_unit !== "unicode_codepoint" ||
    v.time_unit !== "millisecond" ||
    !["chunk", "unavailable"].includes(v.quality) ||
    !Number.isSafeInteger(v.duration_ms) ||
    v.duration_ms < 0 ||
    !Array.isArray(v.chunks)
  )
    throw Error("跟读位置没有加载出来，请重试。");
  let char = 0,
    time = 0;
  for (const c of v.chunks) {
    if (
      !c ||
      ![c.start_char, c.end_char, c.start_ms, c.end_ms].every(
        Number.isSafeInteger,
      ) ||
      c.start_char !== char ||
      c.end_char <= char ||
      c.start_ms !== time ||
      c.end_ms < time
    )
      throw Error("跟读位置没有加载出来，请重试。");
    char = c.end_char;
    time = c.end_ms;
  }
  if (
    v.quality === "unavailable"
      ? v.chunks.length !== 0
      : !v.chunks.length || time <= 0
  )
    throw Error("跟读位置没有加载出来，请重试。");
  return v;
}
// The native media clock selects an entire stored chunk. Never divide its time
// across characters, paragraphs or sentences, even when merged duration differs.
export function cueAt(cues: Cue[], milliseconds: number) {
  if (!Number.isFinite(milliseconds)) return -1;
  let lo = 0, hi = cues.length - 1, index = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >>> 1;
    if (cues[mid].start_ms <= milliseconds) { index = mid; lo = mid + 1; }
    else hi = mid - 1;
  }
  // ABM words keep the last-started unit, including silence and EOF. Stored
  // chunks retain their original half-open, zero-duration behavior.
  return index >= 0 && (cues[index].word || milliseconds < cues[index].end_ms) ? index : -1;
}
export function overlaps(c: Cue, start: number, text: string) {
  return start < c.end_char && start + Array.from(text).length > c.start_char;
}
export function paragraphCue(cues: Cue[], start: number, text: string) {
  return cues.findIndex(
    (c) => c.word ? c.start_char >= start && c.start_char < start + Array.from(text).length : c.end_ms > c.start_ms && overlaps(c, start, text),
  );
}
export function readFollow() {
  try {
    return localStorage.getItem("taleshelf:read-along") === "on";
  } catch {
    return false;
  }
}
export function saveFollow(value: boolean) {
  try {
    localStorage.setItem("taleshelf:read-along", value ? "on" : "off");
  } catch {
    /* Device storage may be disabled. */
  }
}
