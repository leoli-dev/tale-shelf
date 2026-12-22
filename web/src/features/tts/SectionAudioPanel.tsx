import {useQualityPolicy} from './QualityConsent';
import type {MouseEventHandler} from "react";
import {memo,useCallback,useId,useLayoutEffect,useState} from "react";
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {Icon} from '../../ui/Icon';
import {useAlignment} from './useAlignment';
import {RenditionItem,renditionIssues} from './RenditionItem';
import {QualityHost} from './QualityReport';
import {isFactoryRendition} from './factory';
import type {Job} from '../queue/data';
import {ReviewItem} from './ReviewItem';
import {JobCard} from './JobCard';
import type {SectionAudio,Rendition,QuickDefault} from './audio-data';
import type {Api} from '../library/data';
import './SectionAudioPanel.css';

// Cards move between different lists. Keep polling, POST ownership and the
// authoritative reread in one stable sibling per rendition for this section.
type Alignment=ReturnType<typeof useAlignment>;
const AlignmentOwner=memo(function AlignmentOwner({api,id,publish}:{api?:Api;id:string;publish:(id:string,state?:Alignment)=>void}){
 const alignment=useAlignment(api,id);
 useLayoutEffect(()=>{publish(id,alignment);},[id,alignment,publish]);
 useLayoutEffect(()=>()=>publish(id),[id,publish]);
 return null;
});

