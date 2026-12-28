import type {components} from '../../api/schema';
import type {Options, OptionSchema} from './types';
export {factoryDiagnosticMessage,parseFactoryDiagnostic,type FactoryDiagnostic} from '../../api/diagnostic.ts';

export type FactoryJob = components['schemas']['Job'];
export type FactoryModel = components['schemas']['CloneModel'];
export type FactoryRendition = components['schemas']['AudioRendition'];
export type FactoryOptions = {speed?: number; max_failed_char_percent?: number};
export type FactoryReading = {start_char: number; end_char: number; spoken: string; phonetic?: string | null};
export type FactoryBreak = {end_char: number; pause_ms: number};
export const BREEZE_MODEL_KEY = 'breeze-tts-2';

type JobLike = {
  status?: string;
  phase?: string;
  percent?: number;
  attempt_no?: number;
  reuse_until_ms?: number | null;
  needs_disposal?: boolean;
  unconfirmed?: boolean;
  holds_slot?: boolean;
  failure_preview?: FactoryJob['failure_preview'];
  quality_verdict?: FactoryJob['quality_verdict'];
  quality_summary?: FactoryJob['quality_summary'];
  warning_count?: number | null;
  error_code?: string | null;
  error_message?: string | null;
  finished_at_ms?: number | null;
};

export function isFactoryJob(job: JobLike | null | undefined): boolean {
  return !!job && (typeof job.attempt_no === 'number' || typeof job.percent === 'number');
}

export function isFactoryModel(model: {provider_kind?: string} | null | undefined): boolean {
  return model?.provider_kind === 'factory';
}

export function isFactoryRendition(r: {
  quality_verdict?: FactoryRendition['quality_verdict'];
  quality_summary?: FactoryRendition['quality_summary'];
  warning_count?: number | null;
} | null | undefined): boolean {
  return !!r && (r.quality_verdict === 'passed' || r.quality_verdict === 'passed_with_warnings'
    || r.quality_summary != null || typeof r.warning_count === 'number');
}

const PHASE_LABELS: Record<string, string> = {
  pending: '等待上传',
  uncertain: '等待确认',
  resend: '等待确认',
  poll: '读取进度',
  queued: '来源排队中',
  waiting_gpu: '等待 GPU',
  recovering: '恢复任务',
  loading: '加载模型',
  synthesis_qa: '合成与质检',
  repairing: '补录中',
  encoding: '编码成品',
  ready: '成品待入库',
  reusable: '等待重试',
  rejected: '上传被拒',
  retired: '失败',
  conflict: '任务冲突',
  failed: '生成失败',
};

export function factoryPhaseLabel(phase: string | undefined): string {
  if (!phase) return PHASE_LABELS.pending;
  return PHASE_LABELS[phase] ?? phase.slice(0, 40);
}

// Remote work that is already owned by the Factory and reports real percent
// even while the local job row waits in retry_wait for the next poll.
const REMOTE_ACTIVE_PHASES = new Set([
  'queued', 'waiting_gpu', 'recovering', 'loading', 'synthesis_qa', 'repairing', 'encoding', 'poll',
]);

export function factoryRemoteActivePhase(phase: string | undefined): boolean {
  return !!phase && REMOTE_ACTIVE_PHASES.has(phase);
}

export function factoryJobSynthesizing(job: Pick<FactoryJob, 'status' | 'phase' | 'control'>): boolean {
  if (job.control === 'cancel') return false;
  return ['queued', 'running', 'retry_wait'].includes(job.status) && factoryRemoteActivePhase(job.phase);
}

export function factoryBatchSynthesisPercent(jobs: readonly Pick<FactoryJob, 'status' | 'phase' | 'percent'>[]): number | null {
  const active = jobs.filter(j => ['queued', 'running', 'retry_wait'].includes(j.status)
    && factoryRemoteActivePhase(j.phase) && typeof j.percent === 'number');
  if (!active.length) return null;
  return Math.round(active.reduce((sum, j) => sum + (j.percent ?? 0), 0) / active.length);
}

