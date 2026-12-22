import {AudioDownload} from '../../ui/AudioDownload';
import {ConfirmDialog} from "../../ui/ConfirmDialog";
import {removalReasons} from "../../features/removalReasons";
import type {Api} from '../../features/library/data';
import {ApiError} from '../../api/client';
import {useLayoutEffect,useRef,useState} from 'react';
import type {components} from '../../api/schema';
import {validProbe} from './SttSettingsCard';
import {Button} from '../../ui/Button';

export type Failure=components['schemas']['AlignmentFailure'];
export type FailurePage=components['schemas']['AlignmentFailures'];
export type Filters={user:string;book:string;category:string};
export const emptyFilters:Filters={user:'',book:'',category:''};
const reasons:Record<Failure['category'],string>={
 speech_not_configured:'识别服务未配置或停用',speech_authentication:'识别服务认证失败',
 speech_offline:'识别节点离线',speech_timeout:'识别服务超时',speech_unreachable:'识别服务不可达或超时',media_unavailable:'媒体不可用',
 alignment_unavailable:'字幕对齐不可用',content_unusable:'识别内容不可用',
 audio_incomplete:'疑似漏读',unknown:'原因未知',
};
const count=(n:unknown):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=0;
const optional=(n:unknown)=>n===null||count(n);
const ratio=(n:number)=>Number.isFinite(n)&&n>=0&&n<=1;
const tenths=(n:number)=>count(n)&&n<=1000;

function validMeasurement(d:Failure['audio_incomplete']){
 if(d?.level!=='reject'||!count(d.units)||!count(d.unspoken_units)||!d.unspoken_units||d.unspoken_units>d.units||
  !ratio(d.unspoken_ratio)||!ratio(d.worst_chunk_ratio)||d.worst_chunk_ratio<d.unspoken_ratio||
  !tenths(d.unspoken_percent_tenths)||!tenths(d.worst_chunk_percent_tenths)||
  d.worst_chunk_percent_tenths<d.unspoken_percent_tenths)return false;
 const raw=d.unspoken_units/d.units;
 const worst=Math.round(d.worst_chunk_ratio*1e6);
 if(Math.round(raw*1e6)/1e6!==d.unspoken_ratio||worst/1e6!==d.worst_chunk_ratio||
  (raw<0.05&&worst<200000))return false;
 // Validate against raw counts. Rust rounds exact ties to even. Of the
 // binary-exact ties (.25 and .75), only .25 differs from JS toFixed.
 const pct=raw*100;
 const shown=pct%1===0.25?Math.floor(pct*10):Number(pct.toFixed(1))*10;
 // At a half-tenth the stored millionths permit either adjacent display.
 return shown===d.unspoken_percent_tenths&&Math.abs(worst-d.worst_chunk_percent_tenths*1000)<=500;
}

function diagnostic(v:Diagnostic|null,before:number):Diagnostic|null{
 if(!v||!count(v.generation)||!v.generation||v.generation>=before||!count(v.attempts)||!count(v.updated_at_ms)||!optional(v.stt_version)||v.stt_version===0)return null;
 const category=typeof v.category==='string'&&Object.hasOwn(reasons,v.category)?v.category:'unknown';
 const media=typeof v.media==='string'&&Object.hasOwn(mediaCopy,v.media)?v.media:'unknown';
 const audio_incomplete=category==='audio_incomplete'&&validMeasurement(v.audio_incomplete)?v.audio_incomplete:null;
 return {category,media,audio_incomplete,generation:v.generation,attempts:v.attempts,updated_at_ms:v.updated_at_ms,stt_version:v.stt_version};
}
function failure(item:Failure):Failure{
 if(!item||![item.owner_id,item.username,item.display_name,item.book_id,item.book_title,item.chapter_id,item.chapter_title,
  item.section_id,item.section_title,item.rendition_id,item.model_display_name,item.voice_display_name].every(v=>typeof v==='string')||
  ![item.selected,item.effective,item.trashed,item.is_current_revision].every(v=>typeof v==='boolean')||
  !count(item.generation)||!item.generation||![item.attempts,item.revision_number,item.created_at_ms,item.updated_at_ms,item.duration_ms].every(count)||
  !optional(item.stt_version))throw Error('invalid failure');
 const current=diagnostic(item,Number.MAX_SAFE_INTEGER+1);
 if(!current)throw Error('invalid diagnostic');
 return {...item,...current,previous:diagnostic(item.previous,item.generation)};
}

