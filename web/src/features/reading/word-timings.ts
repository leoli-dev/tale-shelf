import { timingsView, type Cue, type Timings } from './read-along-data.ts';

/**
 * 正文版本的统一索引。换行计入长度，显示段落保留首尾空白。
 * 阅读进度和书签请求继续使用码点偏移。
 */
export function revisionIndex(text: string) {
  const codepointToUtf16 = [0];
  for (const char of text) codepointToUtf16.push(codepointToUtf16.at(-1)! + char.length);
  const reverse = new Int32Array(text.length + 1).fill(-1);
  codepointToUtf16.forEach((offset, i) => { reverse[offset] = i; });
  const utf16ToCodepoint = {
    has: (offset: number) => offset >= 0 && offset < reverse.length && reverse[offset] >= 0,
    get: (offset: number) => reverse[offset] >= 0 ? reverse[offset] : undefined,
  };
  const floorUtf16 = (offset: number) => utf16ToCodepoint.has(offset) ? offset : offset - 1;
  const paragraphs: { start: number; end: number; text: string }[] = [];
  let start = 0;
  for (const paragraph of text.split('\n')) {
    paragraphs.push({ start, end: start + paragraph.length, text: paragraph });
    start += paragraph.length + 1;
  }
  return { text, codepointToUtf16, utf16ToCodepoint, floorUtf16, paragraphs };
}
export type RevisionIndex = ReturnType<typeof revisionIndex>;
export type TimingIdentity = { section: string; revision: string; current: string };

export function audioTimingsView(raw: unknown, headers: Headers, rendition: string, index: RevisionIndex, identity?: TimingIdentity): Timings {
  const v = raw as { version: number; granularity: string; chunks: unknown[]; words?: unknown[] };
  const revision = headers.get('x-revision-id'), current = headers.get('x-current-revision-id'), section = headers.get('x-section-id');
  const alignment = headers.get('x-alignment-status');
  // the completeness verdict of the recognized audio, if any.
  const incomplete = headers.get('x-audio-incomplete');
  if (incomplete !== null && !['reject', 'warning'].includes(incomplete)) throw Error('Invalid audio completeness');
  if (headers.get('x-rendition-id') !== rendition || !revision || !current || !section ||
      identity && (revision !== identity.revision || current !== identity.current || section !== identity.section) ||
      !['queued', 'running', 'done', 'failed'].includes(alignment ?? '') ||
      !v || v.version !== 1 || !['word', 'chunk'].includes(v.granularity) || !Array.isArray(v.chunks))
    throw Error('Invalid AudioTimings v1');
  function spans(raw: unknown[], word: boolean): Cue[] {
    let previousEnd = 0, previousStart = 0, previousTime = 0;
    return raw.map((value) => {
      const s = value as { range: [number, number]; start: number; end: number };
      if (!s || !Array.isArray(s.range) || s.range.length !== 2 ||
          !s.range.every(Number.isSafeInteger) || s.range[0] < (word ? previousStart : previousEnd) || s.range[1] <= s.range[0] ||
          !index.utf16ToCodepoint.has(s.range[0]) || s.range[1] > index.text.length || (!word && !index.utf16ToCodepoint.has(s.range[1])) ||
          !Number.isFinite(s.start) || !Number.isFinite(s.end) || s.start < previousTime || s.end < s.start || s.end > Number.MAX_SAFE_INTEGER / 1000)
        throw Error('Invalid timing span');
      if (!word && s.range[0] !== previousEnd) throw Error('Incomplete chunks');
      previousStart = s.range[0]; previousEnd = s.range[1]; previousTime = s.start;
      return { start_char: index.utf16ToCodepoint.get(s.range[0])!, end_char: index.utf16ToCodepoint.get(index.floorUtf16(s.range[1]))!,
        start_ms: s.start * 1000, end_ms: s.end * 1000, range: s.range, word };
    });
  }
  const chunks = spans(v.chunks, false);
  if (chunks.length && chunks.at(-1)!.range![1] !== index.text.length) throw Error('Truncated chunks');
  const words = v.granularity === 'word' && Array.isArray(v.words) && v.words.length ? spans(v.words, true) : null;
  if (v.granularity === 'word' && !words) throw Error('Missing words');
  if (!words && !chunks.length) throw Error('Missing usable timings');
  // Word membership is authored by the authenticated Foundation-compatible
  // normalizer. JS Unicode property regexes cannot infer its grapheme gaps or
  // prove completeness of a syntactically valid shorter word array.
  return { rendition_id: rendition, revision_id: revision, current_revision_id: current, section_id: section,
    cue_version: 'stored-chunks-v1', offset_unit: 'unicode_codepoint', time_unit: 'millisecond',
    duration_ms: chunks.at(-1)?.end_ms ?? words!.at(-1)!.end_ms, quality: words ? 'word' : 'chunk', chunks: words ?? chunks, fallbackChunks: chunks, alignment: alignment!,
    ...(incomplete ? { audioIncomplete: incomplete as 'reject' | 'warning' } : {}) };
}

