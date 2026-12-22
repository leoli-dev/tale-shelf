import {createContext,useContext,useEffect,useRef,useState,type ReactNode} from 'react';
import type {Job} from '../queue/data';
import {message,type Api} from '../library/data';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {canReplace,diagnosticLocation,segmentLabel,qualityLabel,qualityPath,reportView,type Action,type Report} from './quality';
import {NarrationReport,narrationLabel} from './NarrationReport';
import {HeldListening,HeldReviewLinks,type ListenPreview} from './HeldReview';
import {QualityActions} from './QualityActions';
import {qualityHeaders} from './QualityConsent';
import {uncertainWrite} from './preset-selection';
import {FactoryQualitySheet,type FactoryQualityTarget} from './FactoryQuality';
import './GenerateSheet.css';
import './QualityReport.css';

type Target={id:string;job?:Job;title:string;narration?:boolean;listen?:ListenPreview;factory?:FactoryQualityTarget};
const Open=createContext<((target:Target)=>void)|null>(null);
export function QualityHost({children,api,refresh,onLocateWarning}:{children:ReactNode;api?:Api;refresh:()=>void;onLocateWarning?:()=>void}){
 const [target,open]=useState<Target|null>(null);
 return <Open.Provider value={api?open:null}>{children}
  {target&&api&&(target.factory?
    <FactoryQualitySheet key={`${target.id}:${target.factory.sectionId}:${target.factory.revisionId??''}`} target={target.factory} api={api} close={()=>open(null)} onLocate={onLocateWarning}/>:
    target.listen?
    <HeldListening key={target.id} id={target.id} preview={target.listen} api={api} close={()=>open(null)} refresh={refresh}/>:
    target.narration||target.job?.automatic?
      <NarrationReport key={target.id} id={target.id} api={api} title={target.title} close={()=>open(null)} refresh={refresh}/>:
      <QualitySheet key={target.id} api={api} target={target} close={()=>open(null)} refresh={refresh}/>)}
 </Open.Provider>;
}
export function useQualityHostOpen(){return useContext(Open);}
export function FactoryQualityLink({target,className,role,label}:{target:FactoryQualityTarget;className?:string;role?:'menuitem';label?:string}){
 const open=useContext(Open);
 if(!open)return null;
 const warnings=target.verdict==='passed_with_warnings'||(target.warningCount??0)>0;
 const text=label??(warnings?`质检警告 ${target.warningCount??0} 处 ›`:'质检通过 ›');
 return <Button role={role} className={className??'p0-small quality-link'} aria-label={`${target.title} · ${warnings?`质检警告 ${target.warningCount??0} 处`:'质检通过'} · 查看质检与警告`}
  onClick={()=>open({id:target.renditionId,title:target.title,factory:target})}>{text}</Button>;
}
export function QualityLink({job,id,title,role,narration}:{job?:Job;id?:string;title?:string;role?:'menuitem';narration?:boolean}){
 const open=useContext(Open);
 if(!open||(!job?.automatic&&!job?.quality&&!id))return null;
 const label=narration?'自动朗读报告':job?.automatic?narrationLabel(job.automatic,job.status):job?.quality?qualityLabel(job.quality,job.status):'质检报告';
 const name=title??job?.section_title??'本节';
 if(!role&&job?.status==='paused'&&job.control!=='cancel'&&job.automatic?.phase==='review'&&job.automatic.review_counts){
   const counts=job.automatic.review_counts;
   return <HeldReviewLinks job={job} counts={counts} report={()=>open({id:job.id,job,title:name})}
     listen={skipListening=>open({id:job.id,title:name,listen:{...counts,model:job.model_display_name,skipListening}})}/>;
 }
 return <Button role={role} className={role?undefined:"p0-small quality-link"} aria-label={name+' · '+label+' · 查看质检报告'}
  onClick={()=>open({id:job?.id??id!,job,title:name,narration})}>{role?'查看质检报告':label+' ›'}</Button>;
}

function Details({report:v}:{report:Report}){
 const r=v.recovery,d=v.diagnostic;
 return <section>
  <h3>{qualityLabel({...r,current_revision:v.current_revision,state:v.state},r.job_status)}</h3>
  {v.source_id&&<p>{r.generation===0?'原版检查，不合成':'局部修复，整节复检通过后另存新版'} · 原版 {v.source_id}</p>}
  <p>原修订 {v.section_revision_id} · {v.model_key}</p>
  {d&&<Banner kind="warn">首个疑点 · {{gap:'疑似漏读',repeat:'疑似复读',difference:'识别差异'}[d.kind]}，{d.left}–{d.right} 秒，{diagnosticLocation(v)}识别可能有误。</Banner>}
  <p>识别配置 v{v.stt_version} · 已检 {v.windows_done} 窗 · 累计请求 {v.requests} 次（含结果未明的预留）</p>
  <p>每原段最多 {r.round_limit} 轮 · 额外合成 {r.extra_tts}/{r.tts_limit} 次 · 额外识别 {r.extra_stt}/{r.stt_limit??'待定'} 窗</p>
  {r.rounds.length>0&&<details><summary>修复记录（{r.rounds.length} 轮）</summary>
   {r.rounds.map(t=><p key={t.generation}>第 {t.generation} 轮 · 原段从第 {t.start_char+1} 字开始 · {(v.model_key==='cosyvoice'?{missing:'漏读或错读',repeat:'复读或多读'}:{missing:'漏读',repeat:'复读'})[t.defect]} · {{seed:'换种子',steps:'调整步数',split:'拆句'}[t.strategy]} · {t.leaves} 块 {t.seed!==null&&'种子 '+t.seed} {t.num_step!==null&&'步数 '+t.num_step}</p>)}
   <p>参数来自请求记录，服务端是否采用未知。</p></details>}
  {r.leaves&&<details><summary>发布分块（{r.leaves.length}）</summary>{r.leaves.map((t,i)=><p key={t.start_char}>{segmentLabel(t,i)} {t.seed!=null&&'种子 '+t.seed} {t.num_step!=null&&'步数 '+t.num_step}</p>)}</details>}
  {r.exhausted&&<Banner kind="warn">本次修复预算已耗尽，未发布。原有音频不受影响。{r.replacement?'已另建任务 '+r.replacement:canReplace(v)?'建议更换模型。':''}</Banner>}
  <p>临时文件待删除 {r.pending_deletions} 项。计数为零也无法确认全部清理完毕。</p>
 </section>;
}

