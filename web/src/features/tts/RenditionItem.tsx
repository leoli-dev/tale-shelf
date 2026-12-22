import {AudioDownload} from '../../ui/AudioDownload';
import {qualityBlocked} from './quality';
import {AcousticCheck} from './AcousticCheck';
import {useCallback,useEffect,useId,useLayoutEffect,useRef,useState} from 'react';
import type {Job} from '../queue/data';
import {CheckRecording} from './CheckRecording';
import {FactoryQualityLink,QualityLink,useQualityHostOpen} from './QualityReport';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {Tag} from '../../ui/Tag';
import {ActionMenu} from '../../ui/ActionMenu';
import {plannerLabel,speedSummary,renditionDuration,generatedDate,selectionItems} from './audio-presentation';
import type {Rendition} from './audio-data';
import type {Api} from '../library/data';
import {factorySummaryText,isFactoryRendition} from './factory';
import type {FactoryQualityTarget} from './FactoryQuality';
import {type useAlignment,alignmentCopy,alignmentFailureReason,audioIncompleteCopy} from './useAlignment';
import './RenditionItem.css';

function CopyDetail({copy,notice}:{copy:string;notice?:string}){
 const [title,...body]=copy.split('；');
 return <><b>{title}</b>{body.length>0&&<p>{body.join('；')}</p>}{notice&&<p>{notice}</p>}</>;
}

type Alignment=ReturnType<typeof useAlignment>;
export function renditionIssues(r:Rendition,alignment:Alignment){
 const failed=alignment.value?.status==='failed';
 const captionIssue=alignment.missing||alignment.error||alignment.submissionFailed||failed;
 const incompleteCopy=audioIncompleteCopy(alignment.value?.audio_incomplete,failed);
 const check=r.media_check?.state;
 const checkCopy=check==='missing'?'已确认这版音频有漏读。':check==='repeat'?'已确认这版音频有复读。':undefined;
 const audioIssue=!!incompleteCopy||!!checkCopy;
 return {captionIssue,incompleteCopy,checkCopy,audioIssue,hasAnomaly:captionIssue||audioIssue};
}

