import {qualityBlocked} from '../tts/quality.ts';
import type {components} from '../../api/schema';
import {factoryFailureSummary,factoryFullRetryAllowed,factoryJobSynthesizing,factoryJobTitle,factoryPhaseLabel,factoryRetryDecision,formatDeadline,isFactoryJob} from '../tts/factory.ts';
export type Job=components['schemas']['Job'];
export type QueueView=components['schemas']['QueueView'];
export type Batch=components['schemas']['BatchGroup'];
export const unfinished=(job:Job)=>['running','queued','paused','retry_wait'].includes(job.status);
export function queueJobs(view:QueueView){return new Map([...view.active,...view.recent,...view.batch_history].map(job=>[job.id,job]));}
export function batchJobs(batch:Batch,jobs:Map<string,Job>){return batch.job_ids.map(id=>jobs.get(id)!);}
export function settledCancelNotice(view:QueueView|null,id:string|null,notice:string){
 if(!id||notice!=='正在取消这一批，当前步骤结束后停止。')return null;
 const batch=view?.batches.find(b=>b.id===id);
 return batch?.active_count===0?(batch.status==='completed'?'这一批已完成。':batch.status==='ended'?'这一批已结束。':'这一批已取消。'):null;
}
// A mutation returns the authoritative Job. Install it before reconciliation,
// using the same group rules and latest effective speed as the wire projection.
export function installJob(view:QueueView,job:Job):QueueView {
 const old=queueJobs(view).get(job.id);
 const active=view.active.filter(j=>j.id!==job.id),recent=view.recent.filter(j=>j.id!==job.id),batch_history=view.batch_history.filter(j=>j.id!==job.id);
 if(unfinished(job)){
  let index=view.active.findIndex(j=>j.id===job.id);
  if(index<0&&job.position!==null)index=active.findIndex(j=>j.position!==null&&j.position>job.position!);
  active.splice(index<0?active.length:index,0,job);
 }else if((job.finished_at_ms??0)>=Date.now()-86400000){recent.push(job);recent.sort((a,b)=>(b.finished_at_ms??0)-(a.finished_at_ms??0));}
 else if(job.batch_id)batch_history.push(job);
 const next={...view,active,recent,batch_history};const jobs=queueJobs(next);
 next.batches=view.batches.map(batch=>{
  if(batch.id!==job.batch_id&&batch.id!==old?.batch_id)return batch;
  const members=batchJobs(batch,jobs),pending=members.filter(unfinished),count=(status:string)=>members.filter(j=>j.status===status).length;
  const completed=count('completed'),failed=count('failed'),canceled=count('canceled');
  const remaining_chars=pending.reduce((n,j)=>n+Math.max(0,j.chars_total-j.chars_done),0);
  const status:Batch['status']=!pending.length?(completed===members.length?'completed':failed?'ended':'canceled'):pending.every(j=>j.control==='cancel')?'canceling':pending.every(j=>j.status==='paused'||j.control==='pause')?'paused':pending.some(j=>j.status==='running')?'running':'queued';
  return {...batch,completed,failed,canceled,active_count:pending.length,remaining_chars,status,finished_at_ms:members.reduce((last,j)=>Math.max(last,j.finished_at_ms??0),0)||null,eta_seconds:batch.chars_per_second===null?null:Math.ceil(remaining_chars/batch.chars_per_second)};
 }).sort((a,b)=>Number(a.active_count===0)-Number(b.active_count===0)||a.created_at_ms-b.created_at_ms||a.id.localeCompare(b.id));
 return next;
}
export function visibleDropAfter(ids:readonly string[],active:string|null){const index=active===null?-1:ids.indexOf(active);return index>0?ids[index-1]:null;}
export function providerHealth(job:Pick<Job,'provider_id'>,providers:QueueView['providers']){return providers.find(p=>p.provider_id===job.provider_id)?.health_status;}
export function queueView(value:unknown):QueueView {const v=value as QueueView;if(!v||typeof v.order_version!=='string'||typeof v.paused!=='boolean'||!Array.isArray(v.providers)||!Array.isArray(v.active)||!Array.isArray(v.recent)||!Array.isArray(v.batch_history)||!Array.isArray(v.batches))throw new Error('队列读取失败，请重新加载。');return v;}
export function duration(ms:number|null){if(ms===null)return '';const s=Math.floor(ms/1000),m=Math.floor(s/60),h=Math.floor(m/60);return h?`${h}:${String(m%60).padStart(2,'0')}:${String(s%60).padStart(2,'0')}`:`${m}:${String(s%60).padStart(2,'0')}`;}
export function finishedTime(ms:number|null){if(ms===null)return '';const d=new Date(ms),now=new Date();return `${d.toDateString()===now.toDateString()?'今天':d.toDateString()===new Date(now.getFullYear(),now.getMonth(),now.getDate()-1).toDateString()?'昨天':`${d.getFullYear()}/${d.getMonth()+1}/${d.getDate()}`} ${String(d.getHours()).padStart(2,'0')}:${String(d.getMinutes()).padStart(2,'0')}`;}
export function generationElapsed(j:Pick<Job,'started_at_ms'|'finished_at_ms'>){const start=j.started_at_ms,finish=j.finished_at_ms;if(typeof start!=='number'||typeof finish!=='number'||finish<start)return '';return duration(finish-start);}
function audioDurationLabel(ms:number|null){const value=duration(ms);return value?`音频时长 ${value}`:'';}
function completedSub(j:Job,extra=''){const elapsed=generationElapsed(j);return [finishedTime(j.finished_at_ms),elapsed?`生成耗时 ${elapsed}`:'',extra].filter(Boolean).join(' · ');}

