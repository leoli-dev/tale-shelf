import {useEffect,useMemo,useRef,useState} from 'react';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {revisionIndex} from '../reading/word-timings';
import {
  factoryDiagnosticLocation,
  factoryRuleValidation,
  factoryReadingLimit,
  factoryWarningExcerpt,
  utf16OffsetToCodepoint,
  type FactoryBreak,
  type FactoryDiagnostic,
  type FactoryReading,
} from './factory';
import './FactoryUI.css';

type Selection = {startUtf16: number; endUtf16: number};

export function FactoryRulesEditor({
  text,
  charCount,
  revisionId,
  modelKey,
  readings,
  breaks,
  onChange,
  disabled = false,
  diagnostic,
}: {
  text: string;
  charCount: number;
  revisionId: string;
  modelKey?: string;
  readings: FactoryReading[];
  breaks: FactoryBreak[];
  onChange: (rules: {readings: FactoryReading[]; breaks: FactoryBreak[]}) => void;
  disabled?: boolean;
  diagnostic?: FactoryDiagnostic;
}) {
  const [open, setOpen] = useState(false);
  const count = readings.length + breaks.length;
  useEffect(() => {
    if (diagnostic && ['text', 'readings', 'breaks'].includes(diagnostic.field)) setOpen(true);
  }, [diagnostic]);
  return (
    <details className="p0-params factory-rules" open={open} onToggle={event => setOpen(event.currentTarget.open)}>
      <summary>
        <b>读音与停顿（可选）</b>
        <span>{count ? `读音 ${readings.length} · 停顿 ${breaks.length}` : '按原文朗读'}</span>
        <Icon name="chevron" />
      </summary>
      {open && (
        <FactoryRulesBody
          text={text}
          charCount={charCount}
          revisionId={revisionId}
          modelKey={modelKey}
          readings={readings}
          breaks={breaks}
          onChange={onChange}
          disabled={disabled}
          diagnostic={diagnostic}
        />
      )}
    </details>
  );
}

