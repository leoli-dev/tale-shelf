import type {components} from '../../api/schema';
import {json,type Api} from '../library/data';
import {issues,readings} from './NarrationReport';

export type Part=components['schemas']['ReviewPart'];
export type Decision=components['schemas']['ReviewDecision'];
export type Page={items:Part[];next:number|null};
export type Finish=components['schemas']['ReviewFinish']['mode'];
export type Batch={kind:'originals'|'listen'|'finish';items:Part[];mode?:Finish};
const inRange=(n:number,min:number,max:number)=>Number.isSafeInteger(n)&&n>=min&&n<=max;
function validFinish(p:Part){
  const f=p.original_finding;
  return (p.finish==null&&p.finish_version==null||p.current&&(p.finish==='best'||p.finish==='local')
    &&p.finish_version!=null&&inRange(p.finish_version,1,Number.MAX_SAFE_INTEGER))
    &&(p.local_retries==null?p.finish!=='local':inRange(p.local_retries,0,2))
    &&(p.text_judge==null||!!p.finish&&typeof p.text_judge==='string'&&!!p.text_judge.trim()&&p.text_judge.length<=1024)
    &&(f==null||['low','medium','high'].includes(f.confidence)&&
      (f.fault==='clean'||Object.hasOwn(issues,f.fault)&&String(f.fault)!=='signal'));
}

export function finishOption(items:Part[]):Finish|undefined {
  const first=items[0];
  if(!first?.finish||!first.finish_version||items.some(p=>!p.current||p.job_id!==first.job_id||
      p.model!==first.model||p.finish_version!==first.finish_version||p.finish!==first.finish||p.text_judge!==first.text_judge||
      p.listen_version!=null&&p.listen_version!==first.finish_version))return;
  return first.finish==='local'&&items.some(p=>(p.local_retries??0)>0)?'local':'best';
}

export function listenBatch(items:Part[]):Batch{
  // Never expand an audio grant beyond the group shown in the dialog.
  return {kind:'listen',items:items.length<=128&&finishOption(items)?items:items.filter(p=>p.listen_version!=null).slice(0,128)};
}
export const partKey=(p:Part)=>p.job_id+'/'+p.part;
export type Evidence=NonNullable<Part['takes'][number]['evidence']>;
export const matches={exact:'转写与原文相符',discrepancy:'转写与原文有差异',missing:'转写疑似漏字',extra:'转写疑似多字',numeric:'数字读法存疑',unintelligible:'未识别出有效文字'};
function validEvidence(e:Evidence|undefined,text:string){
  if(e===undefined)return true;
  if(!e||typeof e!=='object'||Array.isArray(e))return false;
  const {signal:s,transcript:v,tones:t}=e;
  const sound=(x:string)=>typeof x==='string'&&/^[a-z]{1,9}[1-5]$/.test(x);
  return (v===undefined||typeof v==='string'&&Object.hasOwn(matches,v))
    &&(s===undefined||!!s&&typeof s.suspicious==='boolean'&&inRange(s.duration_ms,1,300000)
      &&inRange(s.longest_gap_ms,0,300000)&&Number.isFinite(s.characters_per_second)&&s.characters_per_second>=0)
    &&(t===undefined||!!t&&typeof t.aligned==='boolean'&&typeof t.partial==='boolean'&&!(t.aligned&&t.partial)
      &&inRange(t.compared,0,512)&&Array.isArray(t.issues)&&t.issues.length<=Math.min(8,t.compared)
      &&t.issues.every(m=>m&&inRange(m.offset,0,[...text].length-1)&&sound(m.expected)&&sound(m.heard)&&typeof m.explicit==='boolean'));
}
export function reviewPage(value:unknown,job:string){
  const r=value as Page;
  if(!r||!Array.isArray(r.items)||r.items.length>20||r.next!==null&&!inRange(r.next,1,Number.MAX_SAFE_INTEGER)
    ||r.items.some(p=>!p||![p.book,p.chapter,p.section,p.before,p.passage,p.after,p.model,p.job_id].every(s=>typeof s==='string')
      ||!p.passage||!p.job_id||!!job&&job!==p.job_id||!inRange(p.part,1,Number.MAX_SAFE_INTEGER)||!inRange(p.remaining,0,3)||typeof p.current!=='boolean'
      ||!validFinish(p)||p.listen_version!=null&&!inRange(p.listen_version,1,Number.MAX_SAFE_INTEGER)
      ||p.listen_outcome!=null&&p.listen_outcome!=='unavailable'&&(!['blocked','undecided','interrupted'].includes(p.listen_outcome)||p.listen_version!=null)
      ||!Array.isArray(p.takes)||p.takes[0]?.attempt!==0||p.takes.length>6
      ||p.takes.some((t,i)=>!t||!inRange(t.attempt,0,5)||i>0&&t.attempt<=p.takes[i-1].attempt
        ||typeof t.digest!=='string'||!/^[0-9a-f]{64}$/.test(t.digest)||!inRange(t.duration_ms,1,300000)
        ||t.issue!==null&&!Object.hasOwn(issues,t.issue)||t.score!==null&&!inRange(t.score,0,100)
        ||!validEvidence(t.evidence,p.passage)
        ||t.reading_method!==null&&!Object.hasOwn(readings,t.reading_method)
        ||typeof t.split!=='boolean'||typeof t.manual!=='boolean'||t.seed!==null&&!inRange(t.seed,0,2147483647)))
    ||new Set(r.items.map(partKey)).size!==r.items.length)throw Error('invalid review data');
  return r;
}

