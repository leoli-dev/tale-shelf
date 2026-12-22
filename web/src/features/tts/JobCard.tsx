import {plannerLabel} from './audio-presentation';
import {FactoryQualityLink,QualityLink} from './QualityReport';
import {qualityBlocked} from './quality';
import {Button} from '../../ui/Button';
import {Progress} from '../../ui/Progress';
import {resumeWarning,heldListeningStatus,jobProgress,jobPresentation,type Job} from '../queue/data';
import {factoryFailureSummary,factoryFullRetryAllowed,factoryReasonLabels,factoryRetryDecision,formatDeadline,isFactoryJob} from './factory';
import './JobCard.css';
import './FactoryUI.css';

function jobStatus(j:Job){
 if(j.status==='running')return `生成中 ${j.chunks_done} / ${j.chunks_total} 块`;
 if(j.status==='failed')return '失败';
 if(j.status==='paused'){
  if((j.quality?.state==='review'||j.automatic?.review_counts)&&j.chunks_total>0&&j.chunks_done===j.chunks_total)
   return '合成完成，待复核';
  return '已暂停';
 }
 if(j.status==='retry_wait')return '等待重试';
 return `排队中${j.position===null?'':` 第 ${j.position} 位`}`;
}

function FactoryCard({job:j,busy,act}:{job:Job;busy:boolean;act:(action:'pause'|'resume'|'cancel'|'retry'|'retry_full')=>void}){
 const view=jobPresentation(j);
 const retry=factoryRetryDecision(j);
 const needsDisposal=j.needs_disposal===true||(j.phase==='ready'&&j.status==='failed');
 const fullRetry=factoryFullRetryAllowed(j);
 const failure=factoryFailureSummary(j.failure_preview??null);
 const atLimit=j.error_message?.startsWith('Qwen3-TTS reached its generation budget')
  ||j.error_message?.startsWith('Qwen3-TTS 在朗读完成前已达到生成上限');
 const qualityTarget=j.status==='completed'&&j.result_rendition_id&&j.section_id?{
  renditionId:j.result_rendition_id, sectionId:j.section_id,
  title:j.section_title??j.voice_display_name, revisionNumber:j.revision_number??undefined,
  isCurrentRevision:undefined, verdict:j.quality_verdict??null, warningCount:j.warning_count??null,
 }:undefined;
 return <section id={`audio-job-${j.id}`} tabIndex={-1} className={`p0-jobcard factory-job ${j.status==='failed'?'failed':''}`} data-job-id={j.id} data-status={j.status}>
  <div className="top"><b>{j.model_display_name}</b><span className="state">{`${view.title}${view.right?` ${view.right}`:''}`}</span></div>
  <p className="note">{[j.voice_display_name,typeof j.attempt_no==='number'?`第 ${j.attempt_no} 轮`:''].filter(Boolean).join('　')}</p>
  {j.status==='failed'&&<details className="job-error" open={needsDisposal||undefined}>
   <summary>{needsDisposal?'成品未入库，需清理':atLimit?'超出生成上限，建议缩短文本':'查看失败原因'}</summary>
   {j.error_message&&<p>{j.error_message}</p>}
   {failure&&<p>{failure}{j.phase==='ready'?'。':''}</p>}
   {j.failure_preview&&j.failure_preview.issues.length>0&&<ul className="factory-failure-issues">
    {j.failure_preview.issues.map((issue,i)=><li key={`${issue.start_char}-${issue.end_char}-${i}`}>
     原文第 {issue.start_char+1}–{issue.end_char} 字 · {factoryReasonLabels(issue.reasons).join('、')}
    </li>)}
   </ul>}
   {j.failure_preview&&j.failure_preview.issue_count>j.failure_preview.issues.length&&<p>另有 {j.failure_preview.issue_count-j.failure_preview.issues.length} 处未显示。</p>}
  </details>}
  {view.sub&&<p className="note">{view.sub}</p>}
  {j.status==='paused'&&(j.error_code==='TTS_UNCERTAIN'||j.error_code==='MEDIA_STAGE')&&<p className="note">{j.error_message}</p>}
  {view.progress&&<Progress value={jobProgress(j)} label="本节生成进度"/>}
  {qualityTarget&&<FactoryQualityLink target={qualityTarget}/>}
  <div className="btns">
   {j.status==='failed'?<>
    {retry.allowed&&<Button disabled={busy} title={`按第 ${j.attempt_no??1} 轮重试${typeof j.reuse_until_ms==='number'?`，可在 ${formatDeadline(j.reuse_until_ms)} 前复用合格片段`:''}`} onClick={()=>act('retry')}>重试</Button>}
    {fullRetry&&<Button disabled={busy} title="不复用旧结果，创建新的 Factory 任务从头生成" onClick={()=>act('retry_full')}>完全重试</Button>}
    <Button disabled={busy} onClick={()=>act('cancel')}>{needsDisposal?'清理':'取消'}</Button>
   </>:<>
    {j.control!=='cancel'&&<Button disabled={busy} onClick={j.status==='paused'?()=>act('resume'):()=>act('pause')}>{j.status==='paused'?'继续':'暂停'}</Button>}
    <Button disabled={busy} onClick={()=>act('cancel')}>取消</Button>
   </>}
  </div>
 </section>;
}