export function resumeWarning(code: Job['error_code'] | undefined) {
  if (code === 'TTS_UNCERTAIN') return '上次合成结果不明，可能已计费。继续将重发该段，可能再次计费。要继续吗？';
  if (code?.startsWith('AUTO_') && code !== 'AUTO_CONNECT')
    return '恢复后将继续原工作流。上次结果不明的合成不会重发，其他未完成的模型请求可能再次计费。继续吗？';
  return '';
}

export function heldListeningStatus(j:Job) {
  if(j.control!=='cancel'&&j.automatic?.phase==='merging'&&j.status==='running')return j.control==='pause'?'正在暂停合并':'正在合并音频';
  if(j.control!=='cancel'&&j.automatic?.phase==='finishing'){
    const f=j.automatic.finishing;
    if(f&&j.control==='pause')return '正在暂停自动择优';
    if(f&&j.status==='running'&&!f.remaining)return f.held?'准备转入待复核':'正在合并音频';
    if(f&&j.status==='paused'&&f.remaining)return '择优已暂停 · 剩余 '+f.remaining+' 段';
    if(f&&j.status==='running'&&f.remaining)return '自动择优中 · 剩余 '+f.remaining+' 段';
    return j.status==='queued'?'自动完成排队中':j.status==='running'?'自动择优中'+(j.automatic.current_part?' · 第 '+j.automatic.current_part+' 段':''):'';
  }
  if(j.control==='cancel'||!j.automatic||j.chunks_total!==j.automatic.checked||
     !['listen','ab','ba'].includes(j.automatic.phase))return '';
  return j.status==='running'?'Astra 听审中':j.status==='queued'?'Astra 排队中':'';
}

export function jobProgress(j:Job){
  const f=j.automatic?.finishing;
  if(f?.scheduled)return 100*(f.scheduled-f.remaining)/f.scheduled;
  if(typeof j.percent==='number')return Math.max(0,Math.min(100,j.percent));
  return j.chunks_total?100*j.chunks_done/j.chunks_total:0;
}