export const FACTORY_WARNING_REASONS: Record<string, string> = {
  transcript: '转写文字与预期不符',
  length: '朗读长度与预期不符',
  tone_unaligned: '读音对齐不可靠',
  tone_mismatch: '指定读音与识别结果不符',
  pace: '语速异常',
  signal: '信号或停顿异常',
  active_edge: '首尾或重复异常',
  no_audio: '缺少可用录音',
  other: '其他质检提示',
};

export function factoryReasonLabel(reason: string): string {
  return FACTORY_WARNING_REASONS[reason] ?? `其他原因（${reason.slice(0, 24)}）`;
}

export function factoryReasonLabels(reasons: readonly string[]): string[] {
  return [...new Set(reasons.map(factoryReasonLabel))];
}

export function formatPercentNumber(value: number): string {
  if (!Number.isFinite(value)) return '0';
  return String(Math.round(value * 100) / 100);
}

export function factorySummaryText(summary: NonNullable<FactoryJob['quality_summary']>): string {
  return `未通过 ${summary.failed_segments} 段，共 ${summary.failed_chars} / ${summary.total_chars} 字（${formatPercentNumber(summary.failed_char_percent)}%，上限 ${formatPercentNumber(summary.max_failed_char_percent)}%）`;
}

export function factoryFailureSummary(preview: FactoryJob['failure_preview']): string {
  if (!preview) return '';
  const labels: Record<string, string> = {
    quality_blocked: '质检未通过',
    audio_unavailable: '缺少可用录音',
    storage_low: '来源存储空间不足',
    engine_error: '来源引擎出错',
    engine_changed: '来源引擎已变化',
    breeze_context_too_long: '参考音、逐字稿和朗读片段的总长度超过 Breeze TTS 2 的上下文上限',
    processing_error: '来源处理失败',
    other: '生成失败',
  };
  const head = labels[preview.code] ?? '生成失败';
  const quality = preview.quality;
  if (quality) {
    return `${head}：未通过 ${quality.failed_segments} 段，共 ${quality.failed_chars} / ${quality.total_chars} 字（${formatPercentNumber(quality.failed_char_percent)}%，上限 ${formatPercentNumber(quality.max_failed_char_percent)}%）`;
  }
  if (preview.issue_count > 0) return `${head}：${preview.issue_count} 处问题`;
  return head;
}

