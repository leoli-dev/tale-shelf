import type {operations} from '../../api/schema';

export type FactoryQualityMeta = operations['get_factory_quality']['responses'][200]['content']['application/json'];
export type FactoryWarningPage = operations['list_factory_warnings']['responses'][200]['content']['application/json'];
export type FactoryWarningItem = FactoryWarningPage['items'][number];
export type FactoryQualitySummary = FactoryQualityMeta['summary'];
type RecordLike = Record<string, unknown>;

function record(value: unknown): value is RecordLike {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
function count(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}
function nonempty(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0;
}
function summaryView(value: unknown): FactoryQualitySummary {
  if (!record(value)
    || !count(value.total_chars) || !count(value.failed_chars) || !count(value.failed_segments)
    || typeof value.failed_char_percent !== 'number' || !Number.isFinite(value.failed_char_percent) || value.failed_char_percent < 0 || value.failed_char_percent > 100
    || typeof value.max_failed_char_percent !== 'number' || !Number.isFinite(value.max_failed_char_percent) || value.max_failed_char_percent < 0 || value.max_failed_char_percent > 100
    || value.failed_chars > value.total_chars
    || value.failed_segments > value.failed_chars) {
    throw Error('质检摘要不完整，请重新读取。');
  }
  return value as unknown as FactoryQualitySummary;
}
const units = {offset_unit: 'unicode_codepoint', utf16_unit: 'utf16_code_unit', time_unit: 'millisecond'} as const;
export function factoryQualityMetaView(value: unknown, renditionId: string): FactoryQualityMeta {
  if (!record(value)
    || value.rendition_id !== renditionId
    || !nonempty(value.revision_id)
    || !['passed', 'passed_with_warnings'].includes(String(value.verdict))
    || !count(value.warning_count)
    || !count(value.duration_ms) || value.duration_ms < 1
    || !count(value.samples) || value.samples < 1
    || !Array.isArray(value.report_parts) || !value.report_parts.every(p => ['timeline', 'quality'].includes(String(p)))
    || value.offset_unit !== units.offset_unit || value.utf16_unit !== units.utf16_unit || value.time_unit !== units.time_unit) {
    throw Error('质检信息没有加载出来，请重新读取。');
  }
  summaryView(value.summary);
  if (value.verdict === 'passed' && value.warning_count !== 0) throw Error('质检警告数量不一致，请重新读取。');
  return value as unknown as FactoryQualityMeta;
}

export function factoryWarningItemView(value: unknown): FactoryWarningItem {
  if (!record(value)
    || !count(value.ordinal) || !count(value.chunk)
    || !count(value.attempt) || value.attempt < 1 || value.attempt > 5
    || typeof value.aligned !== 'boolean' || !count(value.marks)
    || !count(value.start_char) || !count(value.end_char) || value.end_char < 1
    || !count(value.start_utf16) || !count(value.end_utf16)
    || !count(value.start_ms) || !count(value.end_ms)
    || !count(value.chars) || !count(value.repair_round)
    || !Array.isArray(value.reasons) || !value.reasons.length || !value.reasons.every(nonempty)
    || !(value.restored === null || record(value.restored) && count(value.restored.segments) && count(value.restored.reused))) {
    throw Error('质检警告没有加载出来，请重新读取。');
  }
  return value as unknown as FactoryWarningItem;
}

export function factoryWarningPageView(value: unknown, renditionId: string, revisionId?: string): FactoryWarningPage {
  if (!record(value)
    || value.rendition_id !== renditionId
    || !nonempty(value.revision_id)
    || (revisionId !== undefined && value.revision_id !== revisionId)
    || !Array.isArray(value.items)
    || !count(value.total)
    || !(value.next_after === null || count(value.next_after))
    || value.offset_unit !== units.offset_unit || value.utf16_unit !== units.utf16_unit || value.time_unit !== units.time_unit) {
    throw Error('质检警告列表没有加载出来，请重新读取。');
  }
  value.items.forEach(factoryWarningItemView);
  return value as unknown as FactoryWarningPage;
}

export function factoryQualityVerdictLabel(verdict: FactoryQualityMeta['verdict']): string {
  return verdict === 'passed_with_warnings' ? '有警告但仍可播放' : '质检通过';
}

export function factoryQualityHeadline(meta: FactoryQualityMeta): string {
  if (meta.verdict === 'passed') return '全部朗读片段通过质检。';
  if (meta.warning_count === 0) return '质检要求复核，但没有可显示的警告位置。';
  return `有 ${meta.warning_count} 处朗读警告需要复核；音频完整可用。`;
}
