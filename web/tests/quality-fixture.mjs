export const disabledFlow={version:1,mode:'disabled',ready:false,steps:[],limit:0,listen:'off',sends_data:false};
// Synthetic in-memory API shared by the dev-only fixture and component tests.
import {ApiError} from '../src/api/client.ts';
export const reference='00000000-0000-4000-8000-0000000000a1';
export const book={id:'book',title:'合成测试书',chapters:[{id:'c',title:'测试章',sections:[{id:'s',char_count:120},{id:'s2',char_count:40}]}]};
export const header='X-Quality-External-STT-And-Charges-Consent';
export function fixture(empty=false,scenario=''){
 let fault=scenario,replay;
 const calls=[];
 const preset={id:'p',model_key:'new',model_id:'new-id',provider_id:'other',name:'测试预设',provider_label:'合成服务乙',provider_kind:'fake',voice_key:'test',voice_display_name:'测试音色',model_display_name:'新模型',summary:'测试',note:'',version:3,provider_health:'ok',enabled:true,available:true,book_only:false,options:{},sort_order:1,is_site_default:true,capabilities:{max_input_chars:1000,count_rule:'chars',languages:['zh'],timestamps:'none'},demo:null};
 const model={provider_label:'合成服务乙',provider_kind:'fake',model_id:'new-id',model_key:'new',model_display_name:'新模型',online:true,languages:['zh'],requires_transcript:true,incompatible_reference_ids:[]};
 const voice={id:reference,name:'合成参考音',duration_ms:5000,byte_size:1000,language:'zh',has_transcript:true,transcript:'合成占位',version:4,minimax_eligible:false,default_book_count:0,audio_url:'/api/v1/reference-voices/'+reference+'/audio'};
 const reports={},jobs=[];
 for(const [id,title] of Object.entries({review:'试听复核',retry:'识别故障',repair:'修复重新授权',hold:'批次保护',reserved:'识别中',member:'批内识别中',exhausted:'预算耗尽',personal:'个人声音换模',old:'旧稿',passed:'已发布'})){
  const exhausted=['exhausted','personal','old'].includes(id),repair=id==='repair',held=id==='hold';
  const running=id==='reserved'||id==='member',current_revision=id!=='old'&&id!=='passed';
  const state=running?'reserved':held||repair?'pending':id==='retry'?'unavailable':id==='passed'?'passed':'review';
  const status=running?'running':exhausted?'failed':id==='passed'?'completed':'paused';
  const flags={exhausted,replacement:null,batch_hold:held,needs_reauthorization:repair};
  jobs.push({id,status,quality:{state,current_revision,...flags},kind:'section',provider_id:'source',options:{},control:null,priority:0,
   book_title:book.title,book_cover_url:null,chapter_id:'c',chapter_title:'合成章',chapter_position:0,section_position:jobs.length,
   attempts:1,chars_total:120,chars_done:120,revision_number:1,created_at_ms:1,updated_at_ms:2,started_at_ms:1,next_attempt_at_ms:null,
   finished_at_ms:exhausted||id==='passed'?2:null,duration_ms:id==='passed'?4000:null,result_rendition_id:id==='passed'?'audio-old':null,
   error_code:exhausted?'QUALITY_EXHAUSTED':null,error_message:exhausted?'质量修复已达上限，未发布':null,
   book_id:'book',section_id:id,section_title:title,provider_label:'合成服务甲',model_display_name:'原模型',voice_display_name:'测试音色',batch_id:held?'batch-a':id==='member'?'batch-b':null,chunks_total:2,chunks_done:2,eta_seconds:null,position:null});
  reports[id]={state,model_key:'original',provider_id:'source',reference_voice_id:id==='personal'?reference:null,current_revision,section_revision_id:'rev-'+id,digest:repair?null:'a'.repeat(64),requests:5,windows_done:2,stt_version:6,
   diagnostic:state==='review'?{kind:'gap',start_utf16:48,end_utf16:50,start_char:47,end_char:49,left:2,right:3}:null,
   recovery:{...flags,charges_unknown:true,uncertain:repair,confirmed_start:40,confirmed_defect:'repeat',job_status:status,generation:1,round_limit:3,provider_version:3,extra_tts:2,extra_stt:1,tts_limit:6,stt_limit:9,pending_deletions:0,
    segments:[{start_char:0,end_char:40,rounds:0},{start_char:40,end_char:120,rounds:1}],
    rounds:[{generation:1,start_char:40,digest:'b'.repeat(64),defect:'repeat',strategy:'split',leaves:2,upstream_confirmed:false,seed:null,num_step:null}],leaves:null}};
 }
 if(scenario==='local'||scenario==='local-unknown'){
  const v=reports.review;
  v.source_id='original';
  Object.assign(v.recovery,{generation:0,rounds:[],extra_tts:0,extra_stt:0,
   segments:[{start_char:0,end_char:20,rounds:0,safe_cut:false},{start_char:20,end_char:40,rounds:0,safe_cut:true},{start_char:40,end_char:120,rounds:0,safe_cut:true}]});
 }
 let settings={version:7,enabled:true,generation_quality:true,endpoint_url:'https://stt.invalid/v1/audio/transcriptions',model:'mock',health_status:'ok',segment_max_seconds:30,timeout_seconds:60,has_api_key:false,last_checked_at_ms:null,last_latency_ms:null,last_test_at_ms:null,last_test_result:null};
 const api={async request(path,opts={}){
  const id=opts.pathParams?.id,body=opts.body&&JSON.parse(opts.body);
  calls.push({path,id,body,headers:opts.headers});
  if(path==='/jobs/audio/{id}/check'){
   if(fault==='local-unknown'){fault='';throw new ApiError('network','未收到响应。');}
   return {job_id:'review'};
  }
  if(path==='/admin/stt'){if(body){const {api_key_action,api_key,...values}=body;settings={...settings,...values,version:settings.version+1};}return settings;}
  if(path==='/speech-workflow')return disabledFlow;
  if(path==='/jobs/quality-policy')return {version:settings.version,recipient:settings.enabled&&settings.generation_quality?new URL(settings.endpoint_url).origin:null};
  if(path==='/tts/presets')return {items:[{...preset,id:'same',model_id:'same',is_site_default:false,model_key:'original',name:'原预设'},...empty?[]:[preset]]};
  if(path==='/reference-voices')return {items:[voice]};
  if(path==='/tts/clone-models')return {items:[{...model,model_id:'same',model_key:'original'},{...model,model_id:'wrong',languages:['ja']},{...model,model_id:'offline',online:false},{...model,model_id:'incompatible',incompatible_reference_ids:[reference]},
   {...model,model_id:'too-short',provider_kind:'minimax'},...empty?[]:[model]]};
  if(path==='/audio/{id}/alignment')return {status:'done',granularity:id==='repaired'?'chunk':'word'};
  if(path.endsWith('tts-defaults'))return body?{preset_id:body.preset_id??null,effective_preset_id:body.preset_id??null,
   model_id:body.model_id??preset.model_id,voice_key:body.preset_id?preset.voice_key:null,reference_voice_id:body.reference_voice_id??null,
   options:{},is_explicit:true}:null;
  if(path.endsWith('/generate'))return {...jobs[0],id:'generated',section_id:id,status:'queued',chunks_done:0,chars_done:0,
   quality:opts.headers[header]?{...jobs[0].quality,state:'pending'}:null};
  if(path.endsWith('/generate-batch/preview'))return {will_queue:2,total_chars:160,eta_seconds:null,skipped:0,already_queued:0};
  if(path.endsWith('/generate-batch'))return {batch_id:'batch',queued:2,skipped:0,already_queued:0};
  if(path==='/jobs/{id}/quality'||path==='/jobs/{id}/quality/recovery'){
   const v=reports[id],r=v.recovery;
   const j=jobs.find(item=>item.id===id);
   if(!body)return structuredClone(v);
   const key=opts.headers['Idempotency-Key'];
   if(replay&&replay.key===key)return replay.result;
   const quote=body.action==='quote';
   if(fault==='quote412'&&quote||fault==='412'&&body.action==='regenerate'){
    fault='';
    throw new ApiError('http','声音版本已更新。',412,'VERSION_MISMATCH');
   }
   if(fault==='422'&&!quote){
    fault='';
    v.state=j.quality.state='invalidated';
    r.job_status=j.status='failed';
    throw new ApiError('http','原授权已失效。',422,'VALIDATION_FAILED');
   }
   if(fault==='denied'&&!quote){
    fault='';
    throw new ApiError('http','无权操作。',403);
   }
   if(body.action==='quote')return {status:'quote',quote:'c'.repeat(64),model_key:'new',provider_id:'other',provider_label:'合成服务乙',characters:120,charges_unknown:true,provider_version:9,reference_upload_possible:!!body.choice.reference_voice_id};
   if(body.action==='regenerate')r.replacement='replacement';
   else if(fault==='exhaust'&&body.action==='repair'){
    r.exhausted=true;r.job_status='failed';fault='';
   }
   else{
    r.job_status=['missing','repeat'].includes(body.action)?'failed':'queued';
    r.batch_hold=r.needs_reauthorization=false;
    v.state=({approve:'approved',missing:'missing',repeat:'repeat'})[body.action]??'pending';
   }
   const {batch_hold,needs_reauthorization,exhausted,replacement}=r;
   Object.assign(j.quality,{batch_hold,needs_reauthorization,exhausted,replacement,state:v.state});
   j.status=r.job_status;
   const result=path.endsWith('/quality')?{state:v.state}:replacement?{status:'queued',job_id:replacement}:{status:exhausted?'exhausted':'queued'};
   if(fault==='unknown'){
    fault='';replay={key,result};
    throw new ApiError('network','未收到响应。');
   }
   return result;
  }
  throw Error('Unexpected fixture path '+path);
 }};
 return {api,calls,jobs,reports,voice,model};
}