export function legacyForRevision(raw: unknown, rendition: string, index: RevisionIndex) {
  const value = timingsView(raw, rendition);
  if (value.quality === 'chunk' && value.chunks.at(-1)?.end_char !== index.codepointToUtf16.length - 1)
    throw Error('Truncated legacy chunks');
  return value;
}

/**
 * 每次 DOM 或正文版本变化后构建一次。只收集正文节点，
 * 书签按钮和临时操作行不能进入时间轴对应的 `Range`。
 */
export function textNodeIndex(root: HTMLElement, index: RevisionIndex) {
  const holders = root.querySelectorAll<HTMLElement>('.reading-paragraph-text');
  if (holders.length !== index.paragraphs.length) return null;
  const nodes: { node: Text; start: number; end: number }[] = [];
  for (let i = 0; i < holders.length; i++) {
    const p = index.paragraphs[i];
    if (holders[i].textContent !== p.text) return null;
    const walker = document.createTreeWalker(holders[i], NodeFilter.SHOW_TEXT);
    let start = p.start, node: Node | null;
    while ((node = walker.nextNode())) {
      const end = start + node.textContent!.length;
      nodes.push({ node: node as Text, start, end }); start = end;
    }
  }
  return (cue: Cue) => {
    if (!cue.range) return null;
    const [lower, rawUpper] = cue.range;
    let pLo = 0, pHi = index.paragraphs.length - 1, owner = -1;
    while (pLo <= pHi) { const mid = (pLo + pHi) >>> 1; if (index.paragraphs[mid].start <= lower) { owner = mid; pLo = mid + 1; } else pHi = mid - 1; }
    const paragraph = index.paragraphs[owner];
    if (!paragraph || lower >= paragraph.end) return null;
    // ABM extends a unit through separators to the next unit's start, which can
    // include a newline and the following paragraph's indentation. Keep that raw
    // identity for the clock; paint only its owning displayed paragraph.
    // A real ABM 4000-unit alignment window can bisect a trailing surrogate.
    // Preserve its raw endpoint, but never paint a partial Unicode code point.
    const upper = index.floorUtf16(Math.min(rawUpper, paragraph.end));
    if (upper <= lower) return null;
    // Binary search the node containing the first UTF-16 code unit.
    let lo = 0, hi = nodes.length - 1, found = -1;
    while (lo <= hi) { const mid = (lo + hi) >>> 1; if (nodes[mid].end > lower) { found = mid; hi = mid - 1; } else lo = mid + 1; }
    const first = nodes[found];
    if (!first || lower < first.start) return null;
    let last = first, n = found;
    while (last.end < upper && nodes[++n]) last = nodes[n];
    if (upper > last.end || !first.node.isConnected || !last.node.isConnected) return null;
    const range = new Range();
    range.setStart(first.node, lower - first.start); range.setEnd(last.node, upper - last.start);
    // The projected slice is exact source text, never a control or inferred word.
    return range.toString() === index.text.slice(lower, upper) ? range : null;
  };
}