type Attempt={body:Action;version?:number;key:string;quoted?:(value:unknown)=>void};
function QualitySheet({target,api,close,refresh}:{target:Target;api:Api;close:()=>void;refresh:()=>void}){
 const {id,job}=target;
 const [report,setReport]=useState<Report>(),[epoch,reload]=useState(0),[error,setError]=useState(''),[notice,setNotice]=useState('');
 const [pending,setPending]=useState<Attempt>(),[busy,setBusy]=useState(false);
 const writing=useRef(false),controller=useRef<AbortController|null>(null);
 useEffect(()=>{
  const abort=new AbortController();
  setReport(undefined);
  void api.request('/jobs/{id}/quality',{pathParams:{id},signal:abort.signal}).then(reportView)
   .then(v=>{if(!abort.signal.aborted)setReport(v);})
   .catch(()=>{if(!abort.signal.aborted)setError(previous=>previous+' 无法读取质检报告，任务可能已失效。');});
  return()=>{abort.abort();controller.current?.abort();};
 },[api,id,epoch]);
 async function submit(attempt:Attempt){
  if(writing.current)return;
  writing.current=true;setBusy(true);setError('');setNotice('');
  const abort=new AbortController();controller.current=abort;
  const {body,key,version,quoted}=attempt;
  try{
   const result=await api.request(qualityPath(body),{method:'POST',pathParams:{id},signal:abort.signal,
    headers:{'Content-Type':'application/json','Idempotency-Key':key,...qualityHeaders(version)},body:JSON.stringify(body)});
   if(abort.signal.aborted)return;
   setPending(undefined);
   if(quoted){quoted(result);return;}
   const response=result as {status:string;state:string;job_id?:string};
   if('digest' in body){
    const expected={retry:'pending',approve:'approved',missing:'missing',repeat:'repeat'};
    if(response?.state!==expected[body.action])throw Error();
   }else if(!['queued','exhausted'].includes(response?.status)||body.action==='regenerate'&&!response.job_id)throw Error();
   setNotice(response.status==='exhausted'?'预算已耗尽，任务停止。':body.action==='regenerate'?'已创建独立任务，原批次与本书默认声音未变。':'操作已确认。');
   setReport(undefined);reload(n=>n+1);refresh();
  }catch(e){
   if(abort.signal.aborted)return;
   if(!quoted&&uncertainWrite(e)){setPending(attempt);setError('操作结果未确认。请用原授权重试确认，避免重复提交。');}
   else{
    setPending(undefined);setReport(undefined);
    setError(message(e)+' 已清除上次选择，请核对最新报告和授权。');
    reload(n=>n+1);refresh();
   }
  }finally{writing.current=false;if(!abort.signal.aborted)setBusy(false);}
 }
 const locked=busy||!!pending;
 return <Sheet open wide sheet title="音频质检报告" subtitle={target.title} subtitleKind="book" onClose={close} closeDisabled={busy} className="generate-sheet quality-sheet">
  <div className="body" aria-busy={busy}>
   {notice&&<p role="status">{notice}</p>}
   {!report&&!error&&<p role="status">正在读取报告…</p>}
   {report&&<><Details report={report}/>
    {!job&&!report.current_revision&&<p>此版本对应旧正文，位置仅适用于原修订。</p>}
    {job&&!pending&&<fieldset disabled={locked} key={epoch}><QualityActions api={api} job={job} report={report} locked={locked}
     send={(body,version,quoted)=>submit({body,version,quoted,key:crypto.randomUUID()})}/></fieldset>}</>}
  </div>
  <div className="foot">
   {error&&<p role="alert">{error}</p>}
   <div className="quality-buttons">
    {pending?<Button disabled={busy} onClick={()=>void submit(pending)}>重试确认</Button>:<Button disabled={busy} onClick={()=>{setNotice('');setError('');setReport(undefined);reload(n=>n+1);}}>重新读取报告</Button>}
    <Button disabled={busy} onClick={close}>{report&&canReplace(report)?'暂不处理':'关闭报告'}</Button>
   </div>
  </div>
 </Sheet>;
}