export function formatDeadline(ms: number): string {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '';
  return d.toLocaleString('zh-CN', {month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit'});
}

export type FactoryRetryDecision = {allowed: boolean; reason: string};

export function factoryRetryDecision(job: Pick<FactoryJob, 'status' | 'phase' | 'reuse_until_ms' | 'needs_disposal' | 'attempt_no'>, now = Date.now()): FactoryRetryDecision {
  if (job.status !== 'failed') return {allowed: false, reason: '只有失败的任务可以重试。'};
  if (job.needs_disposal) return {allowed: false, reason: '成品已生成但未入库，需清理来源副本，不能重试。'};
  const phase = job.phase ?? '';
  if (typeof job.reuse_until_ms === 'number') {
    if (job.reuse_until_ms <= now) return {allowed: false, reason: '可复用期限已过，不能重试；请重新发起生成。'};
    return {allowed: true, reason: ''};
  }
  if (phase === 'reusable') return {allowed: true, reason: ''};
  if (phase === 'rejected') {
    if ((job.attempt_no ?? 0) > 1) return {allowed: true, reason: ''};
    return {allowed: false, reason: '来源未受理本次上传，不能重试；请重新发起生成。'};
  }
  if (phase === 'retired' || phase === 'conflict' || phase === 'failed') {
    return {allowed: false, reason: '来源未保留可复用结果，不能重试；请重新发起生成。'};
  }
  return {allowed: false, reason: '当前状态不能重试；请重新发起生成。'};
}

/** 整轮重试会丢弃旧轮次，按冻结的正文和配置新建语音工厂任务。必须先清理保留的旧成品。 */
export function factoryFullRetryAllowed(job: Pick<FactoryJob, 'status' | 'phase' | 'needs_disposal'>): boolean {
  return job.status === 'failed' && job.needs_disposal !== true && job.phase !== 'ready';
}

/** 重试语音工厂任务须明确指定请求体，其他来源沿用现有控件发出的空 POST。 */
export function jobControlRequest(job: Pick<FactoryJob, 'id' | 'attempt_no' | 'percent' | 'phase'>, action: 'retry' | string) {
  if (action === 'retry' && isFactoryJob(job)) {
    if (typeof job.attempt_no !== 'number' || !Number.isSafeInteger(job.attempt_no) || job.attempt_no < 1) {
      throw new Error('缺少当前重试轮次，请刷新后重试。');
    }
    return {
      headers: {'Content-Type': 'application/json'},
      body: JSON.stringify({attempt_no: job.attempt_no}),
    };
  }
  return {};
}

export function factoryJobTitle(job: Pick<FactoryJob, 'status' | 'control' | 'phase' | 'percent' | 'attempt_no'>): string {
  if (job.control === 'cancel') return '正在取消';
  if (job.status === 'completed') return '已完成';
  if (job.status === 'canceled') return '已取消';
  if (job.status === 'failed') return '生成失败';
  if (job.status === 'paused') return '已暂停';
  const phase = job.phase ?? 'pending';
  if (phase === 'ready') return job.status === 'running' ? '正在入库' : '成品待入库';
  if (phase === 'pending') return job.status === 'running' ? '正在上传' : job.status === 'retry_wait' ? '等待重试' : '等待上传';
  if (phase === 'uncertain' || phase === 'resend') return '等待确认';
  return factoryPhaseLabel(phase);
}

export type FactoryBatchStage = 'completed' | 'ended' | 'canceling' | 'paused' | 'publishing' | 'waiting' | 'running' | 'queued' | '';

/** 批次头部仅汇总实际成员状态，不能推算未上报的进度。 */
export function factoryBatchStage(jobs: FactoryJob[], batch: {status: string; active_count: number; completed: number}): FactoryBatchStage {
  if (batch.active_count === 0) return batch.status === 'canceled' ? 'ended' : batch.completed === jobs.length ? 'completed' : batch.status === 'ended' ? 'ended' : '';
  if (batch.status === 'canceling') return 'canceling';
  const active = jobs.filter(j => ['queued', 'running', 'retry_wait', 'paused'].includes(j.status));
  if (!active.length) return '';
  if (active.every(j => j.status === 'paused')) return 'paused';
  if (active.every(j => j.phase === 'ready')) {
    if (active.some(j => j.status === 'running')) return 'publishing';
    return 'publishing';
  }
  if (active.some(j => j.status !== 'paused' && (j.status === 'running' || factoryRemoteActivePhase(j.phase)))) return 'running';
  if (active.some(j => j.unconfirmed === true || j.phase === 'uncertain' || j.phase === 'resend')) return 'waiting';
  return 'queued';
}

export function factoryBatchStageLabel(stage: FactoryBatchStage): string {
  return ({completed: '已完成', ended: '已取消', canceling: '正在取消', paused: '已暂停', publishing: '成品待入库', waiting: '等待确认', running: '生成中', queued: '排队中'} as Record<string, string>)[stage] ?? '';
}

export function historyRetainsBeyond30Days(job: Pick<FactoryJob, 'status' | 'needs_disposal' | 'attempt_no' | 'percent'>): boolean {
  return isFactoryJob(job) && job.status === 'failed' && job.needs_disposal === true;
}

export function factoryOptionDraft(model: Pick<FactoryModel, 'default_options'> | null | undefined): Options {
  const defaults = model?.default_options;
  return defaults && typeof defaults === 'object' ? {...defaults} : {};
}

export function factoryOptionsSummary(schema: OptionSchema, draft: Options, inherited?: Options): string {
  const fields = new Map(schema.fields.map(f => [f.key, f]));
  const speedField = fields.get('speed');
  const parsed = factoryParameters(schema, draft).options;
  const speed = parsed.speed ?? (typeof inherited?.speed === 'number' ? inherited.speed : undefined) ?? speedField?.default;
  const parts: string[] = [];
  if (typeof speed === 'number' || typeof speed === 'string' && speed.trim() !== '') {
    const n = Number(speed);
    parts.push(`语速 ${Number.isFinite(n) ? String(n) : String(speed)}`);
  }
  if (typeof parsed.max_failed_char_percent === 'number') {
    parts.push(`质检上限 ${formatPercentNumber(parsed.max_failed_char_percent)}%`);
  } else if (typeof inherited?.max_failed_char_percent === 'number') {
    parts.push(`质检上限 ${formatPercentNumber(inherited.max_failed_char_percent)}%（沿用模型默认）`);
  } else parts.push('质检上限跟随服务设置');
  return parts.join(' · ');
}

export function factoryParameters(schema: OptionSchema, draft: Options): {options: FactoryOptions; errors: Record<string, string>} {
  const options: Record<string, number> = {};
  const errors: Record<string, string> = {};
  for (const field of schema.fields) {
    if (field.type !== 'number' && field.type !== 'integer') continue;
    const raw = draft[field.key] ?? field.default;
    if (field.default === null && (raw === null || raw === undefined || raw === '')) continue;
    const text = typeof raw === 'string' ? raw.trim() : raw;
    if (text === '' || text === null || text === undefined || typeof text === 'boolean') {
      errors[field.key] = field.default === null
        ? `请输入 ${field.min ?? 0}–${field.max ?? 100} 之间的数字，或留空沿用默认设置。`
        : '请输入有效数字。';
      continue;
    }
    if (typeof text === 'string' && !/^[-+]?(?:\d+\.?\d*|\.\d+)$/.test(text)) {
      errors[field.key] = '请输入有效数字。';
      continue;
    }
    const n = Number(text);
    if (!Number.isFinite(n)) {
      errors[field.key] = '请输入有效数字。';
      continue;
    }
    if ((field.min !== undefined && n < field.min) || (field.max !== undefined && n > field.max)) {
      errors[field.key] = `请输入 ${field.min ?? ''}–${field.max ?? ''} 之间的数字${field.default === null ? '，或留空沿用默认设置' : ''}。`;
      continue;
    }
    if (field.type === 'integer' && !Number.isInteger(n)) {
      errors[field.key] = '请输入整数。';
      continue;
    }
    options[field.key] = n;
  }
  const result: FactoryOptions = {};
  if (typeof options.speed === 'number') result.speed = options.speed;
  if (typeof options.max_failed_char_percent === 'number') result.max_failed_char_percent = options.max_failed_char_percent;
  return {options: result, errors};
}

export function utf16OffsetToCodepoint(text: string, offset: number): number {
  const safe = Math.max(0, Math.min(text.length, Math.trunc(offset)));
  let points = 0;
  for (let i = 0; i < safe; i++) {
    const code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff && i + 1 < safe) {
      const next = text.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) i++;
    }
    points++;
  }
  return points;
}

