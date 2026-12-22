import {sttBlocked,type SttSettings} from './SttSettingsCard';
import {AlignmentFailures,RemovalDialog,RetryRow,retryPath,type Failure,emptyFilters,failurePage,type FailurePage,type Filters} from './AlignmentFailures';
import {useLayoutEffect,useRef,useState} from 'react';
import type {components} from '../../api/schema';
import type {Api} from '../../features/library/data';
import {AlignmentFeedback} from '../../features/tts/AlignmentFeedback';
import './AlignmentMaintenance.css';
import {Button} from '../../ui/Button';
import {ApiError} from '../../api/client';
import {definitelyRejected} from '../../features/tts/useAlignment';
type Stats=components['schemas']['AlignmentStats'];
type View={mode:'initial'|'summary'|'details';filters:Filters;cursors:string[]};
const initial:View={mode:'initial',filters:emptyFilters,cursors:[]};
type Scope={view:View;reading:Promise<void>|null;timer:ReturnType<typeof setTimeout>|null;mutating:boolean};
export function alignmentStats(v:unknown):Stats {
 const r=v as Stats;
 if(!r||!Number.isSafeInteger(r.current_stt_version)||r.current_stt_version<1||typeof r.preview_token!=='string'||!/^([a-f0-9]{64})$/.test(r.preview_token)||!([ 'total','eligible','queued','running','word_complete','failed','batch_eligible','skipped_content','skipped_incomplete','skipped_media','skipped_repair'] as const).every(k=>Number.isSafeInteger(r[k])&&r[k]>=0)||r.batch_eligible+r.skipped_content+r.skipped_incomplete+r.skipped_media!==r.eligible)throw Error('invalid alignment stats');
 return r;
}
export function AlignmentMaintenance({api,stt,onRevoke}:{api:Api;stt:SttSettings|null;onRevoke?:()=>void}){
 const [stats,setStats]=useState<Stats|null>(null),[error,setError]=useState(false),[forbidden,setForbidden]=useState(false),[pending,setPending]=useState(false),[submitting,setSubmitting]=useState(false),[acceptedCount,setAcceptedCount]=useState<number|null>(null),[submissionOutcome,setSubmissionOutcome]=useState<'rejected'|'unknown'|null>(null);
 const scope=useRef<Scope|null>(null),posting=useRef(false),sequence=useRef(0);
 const [view,setView]=useState<View>(initial),[page,setPage]=useState<FailurePage|null>(null),[draft,setDraft]=useState(emptyFilters);
 const [preview,setPreview]=useState<Stats|null>(null),[tickets,setTickets]=useState<Failure[]>([]),[message,setMessage]=useState('');
 const [removal,setRemoval]=useState<string|null>(null);
 function resetOperations(){setRemoval(null);setTickets([]);setPreview(null);setMessage('');}
 const expanded=view.mode==='details';
 const denied=(e:unknown)=>e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session');
 function revoke(token:Scope){
  onRevoke?.();
  if(token.timer)clearTimeout(token.timer);
  resetOperations();scope.current=null;setStats(null);setPage(null);setDraft(emptyFilters);setView(initial);
  setForbidden(true);setError(true);setAcceptedCount(null);setSubmissionOutcome(null);setSubmitting(false);setPending(false);
 }
 async function read(token:Scope){
  if(scope.current!==token||token.mutating)return;
  if(token.reading)return token.reading;
  if(token.timer)clearTimeout(token.timer);
  const n=++sequence.current;
  token.reading=(async()=>{
   // Defer the request so StrictMode cleanup can retire the old scope.
   await Promise.resolve();
   try {
    if(scope.current!==token||n!==sequence.current)return;
    const {mode,filters,cursors}=token.view;
    const query:Record<string,string>={};
    for(const [key,value] of Object.entries(filters))if(value.trim())query[key]=value.trim();
    if(cursors.length)query.cursor=cursors[cursors.length-1];
    const details=mode!=='summary';
    const raw=await api.request(details?'/admin/alignment/failures':'/admin/alignment/backfill',{query:details?query:undefined,authorizationFeedback:'caller'});
    if(scope.current!==token||n!==sequence.current)return;
    const result=details?failurePage(raw):null;
    const v=alignmentStats(result?result.stats:raw);
    if(result&&!cursors.length&&((!Object.keys(query).length&&result.filtered_total!==v.failed)||result.filtered_total&&!result.items.length))throw Error('missing failures');
    if(mode==='initial'){
     token.view={...initial,mode:v.failed?'details':'summary'};
     setView(token.view);
    }
    setPage(token.view.mode==='details'?result:null);
    setStats(v);setError(false);
    setPreview(old=>old?.preview_token===v.preview_token&&old.current_stt_version===v.current_stt_version?v:null);
    if(!v.eligible)setSubmissionOutcome(null);
   }catch(e){
    if(scope.current!==token||n!==sequence.current)return;
    if(denied(e)){revoke(token);return;}
    setError(true);setStats(null);setPage(null);setPreview(null);
   }finally{
    token.reading=null;
    if(scope.current===token&&!token.mutating)token.timer=setTimeout(()=>void read(token),3000);
   }
  })();
  return token.reading;
 }
 function start(next:View){
  if(posting.current)return;
  if(scope.current?.timer)clearTimeout(scope.current.timer);
  const token:Scope={view:next,reading:null,timer:null,mutating:false};
  scope.current=token;setPreview(null);setView(next);setPage(null);setStats(null);setError(false);void read(token);
 }
 useLayoutEffect(()=>{
  resetOperations();posting.current=false;setForbidden(false);setDraft(emptyFilters);setAcceptedCount(null);setPending(false);setSubmitting(false);setSubmissionOutcome(null);
  start(initial);
  return()=>{if(scope.current?.timer)clearTimeout(scope.current.timer);scope.current=null;sequence.current++;};
 },[api]);
 async function submit(item?:Failure,reviewed=false){
  const token=scope.current;if(!token||posting.current||pending||blocked||!stats||(!item&&!preview))return;
  setMessage('');setPreview(null);
  posting.current=true;sequence.current++;token.mutating=true;
  if(token.timer)clearTimeout(token.timer);
  setPending(true);setSubmitting(true);setAcceptedCount(null);setSubmissionOutcome(null);
  try {
   const options={method:'POST',headers:{'Content-Type':'application/json'},authorizationFeedback:'caller'} as const;
   if(item){
    const ticket=await api.request(retryPath,{...options,pathParams:{id:item.rendition_id},body:JSON.stringify({expected_generation:item.generation,reviewed})}) as components['schemas']['AlignmentTicket'];
    if(scope.current!==token)return;
    if(ticket.rendition_id!==item.rendition_id||ticket.generation!==item.generation+1)throw Error();
    setTickets(rows=>[item,...rows.filter(row=>row.rendition_id!==item.rendition_id)]);
    setPage(null);setStats(null);
    return;
   }
   const result=await api.request('/admin/alignment/backfill',{...options,body:JSON.stringify({preview_token:preview?.preview_token})}) as {accepted:unknown;stats:unknown};
   const fresh=alignmentStats(result?.stats);if(!Number.isSafeInteger(result?.accepted)||(result.accepted as number)<0)throw Error('unconfirmed acceptedCount');
   if(scope.current===token){
    setAcceptedCount(result.accepted as number);setError(false);
    // Never combine POST totals with rows from the previous read.
    setPage(null);setStats(expanded?null:fresh);
   }
  }catch(e){
   if(scope.current===token){
    if(denied(e)){revoke(token);return;}
    if(e instanceof ApiError&&(e.status===409||e.status===404)){
     setStats(null);setPage(null);setMessage(e.status===404?'该音频版本已不存在。':'状态已变更或媒体核验未通过，请核对最新结果。');return;
    }
    if(item){setMessage('未能确认单条重试结果，请核对最新状态。');return;}
    setPage(null);setStats(null);setError(true);setSubmissionOutcome(definitelyRejected(e)?'rejected':'unknown');
   }
  }finally{
   if(scope.current===token){
    setSubmitting(false);
    if(token.reading)await token.reading;
    token.mutating=false;
    await read(token);
    if(scope.current===token){posting.current=false;setPending(false);}
   }
  }
 }
 const blocked=sttBlocked(stt)||(stats&&(stt?.version!==stats.current_stt_version||page&&stt.version!==page.current_stt_version)?'识别配置版本已变化，等待读取最新配置。':'');
 useLayoutEffect(()=>{if(blocked)setPreview(null);},[blocked]);
 const active=(stats?.queued??0)+(stats?.running??0);
 const awaiting=Math.max(0,(stats?.eligible??0)-(stats?.failed??0));
 const counts=stats?[`共 ${stats.total} 个版本`,...(stats.total?[`${stats.word_complete} 个逐词就绪`]:[]),...(awaiting?[`${awaiting} 个待补算`]:[]),...(active?[`${active} 个排队、挂起或处理中`]:[])].join('，')+'。':'';
 const label=submitting?'正在提交…':error&&!forbidden?'重新读取':preview?'确认批量补算':'批量补算';
 const acceptedNotice=acceptedCount!==null?`本次新增排队 ${acceptedCount} 个版本。`:undefined;
 const outcomeCopy=submissionOutcome==='rejected'?'跟读字幕提交失败，请重试。':submissionOutcome==='unknown'?'补算结果尚未确认；请根据全站当前状态重试。':'';
 const copy=forbidden?'没有操作权限；请使用管理员账号打开此页面。':submitting?'正在提交…；请稍候，正在确认排队结果。':error?'字幕状态没有读取出来；请重新读取后再试。':!stats?'正在读取字幕状态…；读取完成后可以操作。':stats.failed?stats.batch_eligible?'跟读字幕生成失败，可以重试；音频完整性未核实。':'跟读字幕生成失败，请逐条核查；音频完整性未核实。':stats.eligible?outcomeCopy||(acceptedNotice?'全站字幕状态':''):stats.running?'正在生成跟读字幕；全站当前仍有版本在后台处理。':stats.queued?acceptedCount!==null&&acceptedCount>0?'已加入补算队列':'全站字幕状态；当前有版本排队、挂起或处理中。':!stats.total?'没有需要补算的版本；现有音频均已就绪，或还没有音频版本。':stats.word_complete<stats.total?'当前全站没有待补算的版本。':'全部现有版本已就绪；当前全站没有待补算或正在处理的版本。';
 const notice=acceptedNotice||(stats?.failed&&outcomeCopy?outcomeCopy.replace('；','，'):undefined);
 return <section id="captions" tabIndex={-1} className="p0-card alignment-maintenance" aria-label="跟读字幕维护">
  <h2>跟读字幕维护</h2>
  <p className="alignment-maintenance-scope">为所有用户的全部现有音频版本补算跟读字幕。</p>
  <p className="note">包括历史修订和回收站。逐词字幕已就绪、排队、挂起或处理中的版本会自动跳过。</p>
  {stats&&<p>全站当前：{counts}</p>}
  {(expanded||!!stats?.failed||view.mode==='summary'&&!stats)&&<Button className="alignment-toggle" aria-expanded={expanded} aria-controls={expanded?'alignment-failures':undefined}
   disabled={pending} onClick={()=>start({...view,mode:expanded?'summary':'details'})}>
   {stats?`${stats.failed} 个生成失败`:'失败明细'} · {expanded?'收起':'展开'}
  </Button>}
  {tickets.map(item=><RetryRow key={item.rendition_id+":"+item.generation} api={api} item={item} revoke={()=>{if(scope.current)revoke(scope.current);}}/>)}
  {message&&<p role="alert">{message}</p>}
  {removal&&<RemovalDialog api={api} id={removal} revoke={()=>{if(scope.current)revoke(scope.current);}} finish={notice=>{setRemoval(null);if(notice){setMessage(notice);start(view);}}}/>}
  {expanded&&<AlignmentFailures remove={id=>{if(!pending){setPreview(null);setRemoval(id);}}} disabled={pending||!!blocked} retry={(item,reviewed)=>void submit(item,reviewed)} page={page} draft={draft} edit={setDraft} pending={pending}
   apply={filters=>start({...view,filters,cursors:[]})} index={view.cursors.length}
   previous={()=>start({...view,cursors:view.cursors.slice(0,-1)})}
   next={()=>{if(page?.next_cursor)start({...view,cursors:[...view.cursors,page.next_cursor]});}}/>}
  {copy&&<AlignmentFeedback copy={copy} notice={notice} warn={error||forbidden||!!submissionOutcome||!!stats?.failed} busy={submitting||!stats&&!error}/>}
  {blocked&&!error&&<p className="note">{blocked}</p>}
  {stats&&stats.eligible>0&&<p>可批量补算 {stats.batch_eligible} 个，需单独核查 {stats.eligible-stats.batch_eligible} 个。</p>}
  {preview&&<aside className="alignment-operation" aria-label="批量补算预览">
   <b>全站预计入队 {preview.batch_eligible} 个，跳过 {preview.total-preview.batch_eligible} 个</b>
   <p>排队、挂起或运行 {preview.queued+preview.running} · 逐词就绪 {preview.word_complete} · 修复副本 {preview.skipped_repair}</p>
   <p>内容不可用 {preview.skipped_content} · 疑似漏读 {preview.skipped_incomplete} · 媒体故障 {preview.skipped_media}</p>
   <p>保留音频，优先修复损坏的字幕文件。</p>
  </aside>}
  <div className="alignment-maintenance-action">
   <Button variant="primary" title={(!error&&blocked)||copy||undefined} disabled={pending||forbidden||!error&&(!!blocked||!stats||!stats.batch_eligible)}
    onClick={()=>{const token=scope.current;if(error&&token)void read(token);else if(preview)void submit();else setPreview(stats);}}>{label}</Button>
   {preview&&<Button onClick={()=>setPreview(null)}>取消</Button>}
  </div>
  {stats&&!stats.eligible&&active>0&&<p className="note">已有任务在排队、运行或挂起，无需重复提交。</p>}
  <p className="note">补算在后台进行，范围为全站，不受明细筛选影响。</p>
 </section>;
}
