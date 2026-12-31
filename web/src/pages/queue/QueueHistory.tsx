import {Fragment, type ReactNode} from 'react';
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

  return <>
    <div aria-busy={loading} inert={(loading || stale) && items.length > 0}>{children}</div>
    {(next_cursor || items.length > 20) && <div className="queue-history-more">
      {extending && error ? <Banner kind="warn">{error}<Button onClick={refresh}>重新读取</Button></Banner> : <>
        <span role="status">{`已显示${next_cursor ? '' : '全部'} ${items.length} 条`}</span>
        {next_cursor && <Button disabled={loading || stale} title={loading ? '正在读取更早的任务' : undefined} onClick={more}>
          {loading ? '正在读取…' : '显示更早的 20 条'}
        </Button>}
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
            <small>{count} 节 · 最近 {finishedTime(last)}</small>
          </span>
          {batchRetry && batchEntries.length === 1 && (() => {
            const entry = batchEntries[0];
            return <Button
              key={entry.id}
              className="p0-small"
              data-batch-id={entry.id}
              disabled={busy || entry.retryable === 0}
              title={busy ? '正在处理，请稍候' : entry.retryable === 0 ? '当前失败任务需先清理或逐节处理' : '统一重试该批次内全部可重试的失败任务'}
              onClick={() => void batchRetry(entry.id).catch(() => {})}
            >
              重试本批失败
            </Button>;
          })()}
          <a className="ts-button p0-small" href={bookLink(job)}>打开书页</a>
        </header>
        {batchRetry && multiBatch && <div className="queue-history-batches" role="group" aria-label="同书各批次失败重试">
          {batchEntries.map(entry => <Button
            key={entry.id}
            className="p0-small"
            data-batch-id={entry.id}
            disabled={busy || entry.retryable === 0}
            title={busy ? '正在处理，请稍候' : entry.retryable === 0 ? `${entry.shortLabel}当前失败任务需先清理或逐节处理` : `统一重试${entry.shortLabel}内全部可重试的失败任务（当前显示 ${entry.retryable}/${entry.total} 节）`}
            onClick={() => void batchRetry(entry.id).catch(() => {})}
          >
            {entry.retryable === entry.total
              ? `重试${entry.shortLabel} 失败（${entry.total} 节）`
              : `重试${entry.shortLabel} 失败（可重试 ${entry.retryable}/${entry.total} 节）`}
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
