import {AudioDownload} from '../../ui/AudioDownload';
import {FactoryQualityLink,QualityLink} from '../../features/tts/QualityReport';
import {qualityBlocked} from '../../features/tts/quality';
import {usePlayer,usePlayerState} from "../../features/player/PlayerProvider";
import {Button} from '../../ui/Button';
import {QueueLinks} from './QueueLinks';
import {Icon} from '../../ui/Icon';
import {Progress} from '../../ui/Progress';
import {ReorderHandle} from '../../ui/ReorderHandle';
import type {ReturnTypeOfReorder} from '../../features/reorder/types';
import {jobPresentation,jobProgress,type Job} from '../../features/queue/data';
import {factoryFullRetryAllowed,factoryRetryDecision,formatDeadline,isFactoryJob} from '../../features/tts/factory';
import './JobRow.css';
export function JobRow({job:j,batch,batchTag,health,reorder,busy,act,dropAfter=false,filtered=false,dropGroup='queue'}:{job:Job;batch?:{ordinal:number;total:number};batchTag?:string;health?:string;reorder:ReturnTypeOfReorder;busy:boolean;act:(job:Job,action:'pause'|'resume'|'cancel'|'retry'|'retry_full')=>void;dropAfter?:boolean;filtered?:boolean;dropGroup?:string}){
 const player=usePlayer(),playerState=usePlayerState();
 const {queued,progress,completed,title,right,sub}=jobPresentation(j,health);
 const factory=isFactoryJob(j);
 const review=j.status==='paused'&&qualityBlocked(j);
 const retry=factory?factoryRetryDecision(j):null;
 const qualityTarget=factory&&j.status==='completed'&&j.result_rendition_id&&j.section_id?{
  renditionId:j.result_rendition_id,sectionId:j.section_id,title:j.section_title??j.voice_display_name,
  revisionNumber:j.revision_number??undefined,verdict:j.quality_verdict??null,warningCount:j.warning_count??null,
 }:undefined;
 return <li className={`p0-job ${reorder.active===j.id?'picked':queued&&dropAfter?'drop-after':''}`} data-job-id={j.id} data-batch-id={j.batch_id??undefined} data-status={j.status} data-drop-group={queued&&!filtered?dropGroup:undefined} data-drop-id={queued&&!filtered?j.id:undefined}>
 {queued&&!j.batch_id?<ReorderHandle id={j.id} title={j.section_title??'试听'} reorder={reorder} disabled={busy||filtered}/>:<span className="slot" aria-hidden="true">{j.status==='paused'?<Icon name="pause"/>:j.status==='running'?<Icon name="wave"/>:(j.section_position??0)+1}</span>}
 <span className="what"><div><QueueLinks job={j}/>{batchTag&&<span className="queue-batch-tag" data-batch-id={j.batch_id??undefined}>{batchTag}</span>}{batch&&<small>批量 {batch.ordinal} / {batch.total}</small>}</div></span>
 <span className="status"><span className="line"><span className={`s ${j.status==='paused'?'paused':completed?'done':['生成失败','来源离线','来源密钥无效'].includes(title)?'warn':''}`}>{(completed||j.status==='failed')&&<Icon name={completed?'check':'warning'}/>} {title}</span><span className="muted">{right}</span></span>{progress&&<Progress value={jobProgress(j)} label={j.section_title+(j.automatic?.finishing?' 择优进度':' 生成进度')}/>} {sub&&<small title={completed?'音频时长为成品播放长度；生成耗时按首次开始到完成计算，包含暂停和重试等待':undefined}>{sub}</small>}{!review&&(factory?(qualityTarget&&<FactoryQualityLink target={qualityTarget}/>):<QualityLink job={j}/>)}</span>
 <span className="voice" title={[j.model_display_name,j.preset_name??j.voice_display_name,j.provider_label].filter(Boolean).join(' · ')}>
  <span>{j.model_display_name||j.provider_label}</span>
  <small>{j.preset_name??j.voice_display_name}{j.model_display_name&&' · '+j.provider_label}</small>
 </span>
 <span className="ops">{review&&<QualityLink job={j}/>}{j.status==="completed"&&j.result_rendition_id&&<AudioDownload id={j.result_rendition_id} label={j.section_title??"朗读"}/>}{completed&&j.book_id&&j.section_id&&j.result_rendition_id&&<Button variant="icon" className="queue-play-hit" disabled={playerState.phase==='loading'} title={playerState.phase==='loading'?'正在读取音频':undefined} aria-label={`播放 ${j.section_title}`} onClick={()=>void player.start(j.book_id!,j.section_id!,j.result_rendition_id??undefined)}><span className="queue-play-circle"><Icon name="play"/></span></Button>}
 {factory?<>
  {['queued','running','retry_wait'].includes(j.status)&&j.control!=='cancel'&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`暂停 ${j.section_title}`} onClick={()=>act(j,'pause')}>暂停</Button>}
  {j.status==='paused'&&j.control!=='cancel'&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`继续 ${j.section_title}`} onClick={()=>act(j,'resume')}>继续</Button>}
  {['running','queued','retry_wait','paused'].includes(j.status)&&j.control!=='cancel'&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`取消 ${j.section_title}`} onClick={()=>act(j,'cancel')}>取消</Button>}
  {j.status==='failed'&&retry?.allowed&&<Button className="p0-small" disabled={busy} title={`按第 ${j.attempt_no??1} 轮重试${typeof j.reuse_until_ms==='number'?`，可在 ${formatDeadline(j.reuse_until_ms)} 前复用合格片段`:''}`} aria-label={`重试 ${j.section_title}`} onClick={()=>act(j,'retry')}>重试</Button>}
  {j.status==='failed'&&factoryFullRetryAllowed(j)&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':'不复用旧结果，创建新的 Factory 任务从头生成'} aria-label={`完全重试 ${j.section_title}`} onClick={()=>act(j,'retry_full')}>完全重试</Button>}
  {j.status==='failed'&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':'取消任务并清理来源副本'} aria-label={`清理 ${j.section_title}`} onClick={()=>act(j,'cancel')}>清理</Button>}
 </>:<>
  {(queued||j.status==='running')&&j.control!=='cancel'&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`暂停 ${j.section_title}`} onClick={()=>act(j,'pause')}>暂停</Button>}{j.status==='paused'&&!qualityBlocked(j)&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`继续 ${j.section_title}`} onClick={()=>act(j,'resume')}>继续</Button>}{['running','queued','retry_wait','paused'].includes(j.status)&&j.control!=='cancel'&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`取消 ${j.section_title}`} onClick={()=>act(j,'cancel')}>取消</Button>}{['failed','canceled'].includes(j.status)&&!qualityBlocked(j)&&<Button className="p0-small" disabled={busy} title={busy?'正在处理，请稍候':undefined} aria-label={`重试 ${j.section_title}`} onClick={()=>act(j,'retry')}>重试</Button>}
 </>}</span></li>;
}