export function factoryOptionEquals(a: FactoryOptions, b: FactoryOptions): boolean {
  return a.speed === b.speed && a.max_failed_char_percent === b.max_failed_char_percent;
}

export function factoryOrigin(value: string): string | null {
  try {
    const url = new URL(value.trim());
    if (!['https:', 'http:'].includes(url.protocol) || url.username || url.password) return null;
    if (!['', '/', '/v1', '/v1/'].includes(url.pathname)) return null;
    return url.origin;
  } catch {
    return null;
  }
}

export function factoryWarningExcerpt(chars: readonly string[], start: number, end: number, limit = 80) {
  const total = chars.length;
  const a = Math.max(0, Math.min(total, Number.isSafeInteger(start) ? start : 0));
  const b = Math.max(a, Math.min(total, Number.isSafeInteger(end) ? end : a));
  const slice = chars.slice(a, b);
  const truncated = slice.length > limit;
  return {
    text: truncated ? `${slice.slice(0, limit).join('')}…` : slice.join(''),
    truncated,
    position: b > a ? `原文第 ${a + 1}–${b} 字` : `原文第 ${a} 字之后`,
    empty: slice.every(c => c.trim() === ''),
  };
}

/** 根据安全诊断的坐标在本地截取文字。正文来自当前已加载的内容，不由服务端在诊断中返回。 */
export function factoryDiagnosticLocation(
  diagnostic: {field: string; kind: string; start_char?: number; end_char?: number},
  text: string,
) {
  const chars = Array.from(text);
  const total = chars.length;
  const clamp = (value: number | undefined, fallback: number) => {
    const number = value === undefined || !Number.isSafeInteger(value) ? fallback : value;
    return Math.max(0, Math.min(total, number));
  };
  const breakRange = ['break_inside_reading', 'break_inside_ordinal', 'break_inside_word'];
  if (diagnostic.field === 'breaks' && !breakRange.includes(diagnostic.kind)) {
    if (diagnostic.end_char === undefined && diagnostic.start_char === undefined) return null;
    const point = clamp(diagnostic.end_char ?? diagnostic.start_char, 0);
    const from = Math.max(0, point - 12);
    const to = Math.min(total, point + 12);
    return {
      position: `原文第 ${point} 字之后`,
      before: chars.slice(from, point).join(''),
      target: '',
      after: chars.slice(point, to).join(''),
      empty: false,
    };
  }
  if (diagnostic.start_char === undefined && diagnostic.end_char === undefined) return null;
  const start = clamp(diagnostic.start_char, 0);
  const end = Math.max(start, clamp(diagnostic.end_char, start));
  const excerpt = factoryWarningExcerpt(chars, start, end, 60);
  const from = Math.max(0, start - 12);
  const to = Math.min(total, end + 12);
  return {
    position: excerpt.position,
    before: chars.slice(from, start).join(''),
    target: chars.slice(start, end).join(''),
    after: chars.slice(end, to).join(''),
    empty: excerpt.empty,
  };
}