function factoryPresentation(j: Job, health?: string, queuePaused = false, now = Date.now()) {
  const queued = ["queued", "retry_wait"].includes(j.status);
  const completed = j.status === "completed";
  const phase = j.phase ?? "pending";
  const synthesizing = factoryJobSynthesizing(j);
  const progress = j.status === "running" || j.status === "paused" || synthesizing;
  const percent = typeof j.percent === "number" ? Math.max(0, Math.min(100, j.percent)) : 0;
  const title = factoryJobTitle(j);
  const right = progress
    ? `${percent}%`
    : completed
      ? audioDurationLabel(j.duration_ms)
      : phase === "ready"
        ? "待入库"
        : j.status === "retry_wait"
          ? `第 ${j.attempt_no ?? j.attempts} 轮`
        : queued && j.position !== null
          ? `第 ${j.position} 位`
          : "";
  const retry = factoryRetryDecision({
    status: j.status,
    phase,
    reuse_until_ms: j.reuse_until_ms ?? null,
    needs_disposal: j.needs_disposal ?? false,
    attempt_no: j.attempt_no ?? 1,
  }, now);
  const failure = factoryFailureSummary(j.failure_preview ?? null);
  let sub = "";
  if (j.control === "cancel") sub = "正在取消，来源会在当前步骤结束后停止。";
  else if (completed) {
    const qualityNote = typeof j.warning_count === "number" && j.warning_count > 0
      ? `质检警告 ${j.warning_count} 处`
      : j.quality_verdict === "passed" ? "质检通过" : "";
    sub = completedSub(j, qualityNote);
  } else if (j.status === "failed") {
    const base = failure ? `${failure}。` : j.error_message ?? "生成失败。";
    if (j.needs_disposal) {
      sub = `成品已生成但未入库：${j.error_message ?? "远端成品未通过入库校验。"} 点「清理」取消任务并清理来源。`;
    } else if (retry.allowed) {
      sub = typeof j.reuse_until_ms === "number"
        ? `${base}可在 ${formatDeadline(j.reuse_until_ms)} 前重试，复用已通过的片段。`
        : `${base}可按第 ${j.attempt_no ?? 1} 轮重试。`;
    } else {
      const fullRetry = factoryFullRetryAllowed({status:j.status,phase,needs_disposal:j.needs_disposal??false});
      sub = `${base}${retry.reason}${fullRetry?'可点「完全重试」从零生成新任务。':''}`;
    }
  } else if (j.unconfirmed === true) {
    sub = "上次上传结果尚未确认，来源槽位暂时被占用；等待自动重试或取消任务。";
  } else if (j.status === "paused") {
    sub = phase === "ready"
      ? "成品已生成，等待继续入库。"
      : j.error_code ? j.error_message ?? "" : `已暂停；${factoryPhaseLabel(phase)}。`;
  } else if (phase === "ready") {
    sub = j.status === "running" ? "正在下载并写入本节音频…" : "成品已生成，等待入库；不占用来源生成槽位。";
  } else if (phase === "pending") {
    sub = j.status === "retry_wait" ? "等待下一次上传重试。" : j.status === "running" ? "正在上传本节音频…" : "正在准备上传本节。";
  } else if (phase === "uncertain" || phase === "resend") {
    sub = "正在等待来源确认上传结果。";
  } else if (synthesizing) {
    const round = typeof j.attempt_no === "number" ? `第 ${j.attempt_no} 轮 · ` : "";
    const eta = typeof j.eta_seconds === "number"
      ? `预计还要 ${Math.max(1, Math.ceil(j.eta_seconds / 60))} 分钟`
      : j.status === "retry_wait" && typeof j.next_attempt_at_ms === "number"
        ? `约 ${Math.max(1, Math.ceil((j.next_attempt_at_ms - now) / 60000))} 分钟后读取进度。`
        : "来源正在生成整节音频。";
    sub = `${round}${eta}`;
  } else if (j.status === "running") {
    sub = typeof j.eta_seconds === "number" ? `预计还要 ${Math.max(1, Math.ceil(j.eta_seconds / 60))} 分钟` : "来源正在生成整节音频。";
  } else if (j.status === "retry_wait") {
    const left = Math.max(1, Math.ceil(((j.next_attempt_at_ms ?? now) - now) / 60000));
    sub = `约 ${left} 分钟后读取进度。`;
  } else if (queued && health === "offline") {
    sub = `${j.provider_label} 恢复可用后可继续生成`;
  } else if (queued && health === "auth_failed") {
    sub = "请管理员到语音来源更新";
  } else if (queuePaused && queued) {
    sub = "队列已暂停";
  } else {
    sub = "正在排队。";
  }
  return {queued,progress,completed,title,right,sub};
}