export function SectionAudioPanel({api,value,error,notice,busy,playing,defaults,quickPending=false,number,generate,quick,refresh,play,select,remove,act,onLocateWarning}:{api?:Api;value:SectionAudio|null;error:string;notice:string;busy:boolean;playing:string|null;defaults:QuickDefault;quickPending?:boolean;number:number;generate:MouseEventHandler<HTMLButtonElement>;quick:()=>void;refresh:()=>void;play:(r:Rendition)=>void;select:(id:string|null)=>void;remove:(r:Rendition)=>void;act:(job:Job,action:'pause'|'resume'|'cancel'|'retry'|'retry_full')=>void;onLocateWarning?:()=>void}){
 const {policy}=useQualityPolicy(value?.items.some(r=>!isFactoryRendition(r))?api:undefined);
 const [alignments,setAlignments]=useState(()=>new Map<string,Alignment>());
 const publish=useCallback((id:string,state?:Alignment)=>{
  setAlignments(previous=>{
   const next=new Map(previous);
   if(state)next.set(id,state);else next.delete(id);
   return next;
  });
 },[]);
 const [expanded,setExpanded]=useState<{scope:string;open:boolean}|null>(null);
 const listId=useId();
 const currentAll=value?.items.filter(r=>r.is_current_revision)??[];
 const reviews=value?.active_jobs.filter(j=>api&&j.status==='paused'&&j.quality?.state==='review'&&
  j.quality.current_revision&&!j.quality.batch_hold&&!j.quality.needs_reauthorization&&!j.quality.exhausted&&
  !value.items.some(r=>r.check_job_id===j.id||r.quality_job_id===j.id))??[];
 const hasCurrent=currentAll.length>0||reviews.length>0;
 const selected=value?.items.find(r=>r.id===value.selected_rendition_id)??null;
 const others=value?value.items.filter(r=>r.id!==selected?.id):[],current=others.filter(r=>r.is_current_revision),old=others.filter(r=>!r.is_current_revision),numbers=[...new Set(old.map(r=>r.revision_number))];
 const anomalyCount=others.filter(r=>{
  const alignment=alignments.get(r.id);
  return alignment&&renditionIssues(r,alignment).hasAnomaly;
 }).length;
 const factoryWarningCount=others.reduce((n,r)=>n+Math.max(0,r.warning_count??0),0);
 const selectedId=value?.selected_rendition_id??null,scope=`${value?.section_id??''}|${String(selectedId)}`;
 const open=expanded?.scope===scope?expanded.open:!selected;
 const checks=new Map(value?.active_jobs.filter(j=>api&&j.quality&&j.status!=='failed'&&value.items.some(r=>r.check_job_id===j.id)).map(j=>[j.id,j]));
 const jobs=value?.active_jobs.filter(j=>!reviews.includes(j)&&!checks.has(j.id))??[];
 const hiddenChecks=others.filter(r=>r.check_job_id&&checks.has(r.check_job_id)).length;
 const items=(rows:Rendition[])=><ul className="p0-versions">
  {rows.map(r=>{
  const alignment=alignments.get(r.id);
  return alignment&&<RenditionItem canCheck={!!policy?.recipient} alignment={alignment} api={api} refresh={refresh} active={r.check_job_id?checks.get(r.check_job_id):undefined} act={(id,action)=>{const job=value?.active_jobs.find(j=>j.id===id);if(job)act(job,action);}} key={r.id} item={r} sectionId={value?.section_id} selected={r.id===value?.selected_rendition_id} playing={r.id===playing} busy={busy} play={()=>play(r)} select={()=>select(value?.selected_rendition_id===r.id?null:r.id)} remove={()=>remove(r)}/>;
 })}</ul>;
 const groups=(<>
  {current.length>0&&<section>{(!selected?.is_current_revision||old.length>0)&&<h3>当前正文（第 {number} 版）</h3>}{items(current)}</section>}
  {numbers.map(n=><section key={n}><h3>旧版本音频（第 {n} 版正文）</h3>{items(old.filter(r=>r.revision_number===n))}<p className="note">正文已修改，这段音频可能与当前内容不一致。</p></section>)}
 </>);
 const otherCount=others.length;
 const foldable=selected?otherCount>0:otherCount>1;
 const toggle=(<Button className="section-audio-toggle" aria-expanded={open} aria-controls={listId} onClick={()=>setExpanded({scope,open:!open})}><span>{selected?'其他版本':'音频版本'}（{otherCount}）</span>{!open&&hiddenChecks>0&&<span className="check-count">{hiddenChecks} 项质检</span>}{anomalyCount>0&&<span className="section-audio-issue-count">含 {anomalyCount} 个异常</span>}{factoryWarningCount>0&&<span className="section-audio-issue-count">含 {factoryWarningCount} 处质检警告</span>}<Icon name="chevron"/></Button>);
 return <QualityHost key={value?.section_id} api={api} refresh={refresh} onLocateWarning={onLocateWarning}><div className="section-audio-content">{error&&<Banner kind="warn">{error}<Button disabled={busy} onClick={refresh}>重新读取</Button></Banner>}{notice&&<p role="status">{notice}</p>}{!value&&!error?<p role="status">正在读取音频…</p>:value&&<>
  {value.items.map(r=><AlignmentOwner key={r.id} id={r.id} api={api} publish={publish}/>)}
  {selected&&<section className="section-audio-selected"><h3>{selected.is_current_revision?`当前正文（第 ${number} 版）`:`旧版本音频（第 ${selected.revision_number} 版正文）`}</h3>{items([selected])}{!selected.is_current_revision&&<p className="note">正文已修改，这段音频可能与当前内容不一致。</p>}</section>}
  {!hasCurrent&&<section><h3>当前正文（第 {number} 版）</h3><p className="note">这一节还没有音频</p></section>}
  {otherCount>0&&(foldable?<section className="section-audio-others">{toggle}<div id={listId} className="section-audio-others-body" hidden={!open}>{groups}</div></section>:<section className="section-audio-others-plain">{groups}</section>)}
  {api&&reviews.length>0&&<section className="section-reviews"><h3>待试听确认</h3><ul className="p0-versions">
   {reviews.map(j=><ReviewItem key={j.id+':'+j.updated_at_ms} api={api} job={j} busy={busy} cancel={()=>act(j,'cancel')}/>)}
  </ul></section>}
  {jobs.length>0&&<section className="section-jobs"><h3>生成任务</h3>
   {jobs.map(j=><JobCard key={j.id} job={j} busy={busy} act={action=>act(j,action)}/>)}
  </section>}
  {quickPending?<Button variant="primary" disabled={busy} onClick={quick}>重试确认入队</Button>:!hasCurrent&&defaults&&<Button variant="primary" disabled={busy} onClick={quick}>用本书默认声音生成（{defaults.defaults.reference_voice_name??defaults.defaults.preset?.name??'本书默认'}）</Button>}
  <Button disabled={busy||quickPending} title={quickPending?'请先确认上次入队结果':undefined} onClick={generate}>{value.items.length||reviews.length?'生成另一版':'生成本节'}</Button>
 </>}</div></QualityHost>;
}