export function factoryTimeLabel(ms: number): string {
  const total = Math.max(0, Math.round(Number.isFinite(ms) ? ms : 0));
  const sec = Math.floor(total / 1000), min = Math.floor(sec / 60);
  return `${min}:${String(sec % 60).padStart(2, '0')}.${String(Math.floor((total % 1000) / 10)).padStart(2, '0')}`;
}

export function factoryWarningTime(start: number, end: number): string {
  if (!Number.isFinite(start) || !Number.isFinite(end)) return '';
  const a = Math.max(0, Math.min(start, end)), b = Math.max(0, Math.max(start, end));
  if (b <= a) return `瞬时位置 ${factoryTimeLabel(a)}`;
  return `${factoryTimeLabel(a)}–${factoryTimeLabel(b)}`;
}

export function factoryReadingLimit(modelKey?: string): number {
  return modelKey === 'cosyvoice3' ? 88 : 90;
}

export function hasBreezeMarker(text: string): boolean {
  return /[\[\]]|<[A-Za-z0-9_]+>/.test(text);
}

const HAN_CHAR = /^[\u3400-\u9fff]$/u;
const ALNUM_CHAR = /^[\p{L}\p{N}]$/u;
const DIGIT_CHAR = /^\p{Nd}$/u;
const JOIN_CHARS = ".'’-_&@/\u2010\u2011\u2012\u2013\u2014\u2015\uFF0D";
const INITIAL = /^(?:zh|ch|sh|[bpmfdtnlgkhjqxrzcsyw])$/;
const isHan = (c: string) => HAN_CHAR.test(c);
const isAlnum = (c: string) => ALNUM_CHAR.test(c);
const isLatin = (c: string) => isAlnum(c) && !isHan(c);

/** 按原文码点复现语音工厂 `speedlab/common.py` 中的 `latin_end` 规则。 */
export function factoryLatinEnd(chars: readonly string[], start: number): number | null {
  if (start >= chars.length || !isLatin(chars[start])) return null;
  let j = start + 1;
  while (j < chars.length) {
    const c = chars[j];
    if (isLatin(c)) { j++; continue; }
    const nxt = chars[j + 1];
    const prev = chars[j - 1];
    if (JOIN_CHARS.includes(c) && nxt !== undefined && isLatin(nxt)) { j += 2; continue; }
    if ((c === ',' || c === ':') && DIGIT_CHAR.test(prev) && nxt !== undefined && DIGIT_CHAR.test(nxt)) { j += 2; continue; }
    if ((c === '+' || c === '#') && (isAlnum(prev) || prev === '+' || prev === '#')) { j++; continue; }
    if (c === '%' && DIGIT_CHAR.test(prev)) { j++; continue; }
    break;
  }
  return j;
}

