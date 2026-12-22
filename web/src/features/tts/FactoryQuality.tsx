import {useEffect,useMemo,useRef,useState} from 'react';
import type {Api} from '../library/data';
import {detail as detailView, text as textView, type Detail} from '../library/data';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {Icon} from '../../ui/Icon';
import {useOptionalPlayer} from '../player/PlayerProvider';
import {locateFactoryWarning, type WarningLocateTarget} from '../reading/warning-locate';
import {
  factoryReasonLabels,
  factorySummaryText,
  factoryWarningExcerpt,
  factoryWarningTime,
  formatPercentNumber,
} from './factory';
import {
  factoryQualityHeadline,
  factoryQualityMetaView,
  factoryQualityVerdictLabel,
  factoryWarningPageView,
  type FactoryQualityMeta,
  type FactoryWarningItem,
} from './factory-quality';
import './FactoryUI.css';

export type FactoryQualityTarget = {
  renditionId: string;
  sectionId: string;
  title: string;
  revisionId?: string;
  revisionNumber?: number;
  isCurrentRevision?: boolean;
  verdict?: 'passed' | 'passed_with_warnings' | null;
  warningCount?: number | null;
};

type WarningsState = {loaded: boolean; loading: boolean; items: FactoryWarningItem[]; total: number; nextAfter: number | null; error: string};

function initialWarnings(): WarningsState {
  return {loaded: false, loading: false, items: [], total: 0, nextAfter: null, error: ''};
}

function durationLabel(ms: number): string {
  const seconds = Math.floor(ms / 1000), minutes = Math.floor(seconds / 60) % 60, hours = Math.floor(seconds / 3600);
  if (ms > 0 && seconds === 0) return '不足 1 秒';
  return (hours ? `${hours} 小时 ` : '') + (minutes ? `${minutes} 分 ` : '') + `${seconds % 60} 秒`;
}

