/** 语音工厂拒绝输入时，只返回安全的位置坐标诊断。 */
export type FactoryDiagnostic = {
  kind: string;
  field: 'text' | 'readings' | 'breaks' | 'reference_text' | 'config';
  start_char?: number;
  end_char?: number;
  reading_index?: number;
  break_index?: number;
  section_id?: string;
  revision_id?: string;
};

const FIELDS = new Set<FactoryDiagnostic['field']>(['text', 'readings', 'breaks', 'reference_text', 'config']);
const KIND_COPY: Record<string, {problem: string; solution: string}> = {
  text_empty: {problem: '正文为空或只有空白。', solution: '请填写正文后再生成。'},
  text_no_speech: {problem: '本节正文没有可朗读的字母、数字或汉字。', solution: '请补充正文，或为符号设置读音后重试。'},
  text_too_large: {problem: '正文超过 16 MiB 上传上限。', solution: '请拆分章节后重试。'},
  text_control_character: {problem: '正文包含不可见的控制字符。', solution: '请删除该位置字符后重试。'},
  text_reserved_marker: {problem: '正文包含不支持的保留符号（如方括号或 <| 标记）。', solution: '请删除该符号后重试。'},
  reading_out_of_range: {problem: '读音范围超出正文或起点不早于终点。', solution: '请按原文位置重新选择并设置读音。'},
  reading_overlap: {problem: '读音范围重叠或顺序错误。', solution: '请按原文位置递增设置且不要重叠。'},
  reading_multiline: {problem: '读音范围不能跨行。', solution: '请分开为每行设置读音。'},
  reading_blank: {problem: '读音范围不能只有空白。', solution: '请重新选择要设置读音的文字。'},
  reading_spoken_empty: {problem: '读音的“希望读作”不能为空。', solution: '请填写希望听到的读法。'},
  reading_spoken_no_speech: {problem: '读音的“希望读作”需要包含可朗读的字母、数字或汉字。', solution: '请填写希望听到的读法。'},
  reading_spoken_control: {problem: '读音的“希望读作”包含控制字符。', solution: '请删除后重试。'},
  reading_spoken_reserved: {problem: '读音的“希望读作”包含不支持的保留符号。', solution: '请删除后重试。'},
  reading_spoken_forbidden: {problem: '读音的“希望读作”不能包含方括号或换行。', solution: '请删除后重试。'},
  reading_phonetic_empty: {problem: '读音的注音提示不能为空。', solution: '请填写注音或留空。'},
  reading_phonetic_control: {problem: '读音的注音提示包含控制字符。', solution: '请删除后重试或留空。'},
  reading_phonetic_reserved: {problem: '读音的注音提示包含不支持的保留符号。', solution: '请检查方括号和标记后重试。'},
  reading_too_long: {problem: '连续字母、数字或单条读音超过模型单次上限。', solution: '请在原文中用空格或标点分隔，或把读音改短后重试。'},
  reading_phonetic_format: {problem: '注音提示只能替换“希望读作”中的汉字，其余字符需与“希望读作”一致。', solution: '请检查方括号拼音，或留空使用原字。'},
  break_out_of_range: {problem: '停顿位置超出正文范围。', solution: '请把停顿放在正文文字之间。'},
  break_pause_invalid: {problem: '停顿需要是 0–3000 毫秒的整数。', solution: '请调整停顿毫秒数后重试。'},
  break_duplicate: {problem: '同一个位置只能设置一次停顿。', solution: '请移除重复停顿。'},
  break_inside_reading: {problem: '停顿不能落在读音范围中间。', solution: '请把停顿移到读音范围之外。'},
  break_inside_ordinal: {problem: '停顿不能落在自动章节序号中间。', solution: '请把停顿移到序号之外。'},
  break_inside_word: {problem: '停顿不能落在连续的字母或数字中间。', solution: '请把停顿移到该词或数字串之外。'},
  config_revision_invalid: {problem: '正文版本标识无效。', solution: '请刷新正文后重试。'},
  config_speed_invalid: {problem: '语速需要是 0.8–1.3 之间的数字。', solution: '请调整模型参数后重试。'},
  config_limit_invalid: {problem: '未通过质检字数上限需要是 0–100 之间的数字。', solution: '请调整模型参数后重试。'},
  config_invalid: {problem: '整节生成配置无效。', solution: '请检查选项和规则后重试。'},
  reference_empty: {problem: '参考声音的逐字稿为空。', solution: '请修改参考声音的逐字稿后重试。'},
  reference_too_long: {problem: '参考声音的逐字稿超过 2000 字。', solution: '请缩短后重试。'},
  reference_control_character: {problem: '参考声音的逐字稿包含不可见的控制字符。', solution: '请删除该位置字符后重试。'},
  reference_reserved_marker: {problem: '参考声音的逐字稿包含不支持的保留符号。', solution: '请删除该符号后重试。'},
};

