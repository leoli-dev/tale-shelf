import {AudioDownload} from '../../ui/AudioDownload';
import {FactoryQualityLink,QualityLink} from '../../features/tts/QualityReport';
import {factoryBatchStage,factoryBatchStageLabel,factoryBatchSynthesisPercent,factoryFullRetryAllowed,factoryRetryDecision,formatDeadline,isFactoryJob} from '../../features/tts/factory';
import {qualityBlocked} from '../../features/tts/quality';
import {navigationVisit} from '../../features/navigation/navigation';
import {ReorderHandle} from '../../ui/ReorderHandle';
import type {ReturnTypeOfReorder} from '../../features/reorder/types';
import {QueueLinks} from './QueueLinks';
import {
  usePlayer,
  usePlayerState,
} from "../../features/player/PlayerProvider";
import { jobPresentation, jobProgress } from "../../features/queue/data";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { components } from "../../api/schema";
import { Button } from "../../ui/Button";
import { Icon } from "../../ui/Icon";
import { Progress } from "../../ui/Progress";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import { batchChars, batchTime } from "../../features/tts/batch-copy";
import { finishedTime, type Job } from "../../features/queue/data";
import "./BatchGroup.css";
type Batch = components["schemas"]["BatchGroup"];
type Action = "pause" | "resume" | "cancel" | "retry" | "retry_full";
const unfinished = (j: Job) =>
  ["queued", "running", "paused", "retry_wait"].includes(j.status);