// Bound the visible cards. Queue shortcuts walk these batches separately
// to verify the job-wide counts before showing the confirmation.
export async function readReviews(api:Api,job:string,signal:AbortSignal,after?:number):Promise<Page>{
  let cursor=after;
  const items:Part[]=[];
  for(;;){
    const data=await api.request('/narration-reviews',{signal,query:{...job?{job}:{},...cursor?{after:String(cursor)}:{}}});
    signal.throwIfAborted();
    const {items:page,next}=reviewPage(data,job);
    if(next!==null&&(!page.length||next<=(cursor??0)))throw Error('invalid cursor');
    items.push(...page);
    if(job&&(new Set(items.map(partKey)).size!==items.length))throw Error('inconsistent section');
    if(!job||!next||items.length>=128)return {items,next};
    cursor=next;
  }
}

export async function sendForListening(api:Api,job:string,items:Part[],signal:AbortSignal){
  const version=items[0]?.listen_version;
  if(!job||version==null||items.some(p=>p.job_id!==job||p.listen_version!==version))
    throw Error('inconsistent listening permission');
  const result=await api.request('/narration-reviews/{id}/listen',{
    signal,method:'POST',pathParams:{id:job},
    ...json({selections:selections(items),workflow_version:version,confirm_openai_audio:true})
  }) as {status:string};
  if(result?.status!=='queued')throw Error('invalid listening');
}

// The server receives an explicit cloud allow-list. A previous review outcome,
// including a local veto, is never a reason to resend that recording.
export async function submitReview(api:Api,job:string,batch:Batch,signal:AbortSignal){
  const {items,kind,mode}=batch;
  if(!job||!items.length||kind==='originals'||items.length>(kind==='listen'?128:512)||items.some(p=>p.job_id!==job))throw Error('invalid batch');
  if(!mode&&kind==='listen')return sendForListening(api,job,items,signal);
  const option=finishOption(items);
  if(!option||!mode||mode==='local'&&option!=='local'||mode==='text'&&(!items[0].text_judge||kind==='listen'))
    throw Error('invalid completion grant');
  const parts=kind==='listen'?items.filter(p=>p.listen_version!=null).map(p=>p.part):[];
  if(kind==='listen'&&!parts.length)throw Error('missing listening grant');
  const consent={selections:selections(items),workflow_version:items[0].finish_version!,mode,confirm_finish:true as const};
  const body:components['schemas']['ReviewFinish']=parts.length&&mode!=='text'?
    {...consent,mode,listen_parts:parts,confirm_openai_audio:true}:consent;
  const result=await api.request('/narration-reviews/{id}/finish',{
    signal,method:'POST',pathParams:{id:job},...json(body)
  }) as {status:string};
  if(result?.status!=='queued')throw Error('invalid finish response');
}

export type Take=Part['takes'][number];
export const nameOf=(t:Take)=>t.attempt===0?'原版':t.manual?'手动重读 '+(t.attempt-2):'自动重读 '+t.attempt;
export function advisory(p:Part){
  const t=p.takes[0],e=t.evidence;
  return !!(t.issue==='uncertain'&&e?.transcript==='exact'&&e.signal&&!e.signal.suspicious
    &&e.tones&&(!e.tones.aligned||!e.tones.compared)&&!e.tones.issues.length);
}
export function concern(p:Part){
  const first=p.takes[0],e=first.evidence;
  if(e?.transcript&&e.transcript!=='exact')return matches[e.transcript];
  if(e?.signal?.suspicious)return issues.signal;
  if(e?.tones?.issues.length)return issues.pronunciation;
  if(advisory(p))return '仅拼音未对齐';
  if(first.issue==='uncertain'&&e?.tones&&!e.tones.aligned)return '拼音对齐存疑';
  return issues[first.issue??'uncertain'];
}
export const groups={
  all:'全部疑点',tones:'仅拼音未对齐',words:'转写差异',sounds:'读音疑点',signal:'声音异常',many:'多个版本',
} as const;
export type Filter=keyof typeof groups;
export function inGroup(p:Part,key:Filter){
  const t=p.takes[0],e=t.evidence;
  switch(key){
    case 'all':return true;
    case 'tones':return advisory(p);
    case 'words':return !!e?.transcript&&e.transcript!=='exact';
    case 'sounds':return !!e?.tones?.issues.length||t.issue==='pronunciation';
    case 'signal':return !!e?.signal?.suspicious;
    case 'many':return p.takes.length>1;
  }
}
export function selections(items:Part[]):components['schemas']['ReviewSelections']{
  return items.map(p=>({part:p.part,digest:p.takes[0].digest,last_attempt:p.takes[p.takes.length-1].attempt}));
}