export function RenditionItem({act,canCheck,alignment,api,refresh,active,sectionId,item:r,selected,playing,busy,play,select,remove}:{act:(id:string,action:'pause'|'resume'|'cancel')=>void;canCheck:boolean;alignment:Alignment;api?:Api;active?:Job;refresh?:()=>void;sectionId?:string;item:Rendition;selected:boolean;playing:boolean;busy:boolean;play:()=>void;select:()=>void;remove:()=>void}){
 const [dialog,setDialog]=useState<'local'|'external'>();
 const closeDialog=()=>setDialog(undefined);
 const factory=isFactoryRendition(r);
 const openQuality=useQualityHostOpen();
 const factoryTarget= factory&&api&&sectionId ? {
  renditionId:r.id, sectionId, title:`${r.preset_name??r.voice_display_name} · 第 ${r.revision_number} 版`,
  revisionId:r.revision_id, revisionNumber:r.revision_number, isCurrentRevision:r.is_current_revision,
  verdict:r.quality_verdict??null, warningCount:r.warning_count??null,
 } satisfies FactoryQualityTarget : undefined;
 const factoryWarnings=(r.quality_verdict==='passed_with_warnings'||(r.warning_count??0)>0);
 const local=!factory&&!!api&&r.duration_ms<=600000;
 const external=!factory&&!!api&&!!refresh&&!active&&(canCheck||!!r.media_check);
 const detailId=useId(),progressId=useId(),tipId=useId(),rowRef=useRef<HTMLLIElement>(null),menuRef=useRef<HTMLButtonElement>(null),playRef=useRef<HTMLButtonElement>(null),retryRef=useRef<HTMLButtonElement|null>(null),retryFocused=useRef(false),restoreRetry=useRef<HTMLButtonElement|null>(null),statusRef=useRef<HTMLSpanElement>(null);
 const [tipOpen,setTipOpen]=useState(false),tipPinned=useRef(false);
 function anchorFocus(){const target=[menuRef.current,playRef.current].find(node=>node?.isConnected&&!node.disabled&&node.getClientRects().length>0);target?.focus({preventScroll:true});}
 const setRetryRef=useCallback((node:HTMLButtonElement|null)=>{if(!node&&retryFocused.current)restoreRetry.current=retryRef.current;retryRef.current=node;},[]);
 const closeTip=useCallback(()=>{tipPinned.current=false;setTipOpen(false);},[]);
 useEffect(()=>{
  if(!tipOpen||typeof document==='undefined')return;
  const pointerDown=(event:Event)=>{if(statusRef.current&&event.target instanceof Node&&!statusRef.current.contains(event.target))closeTip();};
  const keyDown=(event:KeyboardEvent)=>{if(event.key==='Escape')closeTip();};
  document.addEventListener('pointerdown',pointerDown);
  document.addEventListener('keydown',keyDown);
  return()=>{document.removeEventListener('pointerdown',pointerDown);document.removeEventListener('keydown',keyDown);};
 },[tipOpen,closeTip]);
 useLayoutEffect(()=>{
  const retry=restoreRetry.current;restoreRetry.current=null;
  if(!retry||!rowRef.current?.isConnected)return;
  retryFocused.current=false;
  // Child trigger refs can be temporarily null during detach. Resolve the
  // preferred control after commit, without overriding an intentional move.
  if(document.activeElement===document.body||document.activeElement===retry)anchorFocus();
 });
 const state=alignment.value?.status,granularity=alignment.value?.granularity;
 const copy=alignmentCopy(state,alignment.submitting,alignment.error,alignment.submissionFailed,alignment.missing,alignment.completed,alignment.value?.audio_incomplete,alignment.value?.failure_reason,granularity);
 const locked=alignment.pending||!alignment.error&&(!state||state==='queued'||state==='running');
 const label=r.preset_name??r.voice_display_name;
 const summary=speedSummary(r.options),items=selectionItems(selected),playLabel=r.is_current_revision?`${playing?'暂停':'播放'} ${label} 版本`:`${playing?'暂停':'播放'}旧版本 ${label}`;
 const identity=[r.model_display_name,plannerLabel(r.planner_version),renditionDuration(r.duration_ms),generatedDate(r.created_at_ms)].filter(Boolean).join('，');
 const menuLabel=(r.is_current_revision?'':'旧版本 ')+label+' 版本的操作，'+identity;
 const report=!factory&&r.quality_job_id&&r.quality_job_id!==active?.id?<QualityLink id={r.quality_job_id} title={label+' · 第 '+r.revision_number+' 版 · '+r.id.slice(0,8)}/>:null;
 const review=external&&r.media_check?.state==='review';
 const ready=!!api&&!alignment.missing&&!alignment.error&&!alignment.submissionFailed&&!alignment.submitting&&!alignment.pending&&state==='done'&&granularity==='word';
 const readyCopy=ready?alignmentCopy(state,alignment.submitting,alignment.error,alignment.submissionFailed,alignment.missing,alignment.completed,undefined,alignment.value?.failure_reason,granularity).copy:'';
 const {captionIssue,incompleteCopy,checkCopy,audioIssue,hasAnomaly}=renditionIssues(r,alignment);
 const notice=state==='failed'?alignmentFailureReason(alignment.value?.failure_reason):undefined;
 const showProgress=!!api&&!ready&&!captionIssue&&(alignment.submitting||alignment.pending||state==='queued'||state==='running'||(state==='done'&&granularity==='chunk'));
 const description=[hasAnomaly&&detailId,showProgress&&progressId].filter(Boolean).join(' ')||undefined;
 const warningLabel=captionIssue&&audioIssue?'字幕和音频异常':captionIssue?'字幕异常':'音频异常';
 const showRetry=!!api&&!alignment.missing&&!alignment.pending&&state!=='queued'&&state!=='running'&&(state==='failed'||alignment.error||alignment.submissionFailed);
 return <li ref={rowRef} id={active?`audio-job-${active.id}`:undefined} tabIndex={active?-1:undefined} className="rendition-entry" data-rendition-id={r.id}>
  <div className={`p0-version ${playing?'playing':''}`} role="group" aria-label={`${label} 版本，${identity}`} aria-describedby={description}>
   <Button ref={playRef} className="rendition-hit" variant="icon" aria-label={playLabel} aria-description={identity} disabled={alignment.missing} onClick={play}><span className={`p0-roundplay ${playing?'on':''}`}><Icon name={playing?'pause':'play'}/></span></Button>
   <span className="grow">
    <span className="version-title"><b>{r.model_display_name}</b><small title="音频时长">{renditionDuration(r.duration_ms)}</small></span>
    <small>{[plannerLabel(r.planner_version),label,summary].filter(Boolean).join('　')}</small>
    <small className="rendition-date">{generatedDate(r.created_at_ms)}</small>
   </span>
   <div className="version-tools">
   {!alignment.missing&&<ActionMenu triggerRef={menuRef} label={menuLabel} disabled={busy} disabledReason="正在处理，请稍候">
    <Button onClick={select}>{items[0]}</Button>
    {factory&&factoryTarget&&<FactoryQualityLink target={factoryTarget} role="menuitem" label={factoryWarnings?`质检警告 ${r.warning_count??0} 处`:'查看质检报告'}/>}
    {!factory&&api&&<Button aria-describedby={description} disabled={locked} title={locked?copy.copy:undefined} onClick={alignment.error?alignment.read:alignment.submit}>{copy.label}</Button>}
    {!factory&&local&&<Button onClick={()=>setDialog('local')}>检查尖音和音色变化</Button>}
    {!factory&&report}
    {!factory&&external&&<Button onClick={()=>setDialog('external')}>{report&&canCheck?'复查漏读和复读':r.media_check?'查看朗读检查记录':'检查漏读和复读'}</Button>}
    {!factory&&active&&!qualityBlocked(active)&&<Button onClick={()=>act(active.id,active.status==='paused'?'resume':'pause')}>{active.status==='paused'?'继续质检':'暂停质检'}</Button>}
    {!factory&&active&&<Button onClick={()=>act(active.id,'cancel')}>取消质检</Button>}
    <Button onClick={remove}>{items[1]}</Button>
   </ActionMenu>}
     {(ready||hasAnomaly)&&<span ref={statusRef} className="rendition-statuses">
      {ready&&<button type="button" className="rendition-status-icon is-ready" aria-label="逐词字幕已就绪" aria-describedby={tipOpen?tipId:undefined} onMouseEnter={()=>setTipOpen(true)} onMouseLeave={()=>{if(!tipPinned.current)setTipOpen(false);}} onFocus={()=>setTipOpen(true)} onBlur={()=>{tipPinned.current=false;setTipOpen(false);}} onClick={()=>{tipPinned.current=!tipPinned.current;setTipOpen(tipPinned.current);}}><Icon name="captionsCheck"/></button>}
      {hasAnomaly&&<span className="rendition-status-icon is-warning" role="img" aria-label={warningLabel}><Icon name="warning"/></span>}
     </span>}
   </div>
  </div>
  {factoryTarget&&<div className="factory-quality-card">
   {openQuality?<button type="button" className={`factory-quality-open ${factoryWarnings?'is-warning':''}`}
    aria-label={`${factoryTarget.title} · ${factoryWarnings?`可播放，有警告 ${r.warning_count??0} 处`:'可播放，质检通过'} · 查看质检与警告`}
    onClick={()=>openQuality({id:factoryTarget.renditionId,title:factoryTarget.title,factory:factoryTarget})}>
    <Icon name={factoryWarnings?'warning':'check'}/>{factoryWarnings?`可播放 · 有警告（${r.warning_count??0} 处）`:'可播放 · 质检通过'}
   </button>:<span className={`factory-quality-open ${factoryWarnings?'is-warning':''}`}><Icon name={factoryWarnings?'warning':'check'}/>{factoryWarnings?`可播放 · 有警告（${r.warning_count??0} 处）`:'可播放 · 质检通过'}</span>}
   {r.quality_summary&&<p className="factory-quality-stats">{factorySummaryText(r.quality_summary)}</p>}
  </div>}
  {api&&ready&&tipOpen&&<p id={tipId} role="tooltip" className="rendition-ready-tip">{readyCopy}</p>}
  {api&&!alignment.missing&&dialog==='local'&&<AcousticCheck key={r.id+r.revision_id} api={api} item={r} close={closeDialog}/>}
  {api&&refresh&&!alignment.missing&&dialog==='external'&&<CheckRecording canCheck={canCheck} key={r.id+r.revision_id} api={api} item={r} refresh={refresh} close={closeDialog}/>}
  <div className="rendition-meta">
    {!alignment.missing&&<AudioDownload id={r.id} label={label+"-v"+r.revision_number} text/>}
    {selected&&<Tag>已选定</Tag>}
    {r.repair_of&&<Tag>局部修复版</Tag>}
    {r.narration_job_id&&<QualityLink id={r.narration_job_id} narration title={label+' · 第 '+r.revision_number+' 版 · '+r.id.slice(0,8)}/>}
    {review&&<Button className="check-review" onClick={()=>setDialog('external')}>查看疑点 ›</Button>}
    {active&&<QualityLink title={label+' · 第 '+r.revision_number+' 版 · '+r.id.slice(0,8)} job={active}/>}
  </div>
  {alignment.missing&&report}
  {hasAnomaly&&<div id={detailId} className="rendition-diagnostic" role="status" aria-live="polite">
   {captionIssue&&<div className="rendition-diagnostic-copy"><CopyDetail copy={copy.copy} notice={notice}/></div>}
   {checkCopy&&<div className="rendition-diagnostic-copy"><CopyDetail copy={checkCopy}/></div>}
   {incompleteCopy&&(!captionIssue||incompleteCopy!==copy.copy)&&<div className="rendition-diagnostic-copy"><CopyDetail copy={incompleteCopy}/></div>}
   {showRetry&&<Button ref={setRetryRef} onFocus={()=>{retryFocused.current=true;}} onBlur={()=>{retryFocused.current=false;}} className="rendition-retry" disabled={alignment.pending||busy} onClick={()=>{if(retryRef.current===document.activeElement)anchorFocus();if(alignment.error)alignment.read();else alignment.submit();}}>{alignment.error?'重新读取':'重试生成字幕'}</Button>}
  </div>}
  {api&&showProgress&&<p id={progressId} className="rendition-progress" role="status" aria-live="polite">{copy.copy}</p>}
 </li>;
}