function validFinal(syllable: string): boolean {
  if (!syllable || INITIAL.test(syllable)) return false;
  let prev = '';
  for (const letter of Array.from(syllable.normalize('NFD'))) {
    const ok = /^[a-z]$/.test(letter)
      || letter === '\u0304' || letter === '\u0301' || letter === '\u030c' || letter === '\u0300'
      || (letter === '\u0308' && prev === 'u');
    prev = letter;
    if (!ok) return false;
  }
  return true;
}

/** 每个方括号拼音替代一个汉字，其余字符必须与朗读文本逐一相同。 */
function validSpelling(spoken: string, phonetic: string): boolean {
  const spokenChars = Array.from(spoken);
  const prompt = Array.from(phonetic);
  let si = 0, pi = 0;
  while (si < spokenChars.length) {
    if (pi < prompt.length && prompt[pi] === spokenChars[si]) { si++; pi++; continue; }
    if (!isHan(spokenChars[si]) || prompt[pi] !== '[') return false;
    let close = prompt.indexOf(']', pi + 1);
    if (close < 0) return false;
    const content = prompt.slice(pi + 1, close);
    if (content.includes('[')) return false;
    if (INITIAL.test(content.join(''))) {
      if (prompt[close + 1] !== '[') return false;
      const end = prompt.indexOf(']', close + 2);
      if (end < 0) return false;
      const final = prompt.slice(close + 2, end);
      if (final.includes('[') || !validFinal(final.join(''))) return false;
      pi = end + 1;
    } else {
      if (!validFinal(content.join(''))) return false;
      pi = close + 1;
    }
    si++;
  }
  return pi === prompt.length;
}