export function FactoryQualitySheet({target, api, close, onLocate}: {target: FactoryQualityTarget; api: Api; close: () => void; onLocate?: () => void}) {
  const player = useOptionalPlayer();
  const [meta, setMeta] = useState<FactoryQualityMeta | null>(null);
  const [metaError, setMetaError] = useState('');
  const [metaRetry, setMetaRetry] = useState(0);
  const [info, setInfo] = useState<Detail | null>(null);
  const [infoError, setInfoError] = useState('');
  const [warnings, setWarnings] = useState<WarningsState>(initialWarnings);
  const [text, setText] = useState<{revisionId: string; number: number; chars: string[]; text: string} | null>(null);
  const [textLoading, setTextLoading] = useState(false);
  const [textError, setTextError] = useState('');
  const [textRetry, setTextRetry] = useState(0);
  const textInFlight = useRef(false);

  useEffect(() => {
    const abort = new AbortController();
    setMeta(null);setMetaError('');setInfo(null);setInfoError('');setWarnings(initialWarnings());setText(null);setTextLoading(false);setTextError('');
    void api.request('/audio/{id}/quality', {pathParams: {id: target.renditionId}, signal: abort.signal})
      .then(value => {if (!abort.signal.aborted) setMeta(factoryQualityMetaView(value, target.renditionId));})
      .catch(() => {if (!abort.signal.aborted) setMetaError('质检信息没有加载出来，请重新读取。');});
    void api.request('/sections/{id}', {pathParams: {id: target.sectionId}, signal: abort.signal})
      .then(value => {if (!abort.signal.aborted) setInfo(detailView(value));})
      .catch(() => {if (!abort.signal.aborted) setInfoError('所属节信息没有加载出来，无法跳转到原文；仍可查看质检摘要。');});
    return () => abort.abort();
  }, [api, target.renditionId, target.sectionId, metaRetry]);

  useEffect(() => {
    if (!meta || !warnings.loaded || text || textError || textInFlight.current) return;
    let active = true;
    textInFlight.current = true;
    setTextLoading(true);setTextError('');
    void api.request('/sections/{id}/text', {pathParams: {id: target.sectionId}, query: {revision_id: meta.revision_id}})
      .then(raw => {
        if (!active) return;
        const value = textView(raw);
        if (value.revision_id !== meta.revision_id) throw Error('revision mismatch');
        setText({revisionId: value.revision_id, number: value.number, chars: Array.from(value.text), text: value.text});
      })
      .catch(() => {if (active) setTextError('对应版本的原文没有读取出来，暂时无法显示原文摘录。');})
      .finally(() => {textInFlight.current = false; if (active) setTextLoading(false);});
    return () => {active = false; textInFlight.current = false;};
  }, [api, meta, warnings.loaded, target.sectionId, text, textError, textRetry]);

  async function loadWarnings(more: boolean) {
    if (!meta || warnings.loading) return;
    if (more && warnings.nextAfter === null) return;
    setWarnings(previous => ({...previous, loading: true, error: ''}));
    try {
      const raw = await api.request('/audio/{id}/quality/warnings', {
        pathParams: {id: meta.rendition_id},
        query: {
          limit: '50',
          ...(more && warnings.nextAfter !== null ? {after: String(warnings.nextAfter)} : {}),
        },
      });
      const page = factoryWarningPageView(raw, meta.rendition_id, meta.revision_id);
      setWarnings(previous => {
        const items = more
          ? [...previous.items, ...page.items.filter(item => !previous.items.some(existing => existing.ordinal === item.ordinal))]
          : page.items;
        return {...previous, loaded: true, loading: false, items, total: page.total, nextAfter: page.next_after, error: ''};
      });
    } catch {
      setWarnings(previous => ({...previous, loading: false, error: more ? '更早的警告没有加载出来，请重试。' : '警告列表没有加载出来，请重新读取。'}));
    }
  }

  const isCurrentRevision = !!info && !!meta && info.current_revision.id === meta.revision_id;
  const frozenNumber = text?.number ?? target.revisionNumber;
  const metaSummary = meta ? factorySummaryText(meta.summary) : '';
  const warningHeading = useMemo(() => meta ? `${meta.warning_count} 处警告` : '', [meta]);

  function locate(item: FactoryWarningItem) {
    if (!meta || !info) return;
    const locateTarget: WarningLocateTarget = {
      bookId: info.book_id,
      chapterId: info.chapter_id,
      sectionId: info.id,
      renditionId: meta.rendition_id,
      revisionId: meta.revision_id,
      isCurrentRevision: info.current_revision.id === meta.revision_id,
      startChar: item.start_char,
      endChar: item.end_char,
      startMs: item.start_ms,
      endMs: item.end_ms,
    };
    close();
    onLocate?.();
    locateFactoryWarning(locateTarget, player);
  }

  return <Sheet open wide sheet title="质检与警告" subtitle={target.title} subtitleKind="book" onClose={close} className="generate-sheet quality-sheet factory-quality-sheet">
    <div className="body">
      {metaError && !meta && <Banner kind="warn">{metaError}<Button disabled={false} onClick={() => setMetaRetry(n => n + 1)}>重新读取质检</Button></Banner>}
      {!meta && !metaError && <p role="status">正在读取质检信息…</p>}
      {meta && <>
        <section className="section" aria-label="质检摘要">
          <h3>本节质检状态</h3>
          <span className={`factory-quality-verdict ${meta.verdict === 'passed_with_warnings' ? 'is-warning' : ''}`}>
            <Icon name={meta.verdict === 'passed_with_warnings' ? 'warning' : 'check'}/>
            {meta.verdict === 'passed_with_warnings' ? '可播放 · 有警告' : '可播放 · 质检通过'}
          </span>
          <p className="factory-quality-summary">{factoryQualityHeadline(meta)}</p>
          <dl className="factory-quality-stats-grid">
            <div><dt>质检结论</dt><dd>{factoryQualityVerdictLabel(meta.verdict)}</dd></div>
            <div><dt>警告数量</dt><dd>{meta.warning_count} 处</dd></div>
            <div><dt>未通过质检字数</dt><dd>{meta.summary.failed_chars} / {meta.summary.total_chars} 字</dd></div>
            <div><dt>未通过占比 / 上限</dt><dd>{formatPercentNumber(meta.summary.failed_char_percent)}% / {formatPercentNumber(meta.summary.max_failed_char_percent)}%</dd></div>
            <div><dt>未通过片段</dt><dd>{meta.summary.failed_segments} 段</dd></div>
            <div><dt>整节时长</dt><dd>{durationLabel(meta.duration_ms)}</dd></div>
          </dl>
          <p className="factory-quality-stats">{metaSummary}。{meta.verdict === 'passed_with_warnings' ? '警告表示这些片段需要复核，不代表一定读错；音频仍可完整播放。' : '录制与时间轴均已校验通过，可正常播放和跟读。'}</p>
          {meta.report_parts.length > 0 && <p className="factory-quality-note">已保存报告：{meta.report_parts.map(part => part === 'timeline' ? '时间轴' : '质检报告').join('、')}。</p>}
        </section>
        <section className="section" aria-label="质检警告">
          <h3>{warningHeading}</h3>
          {meta.warning_count === 0 ? <p role="status">{meta.verdict === 'passed' ? '本次朗读没有警告。' : '质检有警告标记，但没有可显示的警告位置。'}</p> : <>
            {!warnings.loaded && !warnings.loading && !warnings.error && <>
              <p>有 {meta.warning_count} 处朗读警告需要复核；警告列表按需加载，避免一次读取大量内容。</p>
              <div className="factory-quality-actions"><Button variant="primary" onClick={() => void loadWarnings(false)}>加载警告列表</Button></div>
            </>}
            {warnings.loading && !warnings.loaded && <p role="status">正在加载警告列表…</p>}
            {warnings.error && <Banner kind="warn">{warnings.error}<Button disabled={warnings.loading} onClick={() => void loadWarnings(warnings.loaded)}>重试</Button></Banner>}
            {warnings.loaded && <>
              {textLoading && <p role="status">正在读取对应版本的原文…</p>}
              {textError && <Banner kind="warn">{textError}<Button disabled={textLoading} onClick={() => {setTextError('');setTextRetry(n => n + 1);}}>读取原文</Button></Banner>}
              {infoError && <Banner kind="warn">{infoError}</Banner>}
              {warnings.items.length === 0 ? <p role="status">没有可显示的警告位置。</p> : <ol className="factory-warning-list">
                {warnings.items.map(item => {
                  const excerpt = text && text.revisionId === meta.revision_id ? factoryWarningExcerpt(text.chars, item.start_char, item.end_char) : null;
                  const canLocate = !!info;
                  return <li className="factory-warning-item" key={`${item.ordinal}-${item.start_char}-${item.start_ms}`}>
                    <div className="factory-warning-head">
                      <b>警告 {item.ordinal + 1} / {warnings.total}</b>
                      <span className="factory-warning-time">{factoryWarningTime(item.start_ms, item.end_ms)}</span>
                    </div>
                    {excerpt ? <blockquote className="factory-warning-quote">{excerpt.empty ? '（该位置为空白）' : `「${excerpt.text}」`}</blockquote> : !textLoading && !textError && <p className="factory-warning-meta">正在等待原文摘录…</p>}
                    <p className="factory-warning-meta">
                      {excerpt ? excerpt.position : `原文第 ${item.start_char + 1}–${item.end_char} 字`} · 涉及 {item.chars} 字
                      {item.repair_round > 0 ? ` · 补录第 ${item.repair_round} 轮` : ''}
                      {item.restored ? ` · 由原句恢复（覆盖 ${item.restored.segments} 段）` : ''}
                    </p>
                    <ul className="factory-warning-reasons">{factoryReasonLabels(item.reasons).map(label => <li key={label}>{label}</li>)}</ul>
                    {!isCurrentRevision && info && <p className="factory-quality-note">这一版对应旧正文{frozenNumber ? `（第 ${frozenNumber} 版）` : ''}；原文位置只适用于原修订，将打开该版本并试听，不会套用到当前正文。</p>}
                    <div className="factory-quality-actions">
                      <Button variant="primary" className="p0-small" disabled={!canLocate} title={!canLocate ? (infoError || '所属节信息尚未加载') : undefined} onClick={() => locate(item)}>
                        <Icon name="play"/>&nbsp;{isCurrentRevision ? '定位原文并试听' : '打开原版并试听'}
                      </Button>
                    </div>
                  </li>;
                })}
              </ol>}
              {warnings.loaded && warnings.nextAfter !== null && <div className="factory-quality-actions">
                <Button disabled={warnings.loading} onClick={() => void loadWarnings(true)}>{warnings.loading ? '正在加载…' : `加载更多（还有 ${Math.max(0, warnings.total - warnings.items.length)} 处）`}</Button>
              </div>}
            </>}
          </>}
          {info && meta.verdict === 'passed_with_warnings' && <p className="factory-quality-note">音频仍可完整播放；点击警告会按时间位置试听，并在文字中定位对应原文。</p>}
        </section>
      </>}
    </div>
    <div className="foot">
      <div className="factory-quality-foot-actions">
        <Button disabled={false} onClick={() => setMetaRetry(n => n + 1)}>重新读取质检</Button>
        <Button disabled={false} onClick={close}>关闭</Button>
      </div>
    </div>
  </Sheet>;
}