export function jobPresentation(j: Job, health?: string, queuePaused = false) {
  if (isFactoryJob(j)) return factoryPresentation(j, health, queuePaused);
  const queued = ["queued", "retry_wait"].includes(j.status),
    factory = false,
    progress = j.status === "running" || j.status === "paused" && (j.chunks_total > 0 || factory),
    completed = j.status === "completed";
  const title = j.control === "cancel" ? "正在取消" : ["running","paused"].includes(j.status)
    ? j.status === "running"
      ? "生成中"
      : "已暂停"
    : completed
      ? "已完成"
      : j.status === "failed"
        ? "生成失败"
        : j.status === "canceled"
          ? "已取消"
          : health === "offline"
            ? "来源离线"
            : health === "auth_failed"
              ? "来源密钥无效"
              : j.status === "retry_wait"
                ? "等待重试"
                : "排队中";
  const right = progress
    ? factory
      ? `${Math.max(0, Math.min(100, j.percent ?? 0))}%`
      : `${j.chunks_done} / ${j.chunks_total} 块`
    : completed
      ? audioDurationLabel(j.duration_ms)
      : j.status === "retry_wait"
        ? factory
          ? `第 ${j.attempt_no ?? j.attempts} 轮`
          : `第 ${j.attempts} 次`
        : queued && j.position !== null
          ? `第 ${j.position} 位`
          : "";
  const eta =
    j.eta_seconds === null
      ? "尚无速度数据"
      : j.status === "running"
        ? `预计还要 ${Math.max(1, Math.ceil(j.eta_seconds / 60))} 分钟`
        : `预计 ${Math.max(1, Math.ceil(j.eta_seconds / 60))} 分钟后开始`;
  const sub = j.control === "cancel" ? "正在取消，当前步骤结束后停止。" : completed
    ? completedSub(j)
    : j.status === "failed"
      ? j.error_message
      : queued && health === "offline"
        ? `${j.provider_label} 恢复可用后可继续生成`
        : queued && health === "auth_failed"
          ? "请管理员到语音来源更新"
          : j.status === "retry_wait"
            ? `服务繁忙，${Math.max(1, Math.ceil(((j.next_attempt_at_ms ?? Date.now()) - Date.now()) / 60000))} 分钟后重试`
            : queuePaused && queued
              ? "队列已暂停"
            : j.status === "paused"
              ? j.error_code === 'TTS_UNCERTAIN' || j.error_code === 'MEDIA_STAGE' ? j.error_message : ""
              : eta;
  if(j.control!=='cancel'&&j.automatic?.phase==='review'&&j.status==='paused'&&j.automatic.review_counts)
    return {queued,progress,completed,title:'合成完成',right,sub:''};
  const listening=heldListeningStatus(j);
  const f=j.automatic?.finishing;
  if(listening&&j.automatic?.phase==='merging')return {queued,progress:false,completed,title:listening,right:'',sub:''};
  if(listening&&f&&progress)return {queued,progress:!!f.remaining,completed,title:listening,
    right:f.remaining?`${f.scheduled-f.remaining} / ${f.scheduled} 段`:'',
    sub:f.remaining&&j.status==='running'&&j.automatic?.current_part?`原文第 ${j.automatic.current_part} 段 · 已补读 ${j.automatic.finish_tts??0} 次`:''};
  if(listening)return {queued,progress,completed,title:listening,right,sub:''};
  return { queued, progress, completed, title, right, sub };
}

export type QueueTab='active'|'done'|'failed';
export type FilterData={history_version:string;books:{id:string;title:string;chapters:{id:string;title:string}[]}[];counts:{active:number;completed:number;failed:number}};
export function queueSelection(search:string){const q=new URLSearchParams(search);return {tab:(['done','failed'].includes(q.get('tab')??'')?q.get('tab'):'active') as QueueTab,book:q.get('book')??'',chapter:q.get('book')?q.get('chapter')??'':''};}