/** 仅允许大小受限的结构化字段，不接收错误响应中的自由文本或正文。 */
export function parseFactoryDiagnostic(value: unknown): FactoryDiagnostic | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const raw = value as Record<string, unknown>;
  if (typeof raw.kind !== 'string' || !Object.hasOwn(KIND_COPY, raw.kind)) return undefined;
  if (typeof raw.field !== 'string' || !FIELDS.has(raw.field as FactoryDiagnostic['field'])) return undefined;
  const diagnostic: FactoryDiagnostic = {kind: raw.kind, field: raw.field as FactoryDiagnostic['field']};
  for (const key of ['start_char', 'end_char', 'reading_index', 'break_index'] as const) {
    const number = raw[key];
    if (Number.isSafeInteger(number) && Number(number) >= 0) diagnostic[key] = Number(number);
  }
  for (const key of ['section_id', 'revision_id'] as const) {
    const id = raw[key];
    if (typeof id === 'string' && /^[A-Za-z0-9_.-]{1,128}$/.test(id)) diagnostic[key] = id;
  }
  return diagnostic;
}

function rangeText(diagnostic: FactoryDiagnostic): {where: string; start?: number; end?: number} {
  const {start_char: start, end_char: end, field, kind} = diagnostic;
  const breakRange = kind === 'break_inside_reading' || kind === 'break_inside_ordinal' || kind === 'break_inside_word';
  if (field === 'breaks' && !breakRange) {
    const point = end ?? start;
    return point === undefined
      ? {where: '停顿位置'}
      : {where: `第 ${point} 字之后`};
  }
  if (start !== undefined) {
    const finish = end ?? start + 1;
    const safeFinish = Math.max(start + 1, finish);
    if (field === 'reference_text') return {where: `逐字稿第 ${start + 1}–${safeFinish} 字`, start, end: safeFinish};
    return {where: `第 ${start + 1}–${safeFinish} 字`, start, end: safeFinish};
  }
  return {where: ''};
}

export function factoryDiagnosticMessage(
  diagnostic: FactoryDiagnostic,
  options: {sectionLabel?: string} = {},
): string {
  const copy = KIND_COPY[diagnostic.kind];
  const {where} = rangeText(diagnostic);
  const prefix = options.sectionLabel ? `「${options.sectionLabel.slice(0, 120)}」` : '';
  const reading = diagnostic.reading_index !== undefined
    && (diagnostic.field === 'readings' || diagnostic.kind === 'break_inside_reading')
    ? `第 ${diagnostic.reading_index + 1} 条读音`
    : '';
  const pause = diagnostic.field === 'breaks' && diagnostic.break_index !== undefined
    ? `第 ${diagnostic.break_index + 1} 处停顿`
    : '';
  const focus = [where, reading, pause].filter(Boolean).join(' · ');
  if (!copy) return `${prefix}${focus ? `${focus}：` : ''}本节内容不符合整节生成要求，请按提示修改后重试。`;
  return `${prefix}${focus ? `${focus}：` : ''}${copy.problem}${copy.solution}`;
}
