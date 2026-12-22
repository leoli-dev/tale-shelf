import {openingPoint} from "./generationGesture";
import {demoIdentity} from './demo-identity';
import {versionHeader,type Selection} from './VoiceSource';
import {uncertainWrite} from './preset-selection';
import {sectionPlayLabel} from '../player/entry-copy';
import {usePlayer,usePlayerState} from "../player/PlayerProvider";
import {useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {Banner} from '../../ui/Banner';
import {selectionStatus} from './audio-presentation';
import {GenerateSheet} from './GenerateSheet';
import {jobControlRequest} from './factory';
import type {Job} from '../queue/data';
import {SectionAudioPanel} from './SectionAudioPanel';
import {audioView,sameAudioSnapshot,defaultsView,validQuickDefault,type SectionAudio,type Rendition,type QuickDefault} from './audio-data';
import {json,message,type Api} from '../library/data';
import {focusIntent} from '../reading/focus-intent';

export function useSectionAudio(api:Api,id:string,bookId:string,title:string,revision:string|undefined,number:number,sideAudioVisible=true,onReveal?:()=>void,charCount?:number,revisionText?:string){
 const [audioState,setAudioState]=useState<{scope:object|null;value:SectionAudio|null}>({scope:null,value:null}),[readError,setReadError]=useState(''),[operationErrors,setOperationErrors]=useState<Record<string,string>>({}),[notice,setNotice]=useState(''),[busy,setBusy]=useState(false),[panel,setPanel]=useState(true),[mobilePanel,setMobilePanel]=useState(false),[narrow,setNarrow]=useState(()=>matchMedia('(max-width:1023px)').matches),[generate,setGenerate]=useState<{opening?:ReturnType<typeof openingPoint>}|null>(null),[removal,setRemoval]=useState<Rendition|null>(null),[catalogState,setCatalogState]=useState<{scope:object|null;value:QuickDefault;ready:boolean}>({scope:null,value:null,ready:false}),[catalogRetry,setCatalogRetry]=useState(0),[feedbackScope,setFeedbackScope]=useState<object|null>(null);
 const [quickRecovery,setQuickRecovery]=useState<object|null>(null);
 const scope=useMemo(()=>({}),[api,id,revision]),currentScope=useRef(scope);currentScope.current=scope;
 const quickUnconfirmed=quickRecovery===scope;
 const value=audioState.scope===scope?audioState.value:null,defaults=catalogState.scope===scope?catalogState.value:null,defaultsPending=catalogState.scope!==scope||!catalogState.ready;
 function setValue(value:SectionAudio|null){setAudioState(previous=>previous.scope===scope&&sameAudioSnapshot(previous.value,value)?previous:{scope,value});}
 function setDefaults(value:QuickDefault,ready=true){setCatalogState({scope,value,ready});}
 const player=usePlayer(),playerState=usePlayerState(),playbackBusy=playerState.phase==="loading"&&player.startingBook===bookId,playing=playerState.phase==="playing"?playerState.rendition?.id??null:null;
 const alive=useRef(true),request=useRef(0),writing=useRef<object|null>(null),quickKey=useRef({body:'',key:''}),quickAttempt=useRef<{payload:Selection;key:string;version:number}|null>(null),quickRequest=useRef<AbortController|null>(null);
 const current=()=>alive.current&&currentScope.current===scope;
 const operationError=(kind:string,error:string)=>{if(current())setOperationErrors(old=>({...old,[kind]:error}));};
 const recovered=(kind:string)=>{if(current())setOperationErrors(old=>{const next={...old};delete next[kind];return next;});};
 useEffect(()=>{const media=matchMedia('(max-width:1023px)'),change=()=>setNarrow(media.matches);media.addEventListener('change',change);return()=>media.removeEventListener('change',change);},[]);

 // The desktop panel belongs to the reader. Dialogs and their actions belong
 // to a single document and must never follow it to the next section.
 useLayoutEffect(()=>{
  setMobilePanel(false);
  setGenerate(null);
  setRemoval(null);
 },[api,bookId,id]);

 // Reads and writes share one ordering. A pending write suspends polling;
 // starting and confirming it both invalidate older read snapshots.
 async function refresh(){
  if(!current()||writing.current===scope)return;
  const token=++request.current;
  try{const v=audioView(await api.request('/sections/{id}/audio',{pathParams:{id}}));
   if(current()&&token===request.current){setValue(v);setReadError('');const selected=player.state.rendition;if(player.state.queue[player.state.index]?.id===id&&selected&&!v.items.some(r=>r.id===selected.id))player.forgetRendition(selected.id);}
  }catch(e){if(current()&&token===request.current)setReadError(message(e));}
 }
 function startWrite(){writing.current=scope;request.current++;setBusy(true);setNotice('');}
 function endWrite(){if(writing.current===scope)writing.current=null;}
 useEffect(()=>{
  alive.current=true;setFeedbackScope(scope);request.current++;writing.current=null;quickKey.current={body:'',key:''};quickAttempt.current=null;setQuickRecovery(null);quickRequest.current=null;setValue(null);setReadError('');setOperationErrors({});setNotice('');setBusy(false);
  if(!revision)return;
  void refresh();const timer=setInterval(()=>void refresh(),3000);
  return()=>{alive.current=false;quickRequest.current?.abort();request.current++;endWrite();clearInterval(timer);};
 },[scope]);
 useEffect(()=>{
  if(!revision)return;
  const abort=new AbortController();setDefaults(null,false);
  void api.request('/books/{id}/tts-defaults',{pathParams:{id:bookId},signal:abort.signal}).then(defaultsView)
   .then(async d=>{const v=await validQuickDefault(api,d);if(!abort.signal.aborted&&current()){setDefaults(v);recovered('defaults');}})
   .catch(e=>{if(!abort.signal.aborted&&current()){setDefaults(null);operationError('defaults',message(e));}});
  return()=>abort.abort();
 },[api,bookId,catalogRetry,scope]);
 async function action(kind:string,run:()=>Promise<unknown>){
  if(busy||writing.current===scope||!current())return;startWrite();
  try{await run();if(current()){recovered(kind);endWrite();await refresh();}}
  catch(e){operationError(kind,kind.endsWith(':retry')&&e instanceof ApiError&&e.status===422?'本次不能重试：可复用的旧任务已过期或不可用，请重新发起生成或清理任务。':kind.endsWith(':retry_full')&&e instanceof ApiError&&e.status===422?'本次不能完全重试：原任务配置、授权或原参考音已不可用，请重新发起生成。':message(e));}
  finally{endWrite();if(current())setBusy(false);}
 }
 async function play(r:Rendition){if(!current())return;if(player.state.rendition?.id===r.id)player.toggle();else await player.start(bookId,id,r.id);}
 async function queued(job:string,exists=false,intent=focusIntent(document.activeElement as HTMLElement|null,false)){
  try{
  if(!current())return;request.current++;endWrite();quickKey.current={body:'',key:''};quickAttempt.current=null;setQuickRecovery(null);recovered('generation');setGenerate(null);setCatalogRetry(n=>n+1);setNotice(exists?'已在队列中':'已加入生成队列');await refresh();
  if(!current()||!intent.eligible())return;if(narrow)setMobilePanel(true);else{onReveal?.();setPanel(true);}await new Promise<void>(resolve=>requestAnimationFrame(()=>{if(current()&&intent.eligible())(document.getElementById(`audio-job-${job}`)??document.querySelector<HTMLElement>('.section-audio-main > button'))?.focus();resolve();}));
  }finally{intent.release();}
 }
 async function quick(replay=false){
  if(busy||writing.current===scope||!current()||replay&&!quickAttempt.current||!replay&&(!defaults||quickUnconfirmed))return;const intent=focusIntent(document.activeElement as HTMLElement|null,false),abort=new AbortController();quickRequest.current=abort;startWrite();
  try{
   let admitted=replay?quickAttempt.current:null;
   if(!admitted){
    const d=defaultsView(await api.request('/books/{id}/tts-defaults',{pathParams:{id:bookId},signal:abort.signal})),fresh=await validQuickDefault(api,d);if(!current())return;
    const unchanged=fresh&&fresh.defaults.reference_version===defaults!.defaults.reference_version&&fresh.defaults.preset_id===defaults!.defaults.preset_id&&(fresh.defaults.reference_voice_id??null)===(defaults!.defaults.reference_voice_id??null)&&demoIdentity(fresh.model.model_id,fresh.voice.voice_key,fresh.defaults.options)===demoIdentity(defaults!.model.model_id,defaults!.voice.voice_key,defaults!.defaults.options);
    if(!unchanged||!fresh){setDefaults(null);setGenerate({});throw Error('本书默认声音已更新或不可用，请确认当前设置。');}
    const payload:Selection=fresh.defaults.reference_voice_id?{model_id:fresh.model.model_id,reference_voice_id:fresh.defaults.reference_voice_id}:{preset_id:fresh.defaults.preset_id!},body=JSON.stringify(payload);if(quickKey.current.body!==body)quickKey.current={body,key:crypto.randomUUID()};
    admitted={payload,key:quickKey.current.key,version:fresh.defaults.reference_version??fresh.defaults.preset!.version};quickAttempt.current=admitted;
   }
   if(!current())return;
   const job=await api.request('/sections/{id}/generate',{method:'POST',pathParams:{id},signal:abort.signal,...json(admitted.payload),headers:{'Content-Type':'application/json','Idempotency-Key':admitted.key,...versionHeader(admitted.payload,admitted.version)}}) as {id:string};
   if(typeof job?.id!=='string'||!job.id.trim())throw Error('入队结果尚未确认，请重试确认。');
   await queued(job.id,false,intent);
  }catch(e){if(current()&&!abort.signal.aborted){if(e instanceof ApiError&&e.code==='JOB_EXISTS'&&e.jobId)await queued(e.jobId,true,intent);else{if(quickAttempt.current&&uncertainWrite(e))setQuickRecovery(scope);else{quickAttempt.current=null;setQuickRecovery(null);if(e instanceof ApiError)setCatalogRetry(n=>n+1);}operationError('generation',quickAttempt.current?'入队结果尚未确认，请重试确认。':message(e));}}}
  finally{intent.release();endWrite();if(current())setBusy(false);}
 }
 async function selectRendition(rendition_id:string|null){
  if(busy||writing.current===scope||!current())return;startWrite();
  try{const v=audioView(await api.request('/sections/{id}/audio/selection',{method:'PUT',pathParams:{id},...json({rendition_id})}));if(current()){request.current++;setValue(v);setReadError('');recovered('selection');setNotice(selectionStatus(v.selected_rendition_id,v.effective_rendition_id));}}
  catch{endWrite();await refresh();operationError('selection','播放版本没有保存，请重试。');}
  finally{endWrite();if(current())setBusy(false);}
 }
 function removeRendition(){
  if(!removal)return;const r=removal;
  void action(`delete:${r.id}`,async()=>{await api.request('/audio/{id}',{method:'DELETE',pathParams:{id:r.id}});if(!current())return;player.forgetRendition(r.id,bookId);setRemoval(null);requestAnimationFrame(()=>{if(current())(document.querySelector<HTMLButtonElement>('.section-audio-sheet[open] button[aria-label="关闭"]')??document.querySelector<HTMLButtonElement>('button[aria-label="本节音频面板"]'))?.focus();});});
 }
 const effective=value?.items.find(r=>r.id===value.effective_rendition_id),panelVisible=narrow?mobilePanel:panel&&sideAudioVisible;
 const [progress,setProgress]=useState<{position_ms:number;completed:boolean}|null|undefined>(undefined);
 useEffect(()=>{let active=true;setProgress(undefined);if(!effective){setProgress(null);recovered('progress');return;}void player.progress(effective.id).then(p=>{if(active&&current()){setProgress(p??null);recovered('progress');}}).catch(()=>{if(active&&current()){setProgress(null);recovered('progress');}});return()=>{active=false;};},[scope,effective?.id,player,playerState.rendition?.id,playerState.phase,catalogRetry]);
 const shownNotice=feedbackScope===scope?notice:'';
 const error=(feedbackScope===scope?[readError,...Object.values(operationErrors)]:[]).filter(Boolean).filter((v,i,a)=>a.indexOf(v)===i).join(' ');
 function reread(){setCatalogRetry(n=>n+1);void refresh();}
 const contents=<SectionAudioPanel api={api} value={value} error={error} notice={shownNotice} busy={busy||playbackBusy} playing={playing} defaults={defaults} quickPending={quickUnconfirmed} number={number} generate={event=>{setMobilePanel(false);setGenerate({opening:openingPoint(event)});}} quick={()=>void quick(quickUnconfirmed)} refresh={reread} play={r=>void play(r)} select={rendition_id=>void selectRendition(rendition_id)} remove={setRemoval} onLocateWarning={()=>setMobilePanel(false)} act={(job:Job,act)=>void action(`job:${job.id}:${act}`,()=>api.request(`/jobs/{id}/${act}`,{method:'POST',pathParams:{id:job.id},...jobControlRequest(job,act)}))}/>;
 return {value,readError,playing,contents,sideVisible:!narrow&&panel,toggle:<Button variant="icon" disabled={narrow&&!revision} aria-label="本节音频面板" aria-description={narrow?undefined:"侧栏：音频与书签"} aria-pressed={narrow?mobilePanel:panel} onClick={()=>narrow?setMobilePanel(v=>!v):setPanel(v=>!v)}><Icon name={narrow?'headphones':panel?'panelClose':'headphones'}/><span className="tool-caption">音频</span></Button>,main:<><div className="section-audio-main"><Button key={effective?'play':quickUnconfirmed?'quick-retry':defaultsPending?'loading-defaults':defaults?'quick':'generate'} variant="primary" aria-busy={!effective&&!quickUnconfirmed&&defaultsPending||!!effective&&progress===undefined} disabled={busy||playbackBusy||!value||!effective&&!quickUnconfirmed&&defaultsPending} title={!effective&&!quickUnconfirmed&&defaultsPending?'正在读取默认声音':playbackBusy?'正在读取音频':!value?'正在读取音频':busy?'正在处理，请稍候':undefined} onClick={event=>effective?void play(effective):quickUnconfirmed?void quick(true):defaults?void quick():setGenerate({opening:openingPoint(event)})}><Icon name={playing&&playing===effective?.id?'pause':effective?'play':'wave'}/>&nbsp;{!effective&&quickUnconfirmed?'重试确认入队':!effective&&defaultsPending?'正在读取默认声音…':playbackBusy?'正在读取音频…':effective?playing===effective.id?'暂停本节':sectionPlayLabel(progress):defaults?'用本书默认声音生成':'生成本节音频'}</Button>{effective&&quickUnconfirmed&&<Button disabled={busy} onClick={()=>void quick(true)}>重试确认入队</Button>}</div>{shownNotice&&!panelVisible&&<p role="status">{shownNotice}</p>}{error&&!panelVisible&&<Banner kind="warn">{error}<Button onClick={reread}>重新读取</Button></Banner>}</>,side:!narrow&&panel?<aside className="section-audio-side" aria-label="本节音频"><header><h2>本节音频</h2></header>{contents}</aside>:null,dialogs:<><Sheet dismissible open={narrow&&mobilePanel} onClose={()=>setMobilePanel(false)} title="本节音频" className="section-audio-sheet">{narrow&&mobilePanel&&contents}</Sheet>{generate&&<GenerateSheet opening={generate.opening} api={api} sectionId={id} bookId={bookId} title={title+(charCount===undefined?"":` · ${charCount} 字`)} revision={revision} revisionText={revisionText} revisionNumber={number} onClose={()=>setGenerate(null)} onQueued={(job,exists,intent)=>queued(job,exists,intent)}/>}<ConfirmDialog open={!!removal} onClose={()=>setRemoval(null)} busy={busy} title="删除这个音频？" subtitle={removal?.preset_name??removal?.voice_display_name} onConfirm={removeRendition}><p>文件会被永久删除</p>{error&&<p role="alert">{error}</p>}</ConfirmDialog></>};
}