export function historyGroups(items:Job[]){
 // The cursor returns newest first. Only group adjacent jobs so loading an
 // older page cannot insert rows above the ones already on screen.
 const groups:{first:Job;count:number;last:number;chapters:Job[][]}[]=[];
 for(const job of items){
  let group=groups.at(-1);
  if(!group||group.first.book_id!==job.book_id){
   group={first:job,count:0,last:job.finished_at_ms??0,chapters:[]};
   groups.push(group);
  }
  group.count++;
  const chapter=group.chapters.at(-1);
  if(chapter&&chapter[0].chapter_id===job.chapter_id)chapter.push(job);
  else group.chapters.push([job]);
 }
 return groups;
}
export function compareHistoryVersion(a:string,b:string){const x=a.split(':').map(Number),y=b.split(':').map(Number);return x[0]-y[0]||x[1]-y[1];}
export function historyPage(value:unknown):{items:Job[];next_cursor:string|null;history_version:string;server_now_ms:number}{const v=value as {items:Job[];next_cursor:string|null;history_version:string;server_now_ms:number};if(!v||!Array.isArray(v.items)||!(v.next_cursor===null||typeof v.next_cursor==='string')||!/^\d+:\d+$/.test(v.history_version)||typeof v.server_now_ms!=='number'||v.items.some(j=>!j||typeof j.id!=='string'||!['completed','failed'].includes(j.status)))throw new Error('任务记录读取失败，请重新读取。');return v;}
export function queueFilters(value:unknown):FilterData{const v=value as FilterData;if(!v||typeof v.history_version!=='string'||!/^\d+:\d+$/.test(v.history_version)||!Array.isArray(v.books)||!v.counts||['active','completed','failed'].some(k=>typeof v.counts[k as keyof FilterData['counts']]!=='number')||v.books.some(b=>!b||typeof b.id!=='string'||!Array.isArray(b.chapters)))throw new Error('筛选条件读取失败，请重新读取。');return v;}
export function installBatchResult(view:QueueView,committed:QueueView,id:string,newerRead=false):QueueView{
 let next={...view,order_version:''};
 for(const job of queueJobs(committed).values())if(job.batch_id===id)next=installJobCommand(next,job,newerRead);
 return next;
}
export type BatchAction='pause'|'resume'|'cancel'|'retry';
export type HistoryBatchEntry={id:string;shortLabel:string;total:number;retryable:number};
export function historyBatchEntries(jobs:readonly Job[]):HistoryBatchEntry[]{
 const ids=[...new Set(jobs.map(j=>j.batch_id).filter((id):id is string=>!!id))];
 return ids.map((id,index)=>{
  const members=jobs.filter(j=>j.batch_id===id);
  return {id,shortLabel:`批次 ${index+1}`,total:members.length,retryable:members.filter(batchMemberRetryable).length};
 });
}
export function historyBatchTag(entries:readonly HistoryBatchEntry[],batchId:string|null|undefined){
 if(entries.length<=1||!batchId)return undefined;
 return entries.find(entry=>entry.id===batchId)?.shortLabel;
}
export function batchMemberRetryable(job:Job){
 if(job.status!=='failed'||qualityBlocked(job))return false;
 if(isFactoryJob(job))return !job.needs_disposal&&job.phase!=='ready';
 return true;
}
export type RetrySnapshot={known:boolean;failedUpdatedAt:Record<string,number>};
export function captureBatchRetrySnapshot(view:QueueView|null,id:string):RetrySnapshot{
 if(!view||!view.batches.some(b=>b.id===id))return {known:false,failedUpdatedAt:{}};
 const failedUpdatedAt:Record<string,number>={};
 for(const job of queueJobs(view).values()){
  if(job.batch_id===id&&job.status==='failed')failedUpdatedAt[job.id]=job.updated_at_ms;
 }
 return {known:true,failedUpdatedAt};
}
export function batchCommandMessage(view:QueueView,id:string,action:BatchAction,retryBefore?:RetrySnapshot){
 const batch=view.batches.find(b=>b.id===id),changed='这一批的状态已更新，请查看当前任务。';
 if(action==='retry'){
  if(!batch)return {text:'已提交本批失败重试，没有可直接重新排队的失败任务。',pending:false,warn:true};
  const hasJobs=Array.isArray(view.active)&&Array.isArray(view.recent)&&Array.isArray(view.batch_history);
  if(retryBefore?.known){
   const beforeIds=Object.keys(retryBefore.failedUpdatedAt);
   const jobs=hasJobs?queueJobs(view):null;
   const retriedCount=jobs
    ? beforeIds.filter(jid=>{const current=jobs.get(jid);return !current||current.status!=='failed'||current.updated_at_ms!==retryBefore.failedUpdatedAt[jid];}).length
    : Math.max(0,beforeIds.length-batch.failed);
   if(beforeIds.length>0&&retriedCount===0){
    return {text:batch.failed>0?`没有可直接整批重试的失败任务，仍有 ${batch.failed} 节需单独处理或清理。`:'已提交本批失败重试，没有可直接重新排队的失败任务。',pending:false,warn:true};
   }
  }else if(!retryBefore&&batch.active_count>0&&batch.failed>0&&hasJobs){
   const failedMembers=[...queueJobs(view).values()].filter(j=>j.batch_id===id&&j.status==='failed');
   if(failedMembers.length>0&&!failedMembers.some(batchMemberRetryable)){
    return {text:`没有可直接整批重试的失败任务，仍有 ${batch.failed} 节需单独处理或清理。`,pending:false,warn:true};
   }
  }
  if(batch.active_count>0&&batch.failed>0)return {text:`已重试可重试的失败任务，仍有 ${batch.failed} 节需单独处理或清理。`,pending:false};
  if(batch.active_count>0)return {text:'已重新加入生成队列，等待处理。',pending:false};
  if(batch.failed>0)return {text:`没有可直接整批重试的失败任务，仍有 ${batch.failed} 节需单独处理或清理。`,pending:false,warn:true};
  return {text:changed,pending:false};
 }
 if(!batch)return {text:changed,pending:false};
 if(!batch.active_count)return {text:batch.status==='completed'?'这一批已完成。':batch.status==='ended'?'这一批已结束。':'这一批已取消。',pending:false};
 if(batch.status==='canceling')return {text:'正在取消这一批，当前步骤结束后停止。',pending:true};
 if(action==='resume'){
  const paused=view.active?.filter(j=>j.batch_id===id&&(j.status==='paused'||j.control==='pause')).length;
  if(paused)return {text:`本批仍有 ${paused} 节暂停，请检查声音授权或逐节处理。`,pending:false,warn:true};
 }
 return {text:action==='pause'&&batch.status==='paused'?'这一批已暂停，当前步骤结束后停下。':action==='resume'&&['running','queued'].includes(batch.status)?'这一批已继续。':changed,pending:false};
}