export function JobCard({job:j,busy,act}:{job:Job;busy:boolean;act:(action:'pause'|'resume'|'cancel'|'retry'|'retry_full')=>void}){
 if(isFactoryJob(j)) return <FactoryCard job={j} busy={busy} act={act}/>;
 const resume=()=>{
  const warning=resumeWarning(j.error_code);
  if(!warning||window.confirm(warning))act('resume');
 };
 const listening=heldListeningStatus(j);
 const eta=!listening&&['queued','running'].includes(j.status)&&j.eta_seconds!=null?' · 预计 '+Math.max(1,Math.ceil(j.eta_seconds/60))+' 分钟':'';
 const atLimit=j.error_message?.startsWith('Qwen3-TTS reached its generation budget')
  ||j.error_message?.startsWith('Qwen3-TTS 在朗读完成前已达到生成上限');
 return <section id={`audio-job-${j.id}`} tabIndex={-1} className={`p0-jobcard ${j.status==='failed'?'failed':''}`} data-job-id={j.id} data-status={j.status}>
  <div className="top"><b>{j.model_display_name}</b><span className="state">{listening||jobStatus(j)}</span></div>
  <p className="note">{[plannerLabel(j.planner_version),j.preset_name??j.voice_display_name].filter(Boolean).join('　')}{eta}</p>
  {j.status==='paused'&&(j.error_code==='TTS_UNCERTAIN'||j.error_code==='MEDIA_STAGE')&&<p className="note">{j.error_message}</p>}
  {j.status==='failed'&&j.error_message&&<details className="job-error">
   <summary>{atLimit?'超出生成上限，建议缩短文本':'查看失败原因'}</summary>
   <p>{j.error_message}</p>
  </details>}
  {['running','paused'].includes(j.status)&&j.automatic?.phase!=='merging'&&j.automatic?.finishing?.remaining!==0&&<Progress value={jobProgress(j)} label={j.automatic?.finishing?'本节择优进度':'本节生成进度'}/>}
  <QualityLink job={j}/>
  <div className="btns">
   {j.status==='failed'?!qualityBlocked(j)&&<Button disabled={busy} onClick={()=>act('retry')}>重试</Button>:<>
    {!qualityBlocked(j)&&<Button disabled={busy} onClick={j.status==='paused'?resume:()=>act('pause')}>{j.status==='paused'?'继续':'暂停'}</Button>}
    <Button disabled={busy} onClick={()=>act('cancel')}>取消</Button>
   </>}
  </div>
 </section>;
}