export function factoryRuleValidation(readings: readonly FactoryReading[], breaks: readonly FactoryBreak[], text: string, revisionId: string, charCount: number, modelKey?: string, stage: 'draft' | 'submit' = 'submit'): string {
  if (!revisionId || text.length === 0) return '原文尚未读取，请稍后重试。';
  const chars = Array.from(text);
  if (chars.length !== charCount) return '原文版本字数不一致，请刷新原文后重试。';
  const limit = factoryReadingLimit(modelKey);
  const breeze = modelKey === BREEZE_MODEL_KEY;
  const seenBreak = new Set<number>();
  for (const b of breaks) {
    if (!Number.isSafeInteger(b.end_char) || b.end_char < 1 || b.end_char > charCount) return '停顿必须位于原文文字之间。';
    if (!Number.isSafeInteger(b.pause_ms) || b.pause_ms < 0 || b.pause_ms > 3000) return '停顿需为 0–3000 毫秒的整数。';
    if (seenBreak.has(b.end_char)) return '同一个位置只能设置一次停顿。';
    seenBreak.add(b.end_char);
  }
  let previous = 0;
  for (const r of readings) {
    if (!Number.isSafeInteger(r.start_char) || !Number.isSafeInteger(r.end_char) || r.start_char < 0 || r.end_char <= r.start_char || r.end_char > charCount) return '读音范围必须位于原文之内。';
    if (r.start_char < previous) return '读音范围不能重叠。';
    previous = r.end_char;
    const span = chars.slice(r.start_char, r.end_char);
    if (span.some(c => c === '\n' || c === '\r')) return '读音范围不能跨行。';
    if (span.every(c => c.trim() === '')) return '读音范围不能只有空白。';
    for (const b of breaks) {
      if (b.end_char > r.start_char && b.end_char < r.end_char) return '停顿不能落在读音范围中间，请把停顿移到读音范围之外。';
    }
    if (!r.spoken || !r.spoken.trim()) return '请填写希望听到的读法。';
    if (/[\[\]\r\n]/.test(r.spoken)) return '希望读法不能包含方括号或换行。';
    if (breeze && hasBreezeMarker(r.spoken)) return 'Breeze TTS 2 的希望读法不能包含控制标记，请改用自然朗读的文字。';
    if (!Array.from(r.spoken).some(isAlnum)) return '希望读法需包含可朗读的字母、数字或汉字。';
    if (Array.from(r.spoken).length > limit) return `单条读音不能超过 ${limit} 个字。`;
    if (r.phonetic != null) {
      const phonetic = Array.from(r.phonetic);
      if (phonetic.length === 0 || phonetic.length > limit || /[\r\n]/.test(r.phonetic)) return `注音提示需为 1–${limit} 个字符且不能换行。`;
      if (!validSpelling(r.spoken, r.phonetic)) return '注音提示只能替换“希望读作”中的汉字，其余字符需与“希望读作”一致；请检查方括号拼音，或留空使用原字。';
    }
  }
  const ordered = [...readings].sort((a, b) => a.start_char - b.start_char || a.end_char - b.end_char);
  const breakAt = new Set(breaks.map(b => b.end_char));
  let i = 0;
  let ri = 0;
  let speech = ordered.length > 0;
  while (i < chars.length) {
    while (ri < ordered.length && ordered[ri].start_char < i) ri++;
    if (ri < ordered.length && ordered[ri].start_char === i) {
      i = ordered[ri].end_char;
      ri++;
      continue;
    }
    const nextReading = ri < ordered.length ? ordered[ri].start_char : Infinity;
    const c = chars[i];
    if (DIGIT_CHAR.test(c) && i > 0 && chars[i - 1] === '第') {
      let digits = 0;
      while (i + digits < chars.length && /^[0-9]$/.test(chars[i + digits])) digits++;
      const suffix = chars[i + digits];
      const cutByReading = nextReading > i && nextReading < i + digits;
      if (digits >= 1 && digits <= 4 && suffix !== undefined && '章节回卷部篇'.includes(suffix) && !cutByReading) {
        for (let k = i + 1; k < i + digits; k++) {
          if (breakAt.has(k)) return `停顿不能落在原文第 ${i + 1}–${i + digits} 字的自动章节序号中间，请把停顿移到序号之外。`;
        }
        i += digits;
        speech = true;
        continue;
      }
    }
    if (isLatin(c)) {
      const end = factoryLatinEnd(chars, i) ?? i + 1;
      const j = Math.min(end, nextReading);
      const badBreak = breaks.filter(b => b.end_char > i && b.end_char < j).sort((a, b) => a.end_char - b.end_char)[0];
      if (badBreak) return `停顿不能落在原文第 ${i + 1}–${j} 字的词或数字中间（第 ${badBreak.end_char} 字之后），请把停顿移到该词或数字串之外。`;
      if (j - i > limit) return `原文第 ${i + 1}–${j} 字的连续字母或数字超过模型单次上限 ${limit} 个字，请用空格或标点分隔，或为该段设置较短的读音。`;
      i = j;
      speech = true;
      continue;
    }
    if (isAlnum(c)) speech = true;
    i++;
  }
  if (!speech) return '本节正文没有可朗读的字母、数字或汉字，请补充正文或为符号设置读音后重试。';
  // 允许逐条替换原文中多个标记。生成面板始终按完整读法检查能否提交。
  if (stage === 'submit' && breeze && (/[<\[\]]/.test(text) || readings.some(r => r.spoken.includes('<')))) {
    // 保持原文下标，按实际读法和停顿检查标记。注音提示不参与朗读文本拼接。
    for (const r of readings) {
      chars.fill('', r.start_char, r.end_char);
      chars[r.start_char] = r.spoken;
    }
    for (const b of breaks) chars[b.end_char - 1] += '\n';
    if (hasBreezeMarker(chars.join(''))) return 'Breeze TTS 2 不支持朗读半角方括号或 <ins_bos> 等控制标记，请修改正文或为相应位置指定读音。';
  }
  return '';
}