export function failurePage(value:unknown):FailurePage{
 const p=value as FailurePage;
 if(!p||!validProbe(p.last_test_at_ms,p.last_test_result)||!Array.isArray(p.items)||!count(p.filtered_total)||p.filtered_total>p.stats?.failed||p.items.length>p.filtered_total||
  p.items.length>100||!(p.next_cursor===null||typeof p.next_cursor==='string'&&p.next_cursor.length>0&&p.next_cursor.length<=512)||
  !optional(p.current_stt_version)||!optional(p.last_successful_test_at_ms))throw Error('invalid failure page');
 return {...p,items:p.items.map(failure)};
}

const short=(id:string)=>id.slice(0,8);
const when=(n:number|null)=>n&&n<=8640000000000000?new Date(n).toLocaleString('zh-CN',{hour12:false}):'未知';
const version=(n:number|null)=>n?'v'+n:'未知';
const percent=(n:number)=>Math.floor(n/10)+'.'+n%10+'%';

const mediaCopy={unchecked:'尚未核实，请检查存储和音频。',storage:'存储访问异常，请检查挂载和权限。',missing:'未找到此文件，请核对存储和备份。',length:'文件长度异常，请核对备份。',decode:'文件解码异常，请核对原音频。',unknown:'无法核实文件，请检查存储与解码服务。',ok:'文件长度和解码检查通过，请检查字幕文件与写入权限。'};
const tests={ok:'通过',offline:'离线',auth_failed:'认证失败',error:'测试异常',timeout:'服务超时'};
const progressCopy={queued:'已排队',running:'正在运行',suspended:'已挂起，等待识别服务恢复',ready:'逐词字幕已就绪',failed:'再次失败',superseded:'已被其他操作取代',artifacts_unavailable:'字幕文件损坏，请保留音频并批量补算'};
type Progress=components['schemas']['AlignmentProgress'];
type Diagnostic=components['schemas']['AlignmentDiagnostic'];
export const retryPath='/admin/alignment/failures/{id}/retry';
function Cause({value:v}:{value:Diagnostic}){
 const d=v.audio_incomplete;
 return <p>第 {v.generation} 代 · {reasons[v.category]??reasons.unknown} · {when(v.updated_at_ms)} · 尝试 {v.attempts} 次 · STT {version(v.stt_version)}
 {v.category==='audio_incomplete'&&d&&validMeasurement(d)&&<> · 未覆盖 {percent(d.unspoken_percent_tenths)}，最严重片段 {percent(d.worst_chunk_percent_tenths)}</>}</p>;
}
function Action({category,media}:{category:Failure['category'];media:Failure['media']}){
 if(category==='media_unavailable')return <p>{mediaCopy[media]??mediaCopy.unknown}</p>;
 if(category==='audio_incomplete'||category==='content_unusable')return <p>请人工核对识别模型与音频后再试。批量补算将跳过此项。</p>;
 return <p><a href="#recognition">检查识别配置并测试</a>，确认服务恢复后重试。</p>;
}
export function RetryRow({api,item,revoke}:{api:Api;item:Failure;revoke:()=>void}){
 const generation=item.generation+1;
 const [state,setState]=useState<Progress|null>(null),[error,setError]=useState(false);
 const revokeRef=useRef(revoke);revokeRef.current=revoke;
 useLayoutEffect(()=>{
  let live=true,timer:ReturnType<typeof setTimeout>|undefined;
  async function poll(){
   try{
    const v=await api.request(retryPath,{pathParams:{id:item.rendition_id},query:{generation:String(generation)},authorizationFeedback:'caller'}) as Progress;
    if(!live)return;
    if(v.rendition_id!==item.rendition_id||v.generation!==generation||typeof v.status!=='string'||!Object.hasOwn(progressCopy,v.status))throw Error();
    const latest=diagnostic(v.latest,generation+1);
    if(v.status==='failed'&&latest?.generation!==generation)throw Error();
    const reason=typeof v.reason==='string'&&Object.hasOwn(reasons,v.reason)?v.reason:null;
    setState({...v,reason,latest,previous:diagnostic(v.previous,latest?.generation??generation)});setError(false);
    if(!['queued','running','suspended'].includes(v.status))return;
   }catch(e){
    if(!live)return;
    if(e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session')){revokeRef.current();return;}
    setState(null);setError(true);
    if(e instanceof ApiError&&e.status===404)return;
   }
   timer=setTimeout(()=>void poll(),3000);
  }
  void poll();
  return()=>{live=false;clearTimeout(timer);};
 },[api,item,generation]);
 return <article className="alignment-operation" aria-live="polite">
  <b>{item.username} · 《{item.book_title}》 {item.section_title} · 音频 #{short(item.rendition_id)} · 第 {generation} 代</b><AdminDownload item={item}/>
  <p>{error?'暂时无法确认进度':progressCopy[state?.status??'queued']}</p>
  {state?.status==='failed'&&state.latest?.generation===generation&&<><Cause value={state.latest}/><Action category={state.latest.category} media={state.latest.media}/></>}
  {state?.status==='suspended'&&<p>{state.reason?reasons[state.reason]:reasons.unknown} · <a href="#recognition">检查配置并测试</a></p>}
  <small>上次失败</small><Cause value={state?.status==='failed'&&state.previous?.generation===item.generation?state.previous:item}/>
 </article>;
}
type RetryProps={remove:(id:string)=>void;retry:(item:Failure,reviewed:boolean)=>void;disabled:boolean};
function AdminDownload({item:f}:{item:Failure}){
 if(!/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(f.rendition_id))return null;
 return <AudioDownload id={f.rendition_id} label={f.section_title} src={`/api/v1/admin/resources/audio/${encodeURIComponent(f.rendition_id)}`}/>;
}
function FailureCard({item:f,retry,disabled,remove}:{item:Failure}&RetryProps){
 const manual=f.category==='audio_incomplete'||f.category==='content_unusable';
 const [reviewed,setReviewed]=useState(false);
 const d=f.audio_incomplete;
 return <li>
  <div>
   <b><bdi>{f.display_name}</bdi>（<bdi>{f.username}</bdi>）</b><small>书主 #{short(f.owner_id)}</small>
   <p>《<bdi>{f.book_title}</bdi>》#{short(f.book_id)} {f.trashed&&<strong>回收站</strong>}</p>
   <p><bdi>{f.chapter_title}</bdi> #{short(f.chapter_id)} / <bdi>{f.section_title}</bdi> #{short(f.section_id)}</p>
   <small>{f.is_current_revision?'当前':'历史'}修订 · 第 {f.revision_number} 版</small>
  </div>
  <div>
   <b>音频 #{short(f.rendition_id)}</b><AdminDownload item={f}/>
   <small>生成于 {when(f.created_at_ms)}</small>
   <p>模型 <bdi>{f.model_display_name}</bdi> · 音色 <bdi>{f.voice_display_name}</bdi> · {(f.duration_ms/1000).toFixed(1)} 秒</p>
   <p>{f.selected?'已选定':'未选定'} · {f.effective?'实际播放版本':'非实际播放版本'}</p>
   <small>音频完整性未核实</small>
  </div>
  <div>
   <strong>字幕生成失败 · {reasons[f.category]}</strong>
   <small>{when(f.updated_at_ms)} · 本轮尝试 {f.attempts} 次</small>
   {d&&<p>识别未覆盖 {percent(d.unspoken_percent_tenths)}，最严重片段 {percent(d.worst_chunk_percent_tenths)}。识别偏差也可能影响结果。</p>}
   <p>第 {f.generation} 代 · 领取时 STT {version(f.stt_version)}</p>
   {f.previous&&<><small>上次失败</small><Cause value={f.previous}/></>}
   <Action category={f.category} media={f.media}/>
   {manual&&<label className="alignment-review"><input type="checkbox" checked={reviewed} onChange={e=>setReviewed(e.target.checked)}/>已核对模型和音频</label>}
   <Button disabled={disabled||manual&&!reviewed} onClick={()=>retry(f,reviewed)}>{f.category==='media_unavailable'?'核验音频并重试':'单条重试'}</Button>
   <details><summary>更多</summary><Button variant="danger" onClick={()=>remove(f.rendition_id)}>删除此音频版本并通知用户</Button></details>
  </div>
 </li>;
}

type Props=RetryProps&{
 page:FailurePage|null;draft:Filters;edit:(v:Filters)=>void;apply:(v:Filters)=>void;
 index:number;previous:()=>void;next:()=>void;pending:boolean;
};
export function AlignmentFailures({page,draft,edit,apply,index,previous,next,pending,retry,disabled,remove}:Props){
 const panel=useRef<HTMLElement>(null);
 const previousIndex=useRef(index);
 useLayoutEffect(()=>{
  if(previousIndex.current!==index){
   previousIndex.current=index;
   panel.current?.focus();
  }
 },[index]);
 return <section ref={panel} tabIndex={-1} id="alignment-failures" aria-label="字幕失败明细">
  <form onSubmit={e=>{e.preventDefault();apply(draft);}}>
   <label>用户<input maxLength={200} placeholder="账号或显示名" value={draft.user} onChange={e=>edit({...draft,user:e.target.value})}/></label>
   <label>书名<input maxLength={200} value={draft.book} onChange={e=>edit({...draft,book:e.target.value})}/></label>
   <label>错误类别<select value={draft.category} onChange={e=>edit({...draft,category:e.target.value})}>
    <option value="">全部类别</option>{Object.entries(reasons).map(([k,v])=><option key={k} value={k}>{v}</option>)}
   </select></label>
   <Button type="submit" disabled={pending}>筛选</Button>
   <Button disabled={pending} onClick={()=>{edit(emptyFilters);apply(emptyFilters);}}>重置</Button>
  </form>
  {page&&<>
   <p aria-live="polite">筛选命中 {page.filtered_total} / 全站失败 {page.stats.failed}</p>
   <p className="note">当前 STT {version(page.current_stt_version)} · 当前配置最近测试 {page.last_test_result?tests[page.last_test_result]:"未知"} {when(page.last_test_at_ms)} · 当前配置最近成功测试 {when(page.last_successful_test_at_ms)}</p>
   {page.items.length?<ol>{page.items.map(f=><FailureCard key={f.rendition_id+":"+f.generation} item={f} remove={remove} retry={retry} disabled={disabled}/>)}</ol>:<p>{index?'本页已无记录，请返回上一页。':'没有符合条件的失败版本。'}</p>}
  </>}
  {(index>0||page?.next_cursor)&&<nav aria-label="失败明细分页">
   <Button disabled={pending||!index} onClick={previous}>上一页</Button>
   第 {index+1} 页
   <Button disabled={pending||!page?.next_cursor} onClick={next}>下一页</Button>
  </nav>}
 </section>;
}

type Preview=components['schemas']['RemovalPreview'];
export function RemovalDialog({id,api,finish,revoke}:{id:string;api:Api;finish:(notice?:string)=>void;revoke:()=>void}){
 const [view,setView]=useState<Preview|null>(null);
 const [reason,setReason]=useState(''),[confirm,setConfirm]=useState('');
 const [busy,setBusy]=useState(false),[uncertain,setUncertain]=useState(false);
 const attempt=useRef<{key:string;body:string}|null>(null);
 const live=useRef(false),sending=useRef(false);
 function failed(e:unknown){
  if(!live.current)return;
  if(e instanceof ApiError){
   if(e.status===401||e.status===403||e.kind==='stale-session'){revoke();return;}
   if(e.status===409||e.status===404){finish('版本状态已变化或有关联质检任务，请核对刷新后的明细。');return;}
   if(e.status===422){finish('核对未通过，请重新预览。');return;}
  }
  if(!attempt.current){finish('无法读取删除预览，请刷新后再试。');return;}
  setUncertain(true);
 }
 useLayoutEffect(()=>{
  live.current=true;
  let active=true;
  void api.request('/admin/alignment/failures/{id}/remove-preview',{pathParams:{id},authorizationFeedback:'caller'}).then(raw=>{
   if(!active)return;
   const v=raw as Preview;
   if(v.target.rendition_id!==id||!v.preview_token||!count(v.repair_count)||!(v.fallback_id===null||typeof v.fallback_id==='string'))throw Error();
   setView({...v,target:failure(v.target)});
  }).catch(e=>{if(active)failed(e);});
  return()=>{live.current=false;active=false;};
 },[api,id]);
 const ready=!!view&&Object.hasOwn(removalReasons,reason)&&confirm.length===8&&confirm===short(id);
 async function submit(){
  if(!ready||!view||sending.current)return;
  const {key,body}=attempt.current??={key:crypto.randomUUID(),body:JSON.stringify({preview_token:view.preview_token,reason,confirm_id:confirm})};
  sending.current=true;setBusy(true);
  try{
   const r=await api.request('/admin/alignment/failures/{id}/remove',{method:'POST',pathParams:{id},headers:{'Content-Type':'application/json','Idempotency-Key':key},body,authorizationFeedback:'caller'}) as components['schemas']['RemovalResult'];
   if(r.removed_id!==id||r.cleanup!=='queued')throw Error();
   if(live.current)finish('版本已移除，文件待清理。已通知书主。');
  }catch(e){failed(e);}
  finally{sending.current=false;if(live.current)setBusy(false);}
 }
 const f=view?.target;
 return <ConfirmDialog open className="alignment-removal" title="删除此音频版本并通知用户" onClose={()=>finish(uncertain?'删除结果尚未确认，请核对最新明细。':undefined)}
  busy={busy} confirmDisabled={!ready} label={uncertain?'重试确认结果':'确认删除并通知'} onConfirm={()=>void submit()} fallbackFocus={()=>document.getElementById('alignment-failures')}>
  {!f||!view?<p>正在核对版本与影响…</p>:<>
   <b>通知书主 <bdi>{f.display_name}</bdi>（<bdi>{f.username}</bdi>）#{short(f.owner_id)}</b>
   <p>《<bdi>{f.book_title}</bdi>》#{short(f.book_id)} {f.trashed&&'回收站'} · <bdi>{f.chapter_title}</bdi> #{short(f.chapter_id)} / <bdi>{f.section_title}</bdi> #{short(f.section_id)} · {f.is_current_revision?'当前':'历史'}修订第 {f.revision_number} 版</p>
   <AdminDownload item={f}/><p>音频 <strong>#{short(id)}</strong> · {f.model_display_name} · {f.voice_display_name} · {(f.duration_ms/1000).toFixed(1)} 秒 · 生成于 {when(f.created_at_ms)}</p>
   <Cause value={f}/><p>{mediaCopy[f.media]}</p>
   <p>{f.selected?'已选定':'未选定'} · {f.effective?'实际播放版本':'非实际播放版本'}。{view.fallback_id?'移除后播放版本 #'+short(view.fallback_id):'此节将暂无可播放音频'}。</p>
   <p>永久移除此版本、字幕和播放记录，保留正文和其他版本。{view.repair_count>0&&`保留 ${view.repair_count} 个修复副本，不会自动选用。`}请先核实音频问题。</p>
   <label>通知原因<select required value={reason} disabled={busy||uncertain} onChange={e=>setReason(e.target.value)}>
    <option value="">请选择已核实的原因</option>{Object.entries(removalReasons).map(([k,v])=><option key={k} value={k}>{v}</option>)}
   </select></label>
   <label>输入八位音频短 ID 核对<input required autoComplete="off" value={confirm} disabled={busy||uncertain} onChange={e=>setConfirm(e.target.value)}/></label>
   {uncertain&&<p role="alert">未收到确定结果。重试将沿用本次请求，不会重复通知。</p>}
  </>}
 </ConfirmDialog>;
}