export function BatchGroup({
  batch: b,
  jobs,
  busy,
  health,
  queuePaused,
  act,
  jobAct,
  reorder,
  reorderDisabled,
  dropGroup,
  onDialogChange,
}: {
  dropGroup?:string;
  onDialogChange?:(open:boolean)=>void;
  reorder?:ReturnTypeOfReorder;
  reorderDisabled?:boolean;
  batch: Batch;
  jobs: Job[];
  busy: boolean;
  health?: string;
  queuePaused?: boolean;
  act: (action: Exclude<Action, "retry_full">) => Promise<void>;
  jobAct: (job: Job, action: Action) => void;
}) {
  const player = usePlayer(),
    playerState = usePlayerState();
  const [open, setOpen] = useState(false),
    [limit, setLimit] = useState(50),
    [confirm, setConfirm] = useState(false);
  const dialogOwner=useRef(onDialogChange);dialogOwner.current=onDialogChange;
  useEffect(()=>()=>dialogOwner.current?.(false),[]);
  const disclosure = useRef<HTMLButtonElement>(null);
  const cancellationAccepted = useRef(false);
  const [cancelError,setCancelError]=useState('');
  const cancelTrigger=useRef<HTMLElement|null>(null),focusIntent=useRef(0),openingVisit=useRef(0);
  const restoration=useRef<{visit:number;intent:number;trigger:HTMLElement|null;dialog:Element|null}|null>(null);
  useEffect(()=>{
    const input=()=>{focusIntent.current++;restoration.current=null;};
    const focus=(event:FocusEvent)=>{const ticket=restoration.current,node=event.target;if(ticket&&node instanceof HTMLElement&&node!==document.body&&node!==ticket.trigger&&node!==disclosure.current&&!ticket.dialog?.contains(node))restoration.current=null;};
    document.addEventListener('pointerdown',input,true);document.addEventListener('keydown',input,true);document.addEventListener('focusin',focus,true);
    return()=>{restoration.current=null;document.removeEventListener('pointerdown',input,true);document.removeEventListener('keydown',input,true);document.removeEventListener('focusin',focus,true);};
  },[]);
  useLayoutEffect(()=>{
    if(confirm||!cancellationAccepted.current||!restoration.current)return;
    const ticket=restoration.current;
    const restore=()=>{
      if(restoration.current!==ticket||focusIntent.current!==ticket.intent||navigationVisit().id!==ticket.visit||document.querySelector('dialog[open]'))return;
      const active=document.activeElement,target=disclosure.current;
      if(!target?.isConnected||!target.getClientRects().length)return;
      if(active instanceof HTMLElement&&active!==document.body&&active!==target&&active!==ticket.trigger&&active.isConnected&&active.getClientRects().length&&!active.matches(':disabled')){restoration.current=null;return;}
      target.focus({preventScroll:true});
    };
    // Native close can restore a trigger which React removes later in the same
    // commit. Repair only that owned focus across two frames; any newer input
    // or outside focus immediately cancels the bounded restoration.
    queueMicrotask(restore);requestAnimationFrame(()=>{restore();requestAnimationFrame(()=>{restore();if(restoration.current===ticket)restoration.current=null;cancellationAccepted.current=false;});});
  },[confirm]);

  const done = b.completed,
    failed = b.failed,
    canceled = b.canceled,
    ended = b.active_count === 0,
    canceling = b.status === "canceling",
    held=jobs.filter(j=>j.status==="paused"&&qualityBlocked(j)).length,
    paused = b.status === "paused",
    blocked = paused && held === b.active_count,
    partial = paused && held > 0 && !blocked,
    retryableFailed = jobs.filter(
      (j) =>
        j.status === "failed" &&
        !qualityBlocked(j) &&
        (!isFactoryJob(j) || (!j.needs_disposal && j.phase !== "ready")),
    ).length,
    remaining = b.remaining_chars,
    eta = b.eta_seconds,
    first = jobs[0];
  const factoryBatch = jobs.length > 0 && jobs.every(isFactoryJob);
  const factoryStage = factoryBatch ? factoryBatchStage(jobs, b) : "";
  const activePercent = factoryBatch ? factoryBatchSynthesisPercent(jobs) : null;
  const state = ended
    ? done === jobs.length
      ? "已完成"
      : failed
        ? "已结束"
        : "已取消"
    : factoryBatch && factoryStage
      ? factoryBatchStageLabel(factoryStage)
    : canceling
      ? "正在取消"
    : paused
      ? "已暂停"
      : b.status === "running"
        ? "生成中"
        : health === "offline"
          ? "来源离线"
          : "排队中";
  return (
    <li className="bt-batch" data-batch-id={b.id} data-drop-group={!ended?dropGroup:undefined} data-drop-id={!ended&&dropGroup?b.id:undefined}>
      <header>
        <Button
          ref={disclosure}
          className="toggle"
          variant="icon"
          aria-expanded={open}
          aria-label={(open ? "收起 " : "展开 ") + b.label}
          onClick={() => setOpen((v) => !v)}
        >
          <Icon name="chevron" />
        </Button>
        <span className="label">
          {!ended&&reorder&&<span className="batch-reorder"><ReorderHandle id={b.id} title={b.label} reorder={reorder} disabled={!!reorderDisabled}/></span>}
          <b>{b.label}</b>
          <small>{finishedTime(b.created_at_ms)} 加入</small>
        </span>
        <span className="sum">
          <span className="line">
            <span
              className={
                "s " +
                (ended
                  ? done === jobs.length
                    ? "done"
                    : "ended"
                  : health === "offline"
                    ? "warn"
                    : "")
              }
            >
              {ended && done === jobs.length && <Icon name="check" />}
              {state}
            </span>
            <span>
              {done} / {jobs.length} 节{ended ? "完成" : ""}
            </span>
          </span>
          <Progress
            value={(done / jobs.length) * 100}
            label={b.label + " 完成进度"}
          />
          {held>0&&<small className="warn">{held} 节需单独处理质检</small>}
          {ended ? (
            <small>
              {done === jobs.length ? (
                finishedTime(
                  b.finished_at_ms,
                ) + " 完成"
              ) : (
                <>
                  {!!failed && <span className="warn">{failed} 节失败　</span>}
                  {!!canceled && <span>{canceled} 节已取消</span>}
                </>
              )}
            </small>
          ) : (
            <>
              {activePercent !== null && <small>当前合成进度 {activePercent}%</small>}
              <small>
                剩余 {batchChars(remaining)}　
                {eta === null ? "尚无速度数据" : "预计还要 " + batchTime(eta)}
              </small>
              {!!failed && <small className="warn">{failed} 节失败</small>}
            </>
          )}
        </span>
        <span className="voice">
          {first.preset_name??first.voice_display_name}
          <small>
            {first.provider_label} · {first.model_display_name}
          </small>
        </span>
        <span className="ops">
          {failed > 0 && !canceling && (
            <Button
              className="p0-small"
              disabled={busy || retryableFailed === 0}
              title={
                busy
                  ? "正在处理，请稍候"
                  : retryableFailed === 0
                    ? "当前失败任务需先清理或逐节处理"
                    : `统一重试本批内可重试的 ${retryableFailed} 节失败任务`
              }
              onClick={() => void act("retry").catch(() => {})}
            >
              重试失败
            </Button>
          )}
          {!ended && !canceling && (
            <>
              <Button
                className="p0-small"
                disabled={busy || canceling || blocked}
                title={blocked?'质检暂停需逐节处理':partial?'仅继续无需单独处理质检的节':busy?'正在处理，请稍候':canceling?'正在取消这一批':undefined}
                onClick={() => void act(paused ? "resume" : "pause").catch(()=>{})}
              >
                {partial ? "继续其余节" : paused ? "继续本批" : "暂停本批"}
              </Button>
              <Button
                className="p0-small"
                disabled={busy || canceling}
                title={busy?'正在处理，请稍候':canceling?'正在取消这一批':undefined}
                onClick={event => {cancelTrigger.current=event.currentTarget;openingVisit.current=navigationVisit().id;onDialogChange?.(true);cancellationAccepted.current=false;setCancelError('');setConfirm(true);}}
              >
                取消本批
              </Button>
            </>
          )}
        </span>
      </header>
      {open && (
        <>
          <ol className="bt-members" aria-label={b.label + " 的各节"}>
            {jobs.slice(0, limit).map((j, i) => {
              const display = jobPresentation(j, health, queuePaused);
              return (
                <li
                  className="bt-member"
                  key={j.id}
                  data-job-id={j.id}
                  data-status={j.status}
                >
                  <span className="idx">{i + 1}</span>
                  <span className="what">
                    <QueueLinks job={j}/>
                  </span>
                  <span className="status">
                    <span className="line">
                      <span
                        className={
                          "s " +
                          (j.status === "completed"
                            ? "done"
                            : j.status === "canceled"
                              ? "ended"
                              : j.status === "failed"
                                ? "warn"
                                : "")
                        }
                      >
                        {display.title}
                      </span>
                      <span>{display.right}</span>
                    </span>
                    {isFactoryJob(j)?(j.status==='completed'&&j.result_rendition_id&&j.section_id?<FactoryQualityLink target={{renditionId:j.result_rendition_id,sectionId:j.section_id,title:j.section_title??j.voice_display_name,revisionNumber:j.revision_number??undefined,verdict:j.quality_verdict??null,warningCount:j.warning_count??null}}/>:null):<QualityLink job={j}/>}
                    {display.progress && (
                      <Progress
                        value={jobProgress(j)}
                        label={j.section_title + (j.automatic?.finishing?" 择优进度":" 生成进度")}
                      />
                    )}
                    {j.status !== "canceled" && display.sub && (
                      <small title={j.status==="completed"?"音频时长为成品播放长度；生成耗时按首次开始到完成计算，包含暂停和重试等待":undefined}>{display.sub}</small>
                    )}
                  </span>
                  <span className="gap" />
                  <span className="ops">{j.status==="completed"&&j.result_rendition_id&&<AudioDownload id={j.result_rendition_id} label={j.section_title??"朗读"}/>}
                    {j.status === "completed" &&
                      j.book_id &&
                      j.section_id &&
                      j.result_rendition_id && (
                        <Button
                          variant="icon"
                          className="queue-play-hit"
                          disabled={playerState.phase === "loading"}
                          aria-label={"播放 " + j.section_title}
                          onClick={() =>
                            void player.start(
                              j.book_id!,
                              j.section_id!,
                              j.result_rendition_id!,
                            )
                          }
                        >
                          <span className="queue-play-circle">
                            <Icon name="play" />
                          </span>
                        </Button>
                      )}
                    {unfinished(j) && j.control !== "cancel" && (
                      <>
                        {!qualityBlocked(j)&&<Button
                          className="p0-small"
                          disabled={busy || canceling}
                title={busy?'正在处理，请稍候':canceling?'正在取消这一批':undefined}
                          onClick={() =>
                            jobAct(
                              j,
                              j.status === "paused" ? "resume" : "pause",
                            )
                          }
                        >
                          {j.status === "paused" ? "继续" : "暂停"}
                        </Button>}
                        <Button
                          className="p0-small"
                          disabled={busy || canceling}
                title={busy?'正在处理，请稍候':canceling?'正在取消这一批':undefined}
                          onClick={() => jobAct(j, "cancel")}
                        >
                          取消
                        </Button>
                      </>
                    )}
                    {j.status === "failed" && !qualityBlocked(j) && (!isFactoryJob(j) || factoryRetryDecision(j).allowed) && (
                      <Button
                        className="p0-small"
                        disabled={busy || canceling}
                title={busy?'正在处理，请稍候':canceling?'正在取消这一批':isFactoryJob(j)?`按第 ${j.attempt_no??1} 轮重试${typeof j.reuse_until_ms==='number'?`，可在 ${formatDeadline(j.reuse_until_ms)} 前复用合格片段`:''}`:undefined}
                        onClick={() => jobAct(j, "retry")}
                      >
                        重试
                      </Button>
                    )}
                    {j.status === "failed" && !qualityBlocked(j) && isFactoryJob(j) && factoryFullRetryAllowed(j) && (
                      <Button
                        className="p0-small"
                        disabled={busy || canceling}
                        title={busy?'正在处理，请稍候':canceling?'正在取消这一批':'不复用旧结果，创建新的 Factory 任务从头生成'}
                        onClick={() => jobAct(j, "retry_full")}
                      >
                        完全重试
                      </Button>
                    )}
                    {j.status === "failed" && isFactoryJob(j) && (
                      <Button
                        className="p0-small"
                        disabled={busy || canceling}
                        title={busy?'正在处理，请稍候':canceling?'正在取消这一批':'取消任务并清理来源副本'}
                        onClick={() => jobAct(j, "cancel")}
                      >
                        清理
                      </Button>
                    )}
                  </span>
                </li>
              );
            })}
          </ol>
          {jobs.length > limit && (
            <div className="bt-more">
              <Button onClick={() => setLimit((n) => n + 50)}>
                再显示 50 节（还有 {jobs.length - limit} 节）
              </Button>
            </div>
          )}
        </>
      )}
      <ConfirmDialog
        className="batch-cancel-dialog"
        shouldRestoreFocus={()=>!cancellationAccepted.current}
        returnFocus={() => cancellationAccepted.current ? disclosure.current : null}
        fallbackFocus={() => disclosure.current?.isConnected ? disclosure.current : document.querySelector<HTMLInputElement>('.queue-filters input:checked')}
        open={confirm}
        onClose={() => {onDialogChange?.(false);setConfirm(false);}}
        onConfirm={() => {
          const ticket={visit:openingVisit.current,intent:focusIntent.current,trigger:cancelTrigger.current,dialog:document.querySelector('dialog[open].batch-cancel-dialog')};
          restoration.current=ticket;
          void act("cancel").then(()=>{cancellationAccepted.current=true;onDialogChange?.(false);setConfirm(false);}).catch(()=>{restoration.current=null;cancellationAccepted.current=false;setCancelError('没能取消这一批，请稍后再试。');});
        }}

        title="取消这一批？"
        subtitle={b.label}
        label="取消这一批"
        cancelLabel="不取消"
        busy={busy}
      >
        {cancelError&&<p role="alert">{cancelError}</p>}
        <p>
          将取消其中 {b.active_count} 个还没完成的任务。已入库的 {done}{" "}
          节音频会保留。
        </p>
      </ConfirmDialog>
    </li>
  );
}
