import {AudioDownload} from '../../ui/AudioDownload';
import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {Icon} from '../../ui/Icon';
import {json,message,type Api} from '../library/data';
import {record,type Options} from './types';
import {useDemo,type DemoClip} from './DemoProvider';
import './DemoButton.css';
import {useDemoGeneration} from './DemoGenerations';
import {acceptDemoSnapshot,createDemoAuthorization,pendingDemoProvenance,createDemoGenerationState} from './demo-state';
export {createDemoAuthorization} from './demo-state';
export function demoView(v:unknown):DemoClip{
 if(!record(v)||!['id','model_id','voice_key'].every(k=>typeof v[k]==='string')||!['pending','ready','failed'].includes(String(v.status))||!(v.duration_ms===null||Number.isSafeInteger(v.duration_ms))||!(v.error_message===null||typeof v.error_message==='string')||!(v.file_url===null||v.file_url===`/api/v1/tts/demos/${encodeURIComponent(String(v.id))}/file`))throw Error('试听没有加载出来，请重试。');
 return v as DemoClip;
}
export {demoOptions} from './presets';
import {demoIdentity,matchingDemo} from './demo-identity';
export {demoIdentity} from './demo-identity';
type Props={onPendingChange?:(pending:boolean)=>void;presetId?:string;requireOptionsIdentity?:boolean;text?:string;previewBody?:Record<string,unknown>;api:Api;modelId:string;voiceKey:string|null;options:Options;label:string;initial?:DemoClip|null;catalogRead?:number;disabled?:boolean;unavailable?:boolean;authorization?:ReturnType<typeof createDemoAuthorization>;onChange?:(clip:DemoClip)=>DemoClip|null;onFailureChange?:(failed:boolean)=>void};
type RetryReservation=NonNullable<ReturnType<ReturnType<typeof createDemoGenerationState>['beginRetry']>>;
export function DemoButton(props:Props){
 // Identical catalog refreshes keep their owner; a different effective request
 // disposes both playback authorization and all local async publications.
 const identity=demoIdentity(props.modelId,props.voiceKey,props.options),initial=matchingDemo(props.initial,props.modelId,props.voiceKey,props.options,props.requireOptionsIdentity),shared=useDemoGeneration(identity,initial);
 return <DemoControl shared={shared} key={`${identity}:${props.authorization?.revision??0}`} {...props} initial={initial}/>;
}
function DemoControl({onPendingChange,presetId,requireOptionsIdentity,text,previewBody,api,modelId,voiceKey,options,label,initial,catalogRead,shared,disabled=false,unavailable=false,authorization,onChange,onFailureChange}:Props&{shared?:ReturnType<typeof createDemoGenerationState>}){
 const [clip,setClip]=useState<DemoClip|null>(shared?shared.value:initial??null),[busy,setBusy]=useState(false),[error,setError]=useState(''),[retry,setRetry]=useState(0),alive=useRef(true),preview=useDemo();
 const update=useRef(onChange);update.current=onChange;
 const control=useRef(Symbol('demo control')),latest=useRef(preview);latest.current=preview;
 useLayoutEffect(()=>{alive.current=true;return()=>{alive.current=false;latest.current.stop(control.current);};},[]);
 useLayoutEffect(()=>authorization?.own(()=>latest.current.stop(control.current)),[authorization]);
 function current(){return alive.current&&(!authorization||authorization.current());}
 // Replacing a catalog clip retires only that generation's owned playback.
 // A newer owner or reservation must survive this control's publication.
 const previousClip=useRef(clip?.id);
 useLayoutEffect(()=>{const replaced=previousClip.current;previousClip.current=clip?.id;if(replaced&&replaced!==clip?.id)latest.current.stop(control.current,replaced);},[clip?.id]);
 const accepted=useRef<DemoClip|null>(clip),generation=useRef(shared??createDemoGenerationState(initial)),requestSerial=useRef(0),cancelPoll=useRef<(()=>void)|null>(null);
 const [retrying,setRetrying]=useState(generation.current.retrying),reservations=useRef(new Set<RetryReservation>());
 const guarded=!authorization&&!onChange;
 useLayoutEffect(()=>()=>{for(const reservation of reservations.current)generation.current.cancelRetry(reservation);reservations.current.clear();},[]);
 const capture=(requested=false)=>guarded?generation.current.capture(requested):null;
 const valid=(token:ReturnType<typeof capture>)=>current()&&(!token||generation.current.current(token));
 function publish(next:DemoClip,requested=false,token:ReturnType<typeof capture>=capture()){
  if(!current())return null;
  const snapshot=update.current?update.current(next):token?generation.current.publish(token,next,requested):acceptDemoSnapshot(accepted.current,next)??null;
  // Publication itself can replace this control's authorization.
  if(!current()||!snapshot)return null;
  accepted.current=snapshot;if(requested)observedPending.current=pendingDemoProvenance(observedPending.current,snapshot.id,snapshot.status==='pending',unavailable,true);setClip(snapshot);return snapshot;
 }
 useLayoutEffect(()=>{if(!guarded)return;const sync=(change:'value'|'retry'|'initial')=>{setRetrying(generation.current.retrying);if(change==='retry'){if(generation.current.retrying){cancelPoll.current?.();setError('');latest.current.clearNotice(control.current,accepted.current?.id??null);}setRetry(n=>n+1);return;}const before=accepted.current,next=generation.current.value;if(change==='value'||before!==next){if(before&&(before.id!==next?.id||next?.status==='failed'))latest.current.stop(control.current,before.id);latest.current.clearNotice(control.current,before?.id??null);setError('');}accepted.current=next;setClip(next);};const unsubscribe=generation.current.subscribe(sync);
  // An earlier sibling layout effect can publish between this render and its
  // subscription. Read both fields now, even if no further notification occurs.
  sync('initial');return unsubscribe;
 },[guarded]);
 useLayoutEffect(()=>{if(guarded)generation.current.observe(initial,catalogRead);},[guarded,catalogRead,initial?.id,initial?.status,initial?.error_message,initial?.file_url]);
 useEffect(()=>{if(guarded)return;const next=acceptDemoSnapshot(accepted.current,initial)??null;accepted.current=next;setClip(next);setError('');},[guarded,initial?.id,initial?.status]);
 // Retry owns this control until its POST settles. Cancel an already scheduled
 // or in-flight status read before dispatch, and do not start another meanwhile.
 useEffect(()=>{if(clip?.status!=='pending'||error||guarded&&generation.current.retrying)return;const abort=new AbortController();const timer=setTimeout(()=>{if(abort.signal.aborted||guarded&&generation.current.retrying)return;const token=capture();if(token&&token.id!==clip.id)return;void api.request('/tts/demos/{id}',{pathParams:{id:clip.id},signal:abort.signal}).then(demoView).then(next=>{if(current()&&!abort.signal.aborted){if(publish(next,false,token))setRetry(n=>n+1);}}).catch(e=>{if(valid(token)&&!abort.signal.aborted){if(!token){setError(message(e));setClip({...clip,status:'failed'});}else setError(message(e));}});},2000);const cancel=()=>{clearTimeout(timer);abort.abort();};cancelPoll.current=cancel;return()=>{cancel();if(cancelPoll.current===cancel)cancelPoll.current=null;};},[api,clip?.id,clip?.status,retry,error,retrying]);
 // A catalog pending demo can be parked behind a blocked provider. Retain a
 // pending state already observed while healthy or started by this control.
 const observedPending=useRef({id:clip?.id??null,observed:false});
 observedPending.current=pendingDemoProvenance(observedPending.current,clip?.id??null,clip?.status==='pending',unavailable);
 const playing=!!clip&&preview.playing===clip.id,pending=(guarded?retrying:busy)||!error&&clip?.status==='pending'&&(!unavailable||observedPending.current.observed),failed=!!error||clip?.status==='failed'||!!clip&&preview.failed===clip.id;
 useEffect(()=>{onFailureChange?.(failed);},[failed,onFailureChange]);
 useLayoutEffect(()=>{onPendingChange?.(pending);},[pending,onPendingChange]);
 async function click(){
  if(playing){preview.stop();return;}if(!current()||pending||!voiceKey||guarded&&generation.current.retrying)return;
  if(clip?.status==='ready'&&!failed){const intent=preview.reserve(control.current);await preview.play(clip,control.current,intent);return;}
  const abort=new AbortController(),reservation=guarded?generation.current.beginRetry(control.current,()=>abort.abort()):null;
  if(guarded&&!reservation)return;if(reservation)reservations.current.add(reservation);
  const intent=preview.reserve(control.current),token=reservation?.token??capture(true),serial=++requestSerial.current;
  if(!guarded)setBusy(true);setError('');preview.setNotice('');
  try{const candidate=demoView(await api.request(previewBody?'/admin/tts/presets/preview':'/tts/demos',{method:'POST',signal:abort.signal,...json(previewBody??(presetId?{preset_id:presetId}:{model_id:modelId,voice_key:voiceKey,options}))})),next=requireOptionsIdentity?matchingDemo(candidate,modelId,voiceKey,options,true):candidate;if(!next)throw Error('试听与当前设置不一致，请重试。');const snapshot=publish(next,true,token);if(reservation)generation.current.finishRetry(reservation);if(snapshot?.status==='ready')await preview.play(snapshot,control.current,intent);}
  catch(e){if(valid(token)&&!abort.signal.aborted){const text=e instanceof ApiError&&e.code==='TOO_MANY_PREVIEWS'?'已有 5 段试听在生成，请稍候再试。':message(e);setError(text);preview.setNotice(text,control.current,token?.id??accepted.current?.id??null);}}
  finally{if(reservation){generation.current.finishRetry(reservation);reservations.current.delete(reservation);}if(!guarded&&current()&&serial===requestSerial.current)setBusy(false);}
 }
 return <><button className={`${text?'ts-button preset-demo-text':'p0-demo'} ${playing?'playing':pending?'pending':failed?'failed':''}`} type="button" disabled={!playing&&(disabled||!voiceKey||pending)} aria-disabled={playing?false:undefined} aria-label={`${playing?'停止试听':pending?'试听生成中':failed?'试听生成失败，点击重试':'试听'}：${label}`} aria-busy={pending} title={playing?'停止试听':unavailable?'来源暂不可用，恢复后可以试听':disabled?(previewBody?'来源当前不可用或正在处理，请稍候':'启用模型后可以试听'):!voiceKey?(previewBody?'请先选择声音':'请先设置模型默认声音'):error||clip?.error_message||undefined} onKeyDown={e=>e.stopPropagation()} onClick={e=>{e.stopPropagation();void click();}}><span>{!pending&&<Icon name={playing?'pause':failed?'warning':'play'}/>}</span>{text&&(playing?'停止试听':pending?'试听生成中…':text)}</button>{clip?.status==="ready"&&clip.file_url&&<AudioDownload id={clip.id} label={label+"-试听"} src={clip.file_url}/>}</>;
}