export type BatchCommandNotice={text:string;pending:boolean;warn?:boolean;action?:BatchAction;afterRead?:number;retryBefore?:RetrySnapshot};
export function batchAcknowledgement(action:BatchAction,afterRead:number,retryBefore?:RetrySnapshot):BatchCommandNotice{
 return {text:'已提交'+({pause:'暂停',resume:'继续',cancel:'取消',retry:'重试失败'}[action])+'请求，正在读取当前状态。',pending:true,action,afterRead,retryBefore};
}
export function reconcileBatchNotice(view:QueueView,id:string,notice:BatchCommandNotice,readVersion:number):BatchCommandNotice{
 if(!notice.action||readVersion<=(notice.afterRead??readVersion))return notice;
 return {...batchCommandMessage(view,id,notice.action,notice.retryBefore),action:notice.action,afterRead:notice.afterRead,retryBefore:notice.retryBefore};
}

// Acknowledged controls may update their own fields while reconciliation is
// offline. Preserve the current directory, media and scheduling projection.
export function installJobCommand(view:QueueView,job:Job,newerRead:boolean):QueueView{
 const old=queueJobs(view).get(job.id);if(!old||old.updated_at_ms>job.updated_at_ms||newerRead&&old.updated_at_ms>=job.updated_at_ms)return view;
 const {status,control,updated_at_ms,finished_at_ms,chunks_total,chunks_done,chars_total,chars_done,next_attempt_at_ms,error_code,error_message,attempts,quality,automatic}=job;
 const extra:Partial<Job>={};
 for(const key of ['attempt_no','phase','percent','failure_preview','reuse_until_ms','holds_slot','needs_disposal','unconfirmed','quality_verdict','quality_summary','warning_count'] as const)
  if(Object.prototype.hasOwnProperty.call(job,key))(extra as Record<string,unknown>)[key]=(job as unknown as Record<string,unknown>)[key];
 return installJob({...view,order_version:''},{...old,status,control,updated_at_ms,finished_at_ms,chunks_total,chunks_done,chars_total,chars_done,next_attempt_at_ms,error_code,error_message,attempts,quality,automatic,...extra});
}
