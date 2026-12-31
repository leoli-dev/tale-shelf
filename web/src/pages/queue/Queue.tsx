import {Signal} from '../../ui/Signal';
import {useQueueHistory} from '../../features/queue/useQueueHistory';
import {navigate} from '../../features/navigation/navigation';
import {QueueFilters,queueSelection,type QueueTab,type FilterData} from './QueueFilters';
import {QueueHistory,QueueHistoryPager} from './QueueHistory';
import {BatchGroup} from './BatchGroup';
import {providerWarnings} from '../../features/tts/provider-warnings';
import {useEffect,useRef,useState} from 'react';
import {createPortal} from 'react-dom';
import type {RouteProps} from '../../routes';
import {ApiError} from '../../api/client';
import {useQueue} from '../../features/queue/QueueProvider';
import {resumeWarning,batchAcknowledgement,captureBatchRetrySnapshot,reconcileBatchNotice,type BatchAction,type BatchCommandNotice,compareHistoryVersion,queueFilters,queueView,queueJobs,batchJobs,providerHealth,visibleDropAfter,type Job} from '../../features/queue/data';
import {useReorder} from '../../features/reorder/useReorder';
import {json,message} from '../../features/library/data';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {Icon} from '../../ui/Icon';
import {StatusChip} from '../../ui/StatusChip';
import {QualityHost} from '../../features/tts/QualityReport';
import {isFactoryJob,jobControlRequest} from '../../features/tts/factory';
import {JobRow} from './JobRow';
import './Queue.css';
export function Queue({api,headerActions,actor}:RouteProps){
 const {view,error,readVersion,readView,readSerial,setJob,setBatchResult,refresh,invalidateOrder}=useQueue(),[busy,setBusy]=useState(false),[notice,setNotice]=useState('');
 const {tab,book,chapter}=queueSelection(window.location.search),filtered=!!(book||chapter);
 const [filterResult,setFilterResult]=useState<{scope:string;data:FilterData}|null>(null),[filterFailure,setFilterFailure]=useState({scope:'',message:''});
 const filterScope=actor+'|'+book+'|'+chapter,filters=filterResult?.scope.startsWith(actor+'|')?filterResult.data:null,counts=filterResult?.scope===filterScope?filterResult.data.counts:undefined,filterError=filterFailure.scope===filterScope?filterFailure.message:'';
 function setFilterError(value:string){setFilterFailure({scope:filterScope,message:value});}
 const facetRequest=useRef(0),facetOwnership=useRef(''),latestFacetVersion=useRef({actor,version:'0:0'});
 if(latestFacetVersion.current.actor!==actor)latestFacetVersion.current={actor,version:'0:0'};
 const signature=view?[...queueJobs(view).values()].map(j=>JSON.stringify([j.id,j.status,j.finished_at_ms,j.book_id,j.chapter_id,j.section_position,j.chapter_position,j.section_title,j.book_title,j.chapter_title,j.book_cover_url])).sort().join('|'):'';
 const facetKey=filterScope+'|'+signature;facetOwnership.current=facetKey;
 const [filterReload,setFilterReload]=useState(0);
 const query:Record<string,string>={...(book?{book_id:book}:{}),...(chapter?{chapter_id:chapter}:{})};
 function beginFacetRead(){return {serial:++facetRequest.current,key:facetOwnership.current.startsWith(filterScope+'|')?facetOwnership.current:facetKey};}
 function admitFacet(data:FilterData,ticket:{serial:number;key:string}){if(ticket.serial!==facetRequest.current||ticket.key!==facetOwnership.current||compareHistoryVersion(data.history_version,latestFacetVersion.current.version)<0)return;latestFacetVersion.current.version=data.history_version;setFilterResult({scope:filterScope,data});}
 function change(next:QueueTab,b:string,c:string){const q=new URLSearchParams({tab:next,...(b?{book:b}:{}),...(b&&c?{chapter:c}:{})});navigate('/queue?'+q.toString(),{preserveView:true});}
 useEffect(()=>{let controller:AbortController|null=null;const read=()=>{controller?.abort();controller=new AbortController();const signal=controller.signal,ticket=beginFacetRead();setFilterError('');void api.request('/jobs/filters',{query,signal}).then(data=>{if(!signal.aborted&&ticket.serial===facetRequest.current&&ticket.key===facetOwnership.current)admitFacet(queueFilters(data),ticket);}).catch(e=>{if(!signal.aborted&&ticket.serial===facetRequest.current&&ticket.key===facetOwnership.current)setFilterError(message(e));});};read();const timer=setInterval(read,view?.active.length?3000:30000);return()=>{clearInterval(timer);controller?.abort();facetRequest.current++;};},[api,book,chapter,signature,filterReload]);
 const history=useQueueHistory({api,actor,tab,book,chapter,facet:filters,admitFacet,beginFacetRead});
 const historyError=history.error,loading=history.loading;
 const matches=(j:Job)=>(!book||j.book_id===book)&&(!chapter||j.chapter_id===chapter);
 const visibleBatches=new Set(view?.active.filter(matches).map(j=>j.batch_id).filter(Boolean));
 const jobs=view?queueJobs(view):new Map<string,Job>();
 const [batchMessages,setBatchMessages]=useState<Record<string,BatchCommandNotice>>({});
 const [controlledJobs,setControlledJobs]=useState<Set<string>>(new Set());
 useEffect(()=>{if(!readView)return;setBatchMessages(previous=>{let changed=false;const next={...previous};for(const [id,result] of Object.entries(previous)){const current=reconcileBatchNotice(readView,id,result,readVersion);if(current.text!==result.text||current.pending!==result.pending||current.warn!==result.warn){next[id]=current;changed=true;}}return changed?next:previous;});},[readView,readVersion]);
 const batchPositions=new Map(view?.batches.flatMap(batch=>batch.job_ids.map((id,index)=>[id,{ordinal:index+1,total:batch.total}] as const))??[]);
 const active=(view?.active??[]).filter(j=>matches(j)||!!j.batch_id&&visibleBatches.has(j.batch_id));
 const jOrdinal=(j:Job)=>batchPositions.get(j.id)?.ordinal??0;
 const movableCache=new Map<string,boolean>();
 const movableBatch=(id:string)=>{const cached=movableCache.get(id);if(cached!==undefined)return cached;const members=active.filter(j=>j.batch_id===id);const same=active.filter(j=>j.priority===members[0]?.priority),indices=same.flatMap((j,i)=>j.batch_id===id?[i]:[]),contiguous=!!indices.length&&indices.at(-1)!-indices[0]+1===indices.length;const canonical=members.every((j,i)=>i===0||jOrdinal(members[i-1])<jOrdinal(j));const result=contiguous&&canonical&&members.length>0&&members.every(j=>['queued','retry_wait'].includes(j.status)&&!j.control)&&new Set(members.map(j=>j.priority)).size===1;movableCache.set(id,result);return result;};
 const eligible=active.filter(j=>['queued','retry_wait'].includes(j.status)&&!j.control&&(!j.batch_id||movableBatch(j.batch_id)));
 const units=[...new Set(eligible.map(j=>j.batch_id??j.id))];
 const unitJobMap=new Map<string,Job[]>();
 for(const job of eligible){const key=job.batch_id??job.id;let list=unitJobMap.get(key);if(!list){list=[];unitJobMap.set(key,list);}list.push(job);}
 for(const list of unitJobMap.values())if(list.length>1)list.sort((a,b)=>jOrdinal(a)-jOrdinal(b));
 const unitJobs=(id:string)=>unitJobMap.get(id)??[];
 const priorityGroups=[...new Set(eligible.map(j=>j.priority))].sort((a,b)=>b-a).map(priority=>({id:'queue-'+priority,items:units.filter(id=>unitJobs(id)[0].priority===priority)}));
 const scopeKey=tab+'|'+book+'|'+chapter;

 async function mutate(action:()=>Promise<unknown>){if(busy)return;setBusy(true);setNotice('');try{await action();await refresh();}catch(e){setNotice(message(e));}finally{setBusy(false);}}
 async function controlJob(job:Job,action:'pause'|'resume'|'retry'|'retry_full'|'cancel'){
  if(busy)return;
  const warning=action==='resume'&&resumeWarning(job.error_code);
  if(warning&&!window.confirm(warning))return;
  const submittedRead=readSerial();setBusy(true);setNotice('');
  try{
   const result=await api.request(`/jobs/{id}/${action}`,{method:'POST',pathParams:{id:job.id},...jobControlRequest(job,action)}) as Job;
   setJob(result,submittedRead);setFilterReload(n=>n+1);setControlledJobs(ids=>new Set([...ids,job.id]));
   await refresh();
   if(tab==='done'||tab==='failed')await history.refresh();
  }catch(e){
   if(action==='retry'&&isFactoryJob(job)&&e instanceof ApiError&&e.status===422)
    setNotice('本次不能重试：可复用的旧任务已过期或不可用，请重新发起生成或清理任务。');
   else if(action==='retry_full'&&isFactoryJob(job)&&e instanceof ApiError&&e.status===422)
    setNotice('本次不能完全重试：原任务配置、授权或原参考音已不可用，请重新发起生成。');
   else setNotice((action==='retry'&&isFactoryJob(job)?'本次不能重试：':'')+message(e));
   if(isFactoryJob(job))await refresh();
  }finally{setBusy(false);}
 }
 const previewAllowed=(groups:{id:string;items:string[]}[])=>{const order=groups.flatMap(g=>g.items.flatMap(id=>unitJobs(id)));const projected=active.map(j=>eligible.some(x=>x.id===j.id)?order.shift()??j:j);return units.filter(id=>active.some(j=>j.batch_id===id)).every(id=>{const same=projected.filter(j=>j.priority===unitJobs(id)[0].priority),positions=same.flatMap((j,i)=>j.batch_id===id?[i]:[]);return !!positions.length&&positions.at(-1)!-positions[0]+1===positions.length;});};
 const reorder=useReorder({groups:priorityGroups,canPreview:previewAllowed,lockGroups:true,contextKey:scopeKey+'|'+view?.order_version,disabled:busy||filtered||tab!=='active'||!view?.order_version,disabledReason:filtered?'筛选时不能调整顺序。':undefined,label:id=>view?.batches.find(b=>b.id===id)?.label??eligible.find(j=>j.id===id)?.section_title??'任务',unit:'项',groupName:()=> '队列',onCommit:async(_id,groups)=>{if(busy||filtered||tab!=='active'||queueSelection(window.location.search).tab+'|'+queueSelection(window.location.search).book+'|'+queueSelection(window.location.search).chapter!==scopeKey)return false;setBusy(true);try{const job_ids=groups.flatMap(group=>group.items.flatMap(unit=>unitJobs(unit).map(j=>j.id)));await api.request('/queue/order',{method:'PUT',...json({scope:'units',job_ids,expected_order:view?.order_version})});invalidateOrder();return !!await refresh();}catch(e){setNotice(message(e));await refresh();return false;}finally{setBusy(false);}}});
 const ordered=(reorder.preview??priorityGroups).flatMap(group=>group.items),queued=ordered.flatMap(id=>unitJobs(id));
 const dropAfter=reorder.preview?visibleDropAfter(ordered,reorder.active):null;



 async function controlBatch(id:string,action:BatchAction) {
  if(busy)return;
  const submittedRead=readSerial(),retryBefore=action==='retry'?captureBatchRetrySnapshot(view,id):undefined;
  setBusy(true);setInFlightBatches(ids=>new Set([...ids,id]));
  try {
   const committed=queueView(await api.request(`/batches/{id}/${action}`,{method:'POST',pathParams:{id}}));
   const acknowledged=batchAcknowledgement(action,readSerial(),retryBefore);setBatchResult(committed,id,submittedRead);
   if(action==='cancel')setControlledBatches(ids=>new Set([...ids,id]));
   if(action==='retry')setFilterReload(n=>n+1);
   setBatchMessages(previous=>({...previous,[id]:acknowledged}));
   await refresh();
   if(action==='retry'&&(tab==='done'||tab==='failed'))await history.refresh();

  } catch(e) {
   const verb={pause:'暂停',resume:'继续',cancel:'取消',retry:'重试失败'}[action];
   const text=e instanceof ApiError&&e.code==='BATCH_CONTROL_BUSY'?e.message:'没能'+verb+'这一批，请稍后再试。';
   setBatchMessages(previous=>({...previous,[id]:{pending:false,warn:true,text}}));
   throw new Error('批次操作未完成');
  } finally {setBusy(false);setInFlightBatches(ids=>new Set([...ids].filter(value=>value!==id)));}
 }
 const renderedBatches=new Set<string>();
 const previewEligible=[...queued];
 const displayed=reorder.preview?active.map(j=>eligible.some(x=>x.id===j.id)?previewEligible.shift()??j:j):active;
 const activeRows=[...displayed.filter(j=>j.status==='running'),...displayed.filter(j=>j.status!=='running'&&j.status!=='paused'),...displayed.filter(j=>j.status==='paused')];
 // Keep action results in this mounted page as terminal summaries. This
 // also preserves their disclosure as the cancellation focus destination.
 const [controlledBatches,setControlledBatches]=useState<Set<string>>(new Set());
 const [inFlightBatches,setInFlightBatches]=useState<Set<string>>(new Set()),[dialogOwners,setDialogOwners]=useState<Set<string>>(new Set());
 const renderBatch=(id:string)=>{const batch=view?.batches.find(b=>b.id===id);if(!batch||renderedBatches.has(id))return null;renderedBatches.add(id);const members=batchJobs(batch,jobs);if(!members.some(matches))return null;return <BatchGroup key={id} batch={batch} jobs={members} busy={busy} health={providerHealth(members[0],view!.providers)} queuePaused={view!.paused} reorder={reorder} dropGroup={movableBatch(id)&&!filtered?'queue-'+members.find(j=>['queued','retry_wait'].includes(j.status))?.priority:undefined} reorderDisabled={busy||filtered||!movableBatch(id)||!batch.active_count} onDialogChange={open=>setDialogOwners(ids=>open?new Set([...ids,id]):new Set([...ids].filter(value=>value!==id)))} act={action=>controlBatch(id,action)} jobAct={(job,action)=>void controlJob(job,action)}/>;};
 const retainedBatchIds=[...new Set([...controlledBatches,...inFlightBatches,...dialogOwners])].filter(id=>{const batch=view?.batches.find(b=>b.id===id);return !!batch&&batchJobs(batch,jobs).some(matches);});
 const terminalRows=[...controlledJobs].map(id=>jobs.get(id)).filter((j):j is Job=>!!j&&!j.batch_id&&matches(j)&&['canceled','failed'].includes(j.status));
 return <QualityHost key={actor} api={api} refresh={()=>{void refresh();if(tab==='done'||tab==='failed')void history.refresh();}}><div className="queue-page" role="region" aria-label="生成队列">{headerActions&&tab==='active'&&!!active.length&&createPortal(<Button disabled={busy||!view} title="暂停所有排队中的任务；当前步骤完成后停下" onClick={()=>void mutate(async()=>{await api.request(view?.paused?'/queue/resume':'/queue/pause',{method:'POST'});})}><Icon name={view?.paused?'play':'pause'}/>{busy?'正在处理…':view?.paused?'继续排队':'暂停排队'}</Button>,headerActions)}
 <QueueFilters tab={tab} book={book} chapter={chapter} data={filters} counts={tab==='active'||history.version===filters?.history_version?counts:undefined} change={change}/>
 {tab!=='active'&&<p className="queue-description">已完成和失败的记录通常保留 30 天；Factory 成品已生成但未入库、需要清理的失败记录会保留到清理完成，可能超过 30 天。</p>}
 {view&&providerWarnings(view.providers.map(p=>({id:p.provider_id,label:p.label,health:p.health_status})),view).map(w=><Banner key={w.id} kind="warn">{w.text}</Banner>)}{view?.paused&&<Banner>队列已暂停，当前步骤完成后停下。</Banner>}{notice&&<Banner icon={notice.startsWith("这一批已暂停")?"clock":undefined}>{notice}</Banner>}{Object.entries(batchMessages).map(([id,result])=>{const label=view?.batches.find(b=>b.id===id)?.label;return <Banner key={id} kind={result.warn?'warn':undefined} icon={result.text.startsWith('这一批已暂停')?'clock':undefined}>{label&&<span>{label}：</span>}<span>{result.text}</span></Banner>;})}{error&&<Banner kind="warn">{error}<Button disabled={busy} onClick={()=>void refresh()}>重新读取</Button></Banner>}{filterError&&<Banner kind="warn">{filterError}<Button onClick={()=>setFilterReload(n=>n+1)}>重新读取</Button></Banner>}
 {!view&&!error?<p role="status">正在读取生成队列…</p>:view&&tab==='active'&&<>
 {!active.length&&!retainedBatchIds.length&&!terminalRows.length&&<div className="queue-empty" role="status"><Signal icon="jobs"/><b>没有正在生成的任务</b>在书页或阅读页选择「生成音频」，任务会出现在这里。<br/><a href={'/queue?'+new URLSearchParams({tab:'done',...(book?{book}:{}),...(chapter?{chapter}:{})})}>查看已完成的 {counts?.completed??0} 个任务 ›</a></div>}
 {filtered&&!!active.length&&<p className="queue-help">筛选时不能调整顺序。批量任务保留完整批次，暂停和取消作用于整批。</p>}
 <ul className="p0-jobs bt-batches">{[...activeRows.map(j=>j.batch_id?renderBatch(j.batch_id):<JobRow key={j.id} job={j} filtered={filtered||!eligible.some(x=>x.id===j.id)} dropGroup={'queue-'+j.priority} batch={batchPositions.get(j.id)} dropAfter={j.id===dropAfter} health={providerHealth(j,view.providers)} reorder={reorder} busy={busy} act={(job,action)=>void controlJob(job,action)}/>),...retainedBatchIds.map(id=>renderBatch(id)),...terminalRows.map(j=><JobRow key={j.id} job={j} reorder={reorder} busy={busy} act={(job,action)=>void controlJob(job,action)}/>) ]}</ul>
 {!!active.length&&<div className="p0-qhead" role="group" aria-label="来源状态"><span>并发占用</span>{view.providers.map(p=><StatusChip key={p.provider_id} kind={p.health_status==='offline'?'offline':p.health_status==='auth_failed'?'auth':p.health_status==='error'?'error':p.running?'ok':''}>{p.label} {p.health_status==='offline'?'离线，恢复后自动继续':p.health_status==='auth_failed'?'来源密钥无效':`${p.running} / ${p.max_concurrency}`}</StatusChip>)}</div>}
 <p id="reorder-help" className="sr">空格或 Enter 拿起，方向键移动，Enter 放下，Esc 取消。</p><p className="p0-live sr" role="status">{reorder.announcement}</p></>}
 {tab!=='active'&&<>
  {historyError&&!history.extending&&<Banner kind="warn">{historyError}<Button onClick={()=>void history.refresh()}>重新读取</Button></Banner>}
  {loading&&!history.items.length?<p role="status">正在读取任务记录…</p>:!history.items.length&&!historyError&&<div className="queue-empty" role="status"><Signal icon={tab==='done'?'history':'check'}/><b>{tab==='done'?'还没有已完成的任务':'没有失败的任务'}</b></div>}
  {loading&&!history.extending&&history.items.length>0&&<p role="status">任务记录正在更新…</p>}
  <QueueHistoryPager key={history.scope} history={history}>
   <QueueHistory items={history.items} reorder={reorder} busy={busy} act={(job,action)=>void controlJob(job,action)} batchRetry={tab==='failed'?batchId=>controlBatch(batchId,'retry'):undefined}/>
  </QueueHistoryPager>
 </>}
 </div></QualityHost>;
}
