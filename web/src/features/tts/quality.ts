import type {operations} from '../../api/schema';
import type {Job} from '../queue/data';

export type Report=operations['job_quality']['responses'][200]['content']['application/json'];
type Summary=NonNullable<Job['quality']>;
export type Recovery=operations['recover_job_quality']['requestBody']['content']['application/json'];
type Decision=operations['decide_job_quality']['requestBody']['content']['application/json'];
export type Action=Recovery|Decision;
export type Choice=Extract<Recovery,{action:'quote'}>['choice'];
export type Quote=Extract<operations['recover_job_quality']['responses'][200]['content']['application/json'],{status:'quote'}>;
export type Segment=Report['recovery']['segments'][number];
export type Defect='missing'|'repeat';
const states={pending:'待质检',reserved:'质检中',unavailable:'质检暂不可用',passed:'质检通过',review:'待试听复核',approved:'已人工放行',invalidated:'授权或修订已失效',missing:'确认漏读',repeat:'确认复读'};
export function canReplace(v:Report){
 const r=v.recovery;
 return v.current_revision&&v.state!=='invalidated'&&r.job_status==='failed'&&r.exhausted&&!r.replacement;
}
export function qualityLabel(q:Summary,status:Job['status']){
 if(q.state==='invalidated')return states.invalidated;
 if(q.replacement)return '已另建整节任务';
 if(q.exhausted)return q.current_revision&&status==='failed'?'预算耗尽 · 建议更换模型':'预算耗尽';
 if(status==='canceled')return '质检已取消';
 if(q.batch_hold)return '批次保护暂停';
 if(q.needs_reauthorization)return '修复待重新授权';
 if(status==='paused'&&q.state==='reserved')return states.unavailable;
 return states[q.state];
}
export function segmentLabel(s:Pick<Segment,'start_char'|'end_char'>,index:number){
 return (index>=0?'第 '+(index+1)+' 段 · ':'')+'原稿第 '+(s.start_char+1)+'–'+s.end_char+' 字';
}
export function diagnosticLocation(v:Report){
 const a=v.diagnostic?.start_char,b=v.diagnostic?.end_char;
 if(a===undefined||b===undefined||!count(a)||!count(b)||b<a)return '无法定位到单一原段。';
 if(a===b)return '原稿第 '+a+' 字之后（仅供参考）。';
 const index=v.recovery.segments.findIndex(s=>s.start_char<=a&&b<=s.end_char);
 return segmentLabel({start_char:a,end_char:b},index)+(index<0?'，无法定位到单一原段。':'（仅供参考）。');
}
export function qualityBlocked(j:Job){
 // Only resume/retry require a quality decision. Never suppress pause.
 if(!['paused','failed','canceled'].includes(j.status))return false;
 if(j.automatic&&(j.status!=='paused'||j.automatic.phase==='review'))return true;
 const q=j.quality;
 return !!q&&(j.status==='canceled'||q.batch_hold||q.exhausted||q.needs_reauthorization||
  ['review','missing','repeat','unavailable','reserved','invalidated'].includes(q.state));
}
const nonempty=(s:unknown)=>typeof s==='string'&&!!s.trim();
const count=(n:number)=>Number.isSafeInteger(n)&&n>=0;
const interval=(s:Segment)=>count(s.start_char)&&count(s.end_char)&&s.end_char>s.start_char&&count(s.rounds);
export function reportView(value:unknown){
 const v=value as Report,r=v?.recovery;
 if(!r||!Object.hasOwn(states,v.state)||![v.section_revision_id,v.model_key,v.provider_id].every(nonempty)||
  ![v.reference_voice_id,v.digest,r.replacement].every(s=>s===null||nonempty(s))||
  !['queued','running','retry_wait','paused','failed','completed','canceled'].includes(r.job_status)||
  !(r.provider_version===null||count(r.provider_version))||!(r.stt_limit===null||count(r.stt_limit))||
  !(r.leaves===null||Array.isArray(r.leaves)&&r.leaves.every(l=>count(l.start_char)&&count(l.end_char)))||
  !(v.diagnostic===null||v.diagnostic&&['gap','difference','repeat'].includes(v.diagnostic.kind)&&
    [v.diagnostic.left,v.diagnostic.right,v.diagnostic.start_utf16,v.diagnostic.end_utf16].every(Number.isFinite))||
  typeof v.current_revision!=='boolean'||![v.requests,v.stt_version,v.windows_done,r.generation,r.extra_tts,r.extra_stt,r.pending_deletions].every(count)||
  !Array.isArray(r.segments)||!r.segments.every(interval)||!Array.isArray(r.rounds)||
  r.rounds.some(t=>!t||!nonempty(t.digest)||!['missing','repeat'].includes(t.defect)||!count(t.start_char)||!count(t.generation))||
  ![r.needs_reauthorization,r.exhausted,r.batch_hold].every(b=>typeof b==='boolean'))throw Error('质检报告不完整，请重新读取。');
 return v;
}
export function eligibleSegment(v:Report,s:Segment){
 if(s.safe_cut===false)return false;
 const a=v.diagnostic?.start_char,b=v.diagnostic?.end_char;
 if(!v.source_id)return true;
 if(a===undefined||b===undefined||!count(a)||!count(b)||a>b)return false;
 return a===b?s.start_char<=a&&a<=s.end_char:s.start_char<b&&a<s.end_char;
}
export function repairAction(v:Report,segment?:Segment,defect?:Defect):Extract<Recovery,{action:'repair'|'retry_repair'}>|null{
 const r=v.recovery,retry=r.needs_reauthorization;
 if(!v.current_revision||v.state==='invalidated'||r.job_status!=='paused'||r.batch_hold||r.exhausted||!r.provider_version)return null;
 const round=r.rounds.find(t=>t.generation===r.generation);
 if(retry){
  segment=r.segments.find(s=>s.start_char===round?.start_char);
  defect=round?.defect;
 }else if(v.state!=='review')return null;
 const digest=retry?round?.digest:v.digest;
 if(!digest||!segment||(!retry&&!eligibleSegment(v,segment))||!defect||!r.segments.some(s=>s.start_char===segment.start_char&&s.end_char===segment.end_char))return null;
 return {action:retry?'retry_repair':'repair',approval:{
  digest,defect,start_char:segment.start_char,end_char:segment.end_char,
  section_revision_id:v.section_revision_id,requests:v.requests,generation:r.generation,
  extra_tts:r.extra_tts,provider_version:r.provider_version,confirm_tts_charges:true
 }};
}
export function qualityPath(action:Action){
 return 'digest' in action?'/jobs/{id}/quality':'/jobs/{id}/quality/recovery';
}
export function quoteView(value:unknown,model:string,personal:boolean){
 const q=value as Quote;
 if(q?.status!=='quote'||!nonempty(q.quote)||!/^[a-f0-9]{64}$/.test(q.quote)||typeof q.charges_unknown!=='boolean'||![q.provider_label,q.provider_id].every(nonempty)||q.model_key!==model||!count(q.provider_version)||
  !count(q.characters)||!q.characters||q.reference_upload_possible!==personal)throw Error('换模信息不完整，请重新核对。');
 return q;
}