function FactoryRulesBody({
  text,
  charCount,
  revisionId,
  modelKey,
  readings,
  breaks,
  onChange,
  disabled,
  diagnostic,
}: {
  text: string;
  charCount: number;
  revisionId: string;
  modelKey?: string;
  readings: FactoryReading[];
  breaks: FactoryBreak[];
  onChange: (rules: {readings: FactoryReading[]; breaks: FactoryBreak[]}) => void;
  disabled: boolean;
  diagnostic?: FactoryDiagnostic;
}) {
  const chars = useMemo(() => Array.from(text), [text]);
  const index = useMemo(() => revisionIndex(text), [text]);
  const readingLimit = factoryReadingLimit(modelKey);
  const sourceRef = useRef<HTMLTextAreaElement>(null);
  const [selection, setSelection] = useState<Selection>({startUtf16: 0, endUtf16: 0});
  const [spoken, setSpoken] = useState('');
  const [phonetic, setPhonetic] = useState('');
  const [pauseMs, setPauseMs] = useState('300');
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const toCodepoint = (offset: number) => index.utf16ToCodepoint.has(offset)
    ? index.utf16ToCodepoint.get(offset)!
    : utf16OffsetToCodepoint(text, offset);
  const startChar = toCodepoint(selection.startUtf16);
  const endChar = toCodepoint(selection.endUtf16);
  const selected = factoryWarningExcerpt(chars, startChar, endChar, 60);
  const hasSelection = endChar > startChar;
  const location = diagnostic && ['text', 'readings', 'breaks'].includes(diagnostic.field)
    ? factoryDiagnosticLocation(diagnostic, text)
    : null;

  useEffect(() => {
    if (!diagnostic || !sourceRef.current) return;
    if (!['text', 'readings', 'breaks'].includes(diagnostic.field)) return;
    if (diagnostic.start_char === undefined && diagnostic.end_char === undefined) return;
    const clamp = (value: number | undefined, fallback: number) => {
      const number = value === undefined || !Number.isSafeInteger(value) ? fallback : value;
      return Math.max(0, Math.min(chars.length, number));
    };
    let first: number;
    let last: number;
    if (diagnostic.field === 'breaks' && !['break_inside_reading', 'break_inside_ordinal', 'break_inside_word'].includes(diagnostic.kind)) {
      first = last = clamp(diagnostic.end_char ?? diagnostic.start_char, 0);
    } else {
      first = clamp(diagnostic.start_char, 0);
      last = Math.max(first, clamp(diagnostic.end_char, first + 1));
    }
    const utf16 = (offset: number) => {
      let value = 0;
      for (let i = 0; i < offset && i < chars.length; i++) value += chars[i].length;
      return value;
    };
    const area = sourceRef.current;
    const startOffset = utf16(first);
    const endOffset = utf16(last);
    if (typeof area.focus === 'function') area.focus({preventScroll: true});
    if (typeof area.setSelectionRange === 'function') area.setSelectionRange(startOffset, endOffset);
    if (typeof area.scrollIntoView === 'function') area.scrollIntoView({block: 'nearest'});
  }, [diagnostic, text, chars]);

  function capture(target: HTMLTextAreaElement) {
    setSelection({startUtf16: target.selectionStart, endUtf16: target.selectionEnd});
    setError('');
    setNotice('');
  }
  function sortReadings(rows: FactoryReading[]) {
    return [...rows].sort((a, b) => a.start_char - b.start_char || a.end_char - b.end_char);
  }
  function sortBreaks(rows: FactoryBreak[]) {
    return [...rows].sort((a, b) => a.end_char - b.end_char);
  }
  function addReading() {
    if (disabled) return;
    setNotice('');
    if (!hasSelection) {
      setError('请先在原文中选中要设置读音的文字。');
      return;
    }
    const excerpt = factoryWarningExcerpt(chars, startChar, endChar, 40);
    if (excerpt.empty) {
      setError('读音范围不能只有空白。');
      return;
    }
    if (chars.slice(startChar, endChar).some(c => c === '\n' || c === '\r')) {
      setError('读音范围不能跨行，请分开设置。');
      return;
    }
    if (readings.some(r => startChar < r.end_char && r.start_char < endChar)) {
      setError('读音范围不能重叠。');
      return;
    }
    if (breaks.some(b => b.end_char > startChar && b.end_char < endChar)) {
      setError('停顿不能落在读音范围中间，请把停顿移到读音范围之外。');
      return;
    }
    const spokenValue = spoken.trim();
    const phoneticValue = phonetic.trim();
    if (!spokenValue) {
      setError('请填写希望听到的读法，例如把“6:05”读作“六点零五分”。');
      return;
    }
    const nextReading: FactoryReading = {
      start_char: startChar,
      end_char: endChar,
      spoken: spokenValue,
      ...(phoneticValue ? {phonetic: phoneticValue} : {}),
    };
    const next = sortReadings([...readings, nextReading]);
    const invalid = factoryRuleValidation(next, breaks, text, revisionId, charCount, modelKey, 'draft');
    if (invalid) {
      setError(invalid);
      return;
    }
    onChange({readings: next, breaks});
    setSpoken('');
    setPhonetic('');
    setError('');
    setNotice(`已添加读音：第 ${startChar + 1}–${endChar} 字读作「${spokenValue}」。`);
  }
  function addBreak() {
    if (disabled) return;
    setNotice('');
    const end = endChar;
    if (end < 1 || end > charCount) {
      setError('请先在原文中选中文字，或把光标放在第 1 个字之后，再添加停顿。');
      return;
    }
    if (breaks.some(b => b.end_char === end)) {
      setError('同一个位置只能设置一次停顿。');
      return;
    }
    if (readings.some(r => r.start_char < end && end < r.end_char)) {
      setError('停顿不能落在读音范围中间。');
      return;
    }
    if (!/^\d+$/.test(pauseMs.trim()) || Number(pauseMs) < 0 || Number(pauseMs) > 3000) {
      setError('停顿需为 0–3000 毫秒的整数。');
      return;
    }
    const next = sortBreaks([...breaks, {end_char: end, pause_ms: Number(pauseMs)}]);
    const invalid = factoryRuleValidation(readings, next, text, revisionId, charCount, modelKey, 'draft');
    if (invalid) {
      setError(invalid);
      return;
    }
    onChange({readings, breaks: next});
    setError('');
    setNotice(`已在原文第 ${end} 字之后添加 ${Number(pauseMs)} 毫秒停顿。`);
  }
  function removeReading(target: number) {
    if (disabled) return;
    onChange({readings: readings.filter((_, i) => i !== target), breaks});
    setNotice('已移除一条读音。');
    setError('');
  }
  function removeBreak(target: number) {
    if (disabled) return;
    onChange({readings, breaks: breaks.filter((_, i) => i !== target)});
    setNotice('已移除一处停顿。');
    setError('');
  }

  return (
    <div className="factory-rules-body">
      <p className="p0-help">先在下方原文中选中文字，再添加读音或停顿。位置会按原文自动计算，不需要填写偏移或 JSON。逐节规则只影响本次生成，不改原文和本书默认。</p>
      <p className="p0-help">未设置的英文单词、缩写、数字和时间日期会按原文直接朗读，无需逐条填写读音；只有需要指定或更正读法时再添加读音。读音可填写英文或数字，注音提示只替换其中的汉字。</p>
      <label className="p0-label" htmlFor="factory-rules-source">本节原文（只读）</label>
      <textarea
        id="factory-rules-source"
        ref={sourceRef}
        className="p0-input factory-source-text"
        readOnly
        value={text}
        spellCheck={false}
        aria-label="本节原文（只读），选中文字后可添加读音或停顿"
        onSelect={event => capture(event.currentTarget)}
        onMouseUp={event => capture(event.currentTarget)}
        onKeyUp={event => capture(event.currentTarget)}
        onTouchEnd={event => capture(event.currentTarget)}
      />
      <p className="factory-selection" role="status">
        {hasSelection
          ? `已选 ${selected.position}：${selected.text || '（空白）'}`
          : selection.startUtf16 > 0
            ? `光标位于${selected.position}`
            : '尚未选中文字；可拖动选择文字，或把光标点在文字之间用于停顿。'}
      </p>
      {location && (
        <p className="factory-diagnostic" role="status">
          <b>{location.position}</b>：{location.before}<mark>{location.target || '（空白）'}</mark>{location.after}
        </p>
      )}
      <fieldset disabled={disabled} className="factory-rules-fields">
        <div className="factory-rule-add">
          <label className="p0-label" htmlFor="factory-reading-spoken">读音 · 希望读作</label>
          <div className="factory-rule-row">
            <input id="factory-reading-spoken" className="p0-input" value={spoken} maxLength={readingLimit} placeholder="例如：六点零五分、kid、2026"
              onChange={event => { setSpoken(event.target.value); setError(''); }} />
            <Button type="button" disabled={disabled} onClick={addReading}>添加读音</Button>
          </div>
          <label className="p0-label" htmlFor="factory-reading-phonetic">注音提示（可选）</label>
          <input id="factory-reading-phonetic" className="p0-input" value={phonetic} maxLength={readingLimit} placeholder="例如 [h][áng]；不确定可留空"
            onChange={event => { setPhonetic(event.target.value); setError(''); }} />
          <p className="p0-help">读音须按原文位置递增且不能重叠；单条最多 {readingLimit} 字。注音提示只替换读音中的汉字，其余字符需与读音一致。读音不会改写原文，只是本次朗读的目标读法。</p>
        </div>
        <div className="factory-rule-add">
          <label className="p0-label" htmlFor="factory-break-pause">停顿 · 毫秒（0–3000）</label>
          <div className="factory-rule-row">
            <input id="factory-break-pause" className="p0-input num" inputMode="numeric" value={pauseMs}
              onChange={event => { setPauseMs(event.target.value); setError(''); }} />
            <Button type="button" disabled={disabled} onClick={addBreak}>添加停顿</Button>
          </div>
          <p className="p0-help">停顿放在所选文字之后；如果只点了光标，则放在光标所在的两个字之间。</p>
        </div>
      </fieldset>
      {error && <p role="alert" className="p0-help tts-field-error">{error}</p>}
      {notice && !error && <p role="status" className="p0-help">{notice}</p>}
      {readings.length > 0 && (
        <section className="factory-rule-list" aria-label="已设置的读音">
          <h4>已设置的读音（{readings.length}）</h4>
          <ul>
            {readings.map((reading, i) => {
              const excerpt = factoryWarningExcerpt(chars, reading.start_char, reading.end_char, 40);
              return (
                <li key={`${reading.start_char}-${reading.end_char}-${i}`}>
                  <span><b>{excerpt.position}</b>「{excerpt.text}」→ 读作「{reading.spoken}」{reading.phonetic ? `（注音 ${reading.phonetic}）` : ''}</span>
                  <Button type="button" className="p0-small" disabled={disabled} aria-label={`移除读音 ${i + 1}`} onClick={() => removeReading(i)}>移除</Button>
                </li>
              );
            })}
          </ul>
        </section>
      )}
      {breaks.length > 0 && (
        <section className="factory-rule-list" aria-label="已设置的停顿">
          <h4>已设置的停顿（{breaks.length}）</h4>
          <ul>
            {breaks.map((brk, i) => {
              const previous = chars[brk.end_char - 1] ?? '';
              return (
                <li key={`${brk.end_char}-${i}`}>
                  <span><b>原文第 {brk.end_char} 字之后</b>停顿 {brk.pause_ms} 毫秒{previous ? `（在「${previous}」后）` : ''}</span>
                  <Button type="button" className="p0-small" disabled={disabled} aria-label={`移除停顿 ${i + 1}`} onClick={() => removeBreak(i)}>移除</Button>
                </li>
              );
            })}
          </ul>
        </section>
      )}
    </div>
  );
}
