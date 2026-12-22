import {useLayoutEffect,useMemo,useRef,useState} from 'react';
import type {components} from '../../api/schema';
import type {Api} from '../library/data';
import {ApiError} from '../../api/client';
export type AlignmentState=components['schemas']['AlignmentState'];
export type AudioIncomplete=components['schemas']['AlignmentAudioIncomplete'];
/// 诊断格式有误时忽略该条诊断，保持面板可用。
export function validAudioIncomplete(v:unknown):AudioIncomplete|undefined{
 const r=v as AudioIncomplete;
 if(!r||!['reject','warning'].includes(r.level))return undefined;
 if(![r.unspoken_ratio,r.worst_chunk_ratio].every(n=>typeof n==='number'&&Number.isFinite(n)&&n>=0&&n<=1))return undefined;
 if(![r.unspoken_units,r.units].every(n=>Number.isSafeInteger(n)&&n>=0))return undefined;
 return r;
}
/// 只读提示，说明音频中有部分原文未读出。
export function audioIncompleteCopy(v:unknown,failed:boolean):string|undefined{
 const d=validAudioIncomplete(v);if(!d)return undefined;
 const p=d.unspoken_ratio*100,pct=p>=10?String(Math.round(p)):String(Math.round(p*10)/10);
 return d.level==='reject'
  ?(failed?`音频缺字（约 ${pct}% 文本未被朗读），逐词字幕未生成；建议重新生成这段语音。`:`音频缺字（约 ${pct}% 文本未被朗读）；建议重新生成这段语音。`)
  :`音频可能缺字（约 ${pct}%）；建议重新生成这段语音。`;
}
export function alignmentFailureReason(reason:unknown):string|undefined {
 const copy:Record<string,string>={speech_not_configured:'本机语音识别尚未配置。',speech_authentication:'本机语音识别认证未通过。',speech_unreachable:'本机语音识别暂时无法连接。',alignment_unavailable:'本次字幕对齐未完成。',artifacts_unavailable:'字幕文件未就绪或已损坏。'};
 // audio_incomplete deliberately has no generic notice here; the
 // measurement-carrying copy from audioIncompleteCopy is shown instead.
 return typeof reason==='string'&&Object.hasOwn(copy,reason)?copy[reason]:undefined;
}
type Scope={api:Api;id:string;reading:Promise<void>|null;timer:ReturnType<typeof setTimeout>|null;mutating:boolean;attempt:'confirmed'|'unknown'|null;value:AlignmentState|null;status:AlignmentState['status']|null};
export function definitelyRejected(error:unknown){
 return error instanceof ApiError&&(error.kind==='missing-csrf'||error.kind==='http'&&error.status!==undefined&&error.status>=400&&error.status<500&&error.status!==408);
}
export function alignmentState(v:unknown):AlignmentState {
 const r=v as AlignmentState;
 if(!r||!['queued','running','done','failed'].includes(r.status)||!['chunk','word'].includes(r.granularity))throw Error('invalid alignment state');
 if('audio_incomplete'in r){const d=validAudioIncomplete(r.audio_incomplete);if(!d)delete (r as {audio_incomplete?:AudioIncomplete}).audio_incomplete;}
 return r;
}
export function useAlignment(api:Api|undefined,id:string){
 const [value,setValue]=useState<AlignmentState|null>(null),[error,setError]=useState(false),[pending,setPending]=useState(false),[submitting,setSubmitting]=useState(false),[submissionFailed,setSubmissionFailed]=useState(false),[missing,setMissing]=useState(false),[completed,setCompleted]=useState(false);
 const deleted=useRef(false);
 const current=useRef<Scope|null>(null),posting=useRef(false),sequence=useRef(0);
 async function read(scope:Scope){
  if(!api||current.current!==scope||scope.mutating||deleted.current)return;
  if(scope.reading)return scope.reading;
  if(scope.timer)clearTimeout(scope.timer);
  const request=++sequence.current;
  scope.reading=(async()=>{
  try {const v=alignmentState(await Promise.resolve().then(()=>api.request('/audio/{id}/alignment',{pathParams:{id}})));if(current.current===scope&&request===sequence.current){
   scope.status=v.status;scope.value=v;setValue(v);setError(false);
   if(v.status==='queued'||v.status==='running'){setSubmissionFailed(false);if(scope.attempt!=='confirmed')setCompleted(false);}
   else {
    if(v.status==='done'&&scope.attempt==='confirmed')setCompleted(true);
    else if(scope.attempt!==null||v.status==='failed')setCompleted(false);
    // A terminal shape has no generation/attempt identity. Do not let a later
    // force from another tab look like completion of this settled attempt.
    scope.attempt=null;
   }
  }}
  catch(e) {if(current.current===scope&&request===sequence.current){scope.value=null;setValue(null);if(e instanceof ApiError&&e.status===404){deleted.current=true;setMissing(true);setError(false);}else setError(true);}}
  finally{scope.reading=null;if(current.current===scope&&request===sequence.current&&!scope.mutating&&!deleted.current)scope.timer=setTimeout(()=>void read(scope),typeof document!=='undefined'&&document.hidden?30000:scope.status==='done'?30000:scope.status==='failed'?15000:3000);}
  })();
  return scope.reading;
 }
 useLayoutEffect(()=>{
  posting.current=false;deleted.current=false;
  setMissing(false);setSubmissionFailed(false);setCompleted(false);setValue(null);
  setError(false);setPending(false);setSubmitting(false);
  if(!api)return;
  const scope:Scope={api,id,reading:null,timer:null,mutating:false,attempt:null,value:null,status:null};
  current.current=scope;
  void read(scope);
  const visible=()=>{if(!document.hidden)void read(scope);};
  if(typeof document!=='undefined')document.addEventListener?.('visibilitychange',visible);
  return()=>{
   current.current=null;sequence.current++;
   if(scope.timer)clearTimeout(scope.timer);
   if(typeof document!=='undefined')document.removeEventListener?.('visibilitychange',visible);
  };
 },[api,id]);
 async function submit(){
  const scope=current.current;
  // A detached card can still hold a handler from before a poll or write.
  if(!api||!scope||scope.api!==api||scope.id!==id||!value||scope.value!==value)return;
  if(posting.current||pending||error||deleted.current||['queued','running'].includes(value.status))return;
  posting.current=true;sequence.current++;scope.value=null;scope.mutating=true;scope.attempt=null;setCompleted(false);setPending(true);setSubmitting(true);setError(false);setSubmissionFailed(false);
  try {
   const reply=await api.request('/audio/{id}/alignment',{method:'POST',pathParams:{id}}) as {status?:unknown};
   if(reply?.status!=='queued'&&reply?.status!=='running')throw Error('unconfirmed alignment');
   if(current.current===scope){scope.attempt='confirmed';setValue({...value,status:reply.status});}
  } catch(e) {
   // Never infer failure or acceptance from a lost POST response. Re-read the
   // authoritative state before another force request becomes possible.
   if(current.current===scope){setValue(null);setError(true);if(e instanceof ApiError&&e.status===404){deleted.current=true;setMissing(true);setError(false);}else if(definitelyRejected(e))setSubmissionFailed(true);else scope.attempt='unknown';}
  } finally {if(current.current===scope){scope.mutating=false;setSubmitting(false);if(scope.reading)await scope.reading;await read(scope);if(current.current===scope){posting.current=false;setPending(false);if(typeof window!=='undefined')window.dispatchEvent(new CustomEvent('taleshelf:alignment-changed',{detail:id}));}}}
 }
 return useMemo(()=>({value,error,pending,submitting,submissionFailed,missing,completed,read:()=>{const scope=current.current;if(scope&&scope.api===api&&scope.id===id)void read(scope);},submit:()=>void submit()}),[api,id,value,error,pending,submitting,submissionFailed,missing,completed]);
}
export function alignmentCopy(status:AlignmentState['status']|undefined,pending:boolean,error:boolean,submissionFailed=false,missing=false,completed=false,audioIncomplete?:AudioIncomplete|null,failureReason?:string,granularity?:string){
 if(missing)return {label:'',copy:'这段音频已被删除，请刷新本节音频。'};
 if(pending)return {label:'正在提交…',copy:'正在提交…；请稍候，正在确认排队结果。'};
 if(error)return {label:'重新读取',copy:'字幕状态没有读取出来；请重新读取后再试。'};
 if(status==='queued')return {label:'跟读字幕已排队',copy:'跟读字幕已排队；轮到后自动生成，音频仍可播放。'};
 if(status==='running')return {label:'正在生成跟读字幕',copy:'正在生成跟读字幕；完成后会自动更新，音频仍可播放。'};
 if(submissionFailed)return {label:'重新生成跟读字幕',copy:'跟读字幕提交失败，请重试；音频仍可播放。'};
 // only an audio-completeness rejection may replace the
 // generic failure copy; other failure reasons (speech_unreachable etc.)
 // keep their semantics and stay visible through the notice.
 if(status==='failed'){const rejected=failureReason==='audio_incomplete'||validAudioIncomplete(audioIncomplete)?.level==='reject';return {label:'重新生成跟读字幕',copy:rejected?audioIncompleteCopy(audioIncomplete,true)??'跟读字幕生成失败，可以重试；音频仍可播放。':'跟读字幕生成失败，可以重试；音频仍可播放。'};}
 if(status==='done'&&granularity==='chunk')return {label:'重新生成跟读字幕',copy:'已按分段重建字幕，可按段定位。'};
 if(status==='done'){const hint=audioIncompleteCopy(audioIncomplete,false);return {label:'重新生成跟读字幕',copy:(completed?'逐词字幕已就绪。跟读字幕已更新。':'逐词字幕已就绪。仍可重新生成这段音频的跟读字幕。')+(hint?` ${hint}`:'')};}
 return {label:'正在读取字幕状态…',copy:'正在读取字幕状态…；读取完成后可以操作。'};
}
