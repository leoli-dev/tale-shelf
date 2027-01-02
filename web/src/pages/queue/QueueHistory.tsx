import {Fragment, useEffect, useRef, type ReactNode} from 'react';
import type {useQueueHistory} from '../../features/queue/useQueueHistory';
import {finishedTime, historyBatchEntries, historyBatchTag, historyGroups, type Job} from '../../features/queue/data';
import {Banner} from '../../ui/Banner';
import {BookCover} from '../../ui/BookCover';
import {Button} from '../../ui/Button';
import {JobRow} from './JobRow';
import {bookLink,chapterLink} from './QueueLinks';
import type {ReturnTypeOfReorder} from '../../features/reorder/types';
import './QueueHistory.css';

export function QueueHistoryPager({history, children}: {
  history: ReturnType<typeof useQueueHistory>;
  children: ReactNode;
}) {
  const {items, loading, stale, error, next_cursor, extending, refresh, more} = history;
  const footer = useRef<HTMLDivElement>(null);
  const autoLoad = typeof IntersectionObserver !== 'undefined';
  const canLoad = !!next_cursor && !loading && !stale && !error;

  useEffect(() => {
    if (!autoLoad || !canLoad || !footer.current) return;
    let active = true;
    const observer = new IntersectionObserver(entries => {
      if (!active || !entries.some(entry => entry.isIntersecting)) return;
      // Ignore repeated notifications before React commits the loading state.
      active = false;
      void more();
    }, {rootMargin: '0px 0px 400px 0px'});
    observer.observe(footer.current);
    return () => {
      active = false;
      observer.disconnect();
    };
  }, [autoLoad, canLoad, more]);

  return <>
    <div aria-busy={loading} inert={(stale || (loading && !extending)) && items.length > 0}>{children}</div>
    {(next_cursor || items.length > 20) && <div ref={footer} className="queue-history-more">
      {extending && error ? <Banner kind="warn">{error}<Button onClick={refresh}>重新读取</Button></Banner> : <>
        <span role="status">{loading && extending ? '正在读取更早的任务…' : `已显示${next_cursor ? '' : '全部'} ${items.length} 条`}</span>
        {!autoLoad && next_cursor && <Button disabled={!canLoad} onClick={more}>加载更多</Button>}
      </>}
    </div>}
  </>;
}

export function QueueHistory({items, reorder, busy, act, batchRetry}: {
  items: Job[];
  reorder: ReturnTypeOfReorder;
  busy: boolean;
  act: (job: Job, action: 'pause'|'resume'|'cancel'|'retry'|'retry_full') => void;
  batchRetry?: (batchId: string) => Promise<void>;
}) {
  return <div className="queue-history">
    {historyGroups(items).map(({first: job, count, last, chapters}) => {
      const groupJobs = chapters.flat();
      const batchEntries = batchRetry ? historyBatchEntries(groupJobs) : [];
      const multiBatch = batchEntries.length > 1;
      return <section className="queue-history-group" key={job.id}>
        <header>
          <BookCover title={job.book_title ?? ''} src={job.book_cover_url ?? undefined} variant="shelf"/>
          <span className="t">
            <a className="book" href={bookLink(job)} title={job.book_title ?? undefined}>{job.book_title}</a>
            <small>当前显示 {count} 节 · 最近 {finishedTime(last)}</small>
          </span>
          <a className="ts-button p0-small" href={bookLink(job)}>打开书页</a>
        </header>
        {batchRetry && batchEntries.length > 0 && <div className="queue-history-batches" role="group" aria-label="整批重试失败任务">
          <small id={`batch-retry-scope-${job.id}`}>整批重试会处理该批次所有可重试的失败任务，包括筛选范围外和未加载的任务。语音工厂可能执行完全重试并再次计费。</small>
          {batchEntries.map(entry => <Button
            key={entry.id}
            className="p0-small"
            data-batch-id={entry.id}
            aria-describedby={`batch-retry-scope-${job.id}`}
            disabled={busy || entry.retryable === 0}
            title={busy ? '正在处理，请稍候' : entry.retryable === 0 ? '当前显示的任务需先清理或逐节处理，可清除筛选或加载更多记录' : '重试整批可重试的失败任务，包括未显示的任务，可能完全重试并再次计费'}
            onClick={() => void batchRetry(entry.id).catch(() => {})}
          >
            {multiBatch ? `${entry.shortLabel} · 整批重试` : '重试本批失败'}
          </Button>)}
        </div>}
        <div className="queue-history-chapters">
          {chapters.map(rows => <Fragment key={rows[0].id}>
            <h3><a href={chapterLink(rows[0])} title={rows[0].chapter_title ?? undefined}>{rows[0].chapter_title}</a></h3>
            <ul className="p0-jobs">
              {rows.map(row => <JobRow key={row.id} job={row} batchTag={historyBatchTag(batchEntries, row.batch_id)} reorder={reorder} busy={busy} act={act}/>)}
            </ul>
          </Fragment>)}
        </div>
      </section>;
    })}
  </div>;
}
