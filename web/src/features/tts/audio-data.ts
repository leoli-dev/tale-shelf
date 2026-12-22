import type {components,paths} from '../../api/schema';
import {record,validStudioPolicy,type Options} from './types.ts';
import {presetView} from "./presets.ts";
import type {Api} from '../library/data';
export type SectionAudio=components['schemas']['SectionAudio'];
export type Rendition=components['schemas']['AudioRendition'];
export type Defaults=components['schemas']['BookTtsDefaults'];
// Compare the complete JSON snapshot, including job progress and optional
// rendition metadata. Object key order is not an audio state change.
export function sameAudioSnapshot(a:unknown,b:unknown):boolean {
 if(a===b)return true;
 if(a===null||b===null||typeof a!=='object'||typeof b!=='object')return false;
 if(Array.isArray(a)!==Array.isArray(b))return false;
 const left=Object.keys(a),right=Object.keys(b);
 return left.length===right.length&&left.every(key=>Object.prototype.hasOwnProperty.call(b,key)&&sameAudioSnapshot((a as Record<string,unknown>)[key],(b as Record<string,unknown>)[key]));
}
export type UserVoice=paths['/admin/tts/models/{id}/voices']['get']['responses'][200]['content']['application/json']['items'][number];
export function audioView(value:unknown):SectionAudio {
 if(!record(value)||!['section_id','current_revision_id'].every(k=>typeof value[k]==='string')||!['selected_rendition_id','effective_rendition_id'].every(k=>value[k]===null||typeof value[k]==='string')||!Array.isArray(value.items)||!Array.isArray(value.active_jobs))throw Error('本节音频没有加载出来，请重试。');
 for(const r of value.items)if(!record(r)||!['id','revision_id','provider_label','model_display_name','voice_display_name'].every(k=>typeof r[k]==='string')||typeof r.is_current_revision!=='boolean'||!record(r.options)||!['revision_number','duration_ms','byte_size','created_at_ms'].every(k=>Number.isSafeInteger(r[k]))||r.file_url!==`/api/v1/audio/${encodeURIComponent(String(r.id))}/file`)throw Error('音频版本没有加载出来，请重试。');
 for(const j of value.active_jobs){
  if(!record(j)||typeof j.id!=='string'||!['queued','running','retry_wait','paused','failed'].includes(String(j.status))||!['voice_display_name','model_display_name'].every(k=>typeof j[k]==='string')||!['chunks_done','chunks_total'].every(k=>Number.isSafeInteger(j[k])))throw Error('生成任务没有加载出来，请重试。');
  if(j.attempt_no!==undefined&&(!Number.isSafeInteger(j.attempt_no)||Number(j.attempt_no)<1))throw Error('生成任务没有加载出来，请重试。');
  if(j.percent!==undefined&&(typeof j.percent!=='number'||!Number.isFinite(j.percent)||j.percent<0||j.percent>100))throw Error('生成任务没有加载出来，请重试。');
  if(j.phase!==undefined&&typeof j.phase!=='string')throw Error('生成任务没有加载出来，请重试。');
  for(const key of ['needs_disposal','unconfirmed','holds_slot'] as const)if(j[key]!==undefined&&typeof j[key]!=='boolean')throw Error('生成任务没有加载出来，请重试。');
 }
 return value as SectionAudio;
}
function nonempty(v:unknown):v is string{return typeof v==='string'&&!!v.trim();}
export function isCloneModel(v:unknown):v is components['schemas']['CloneModel']{
 if(!record(v)||!validStudioPolicy(v.studio_policy)||!Array.isArray(v.languages)||!v.languages.every(nonempty)||!['model_id','model_key','provider_label','provider_kind','model_display_name'].every(k=>nonempty(v[k]))
  ||typeof v.online!=='boolean'||typeof v.requires_transcript!=='boolean'
  ||!Array.isArray(v.incompatible_reference_ids)||!v.incompatible_reference_ids.every(nonempty))return false;
 if(v.default_options!==undefined&&(!record(v.default_options)||!Object.values(v.default_options).every(x=>typeof x==='boolean'||typeof x==='string'||typeof x==='number'&&Number.isFinite(x))))return false;
 return true;
}
export function defaultsView(v:unknown):Defaults|null {if(v===null)return null;if(!record(v)||!(v.model_id===null||typeof v.model_id==='string')||!(v.voice_key===null||typeof v.voice_key==='string')||!record(v.options)||typeof v.is_explicit!=='boolean'||!(v.preset_id===null||typeof v.preset_id==='string')||!(v.effective_preset_id===null||typeof v.effective_preset_id==='string')
 ||(v.reference_voice_id!=null&&!nonempty(v.reference_voice_id))
 ||(v.reference_voice_name!=null&&!nonempty(v.reference_voice_name))
 ||(v.reference_version!=null&&(!Number.isSafeInteger(v.reference_version)||Number(v.reference_version)<1))
 ||(v.clone_model!=null&&(!isCloneModel(v.clone_model)||v.clone_model.model_id!==v.model_id||!v.reference_voice_id)))throw Error('本书默认声音没有加载出来，请重试。');if(v.preset!==undefined&&v.preset!==null&&presetView(v.preset).id!==v.preset_id)throw Error('本书默认声音没有加载出来，请重试。');return v as Defaults;}
export function voicesView(v:unknown):{items:UserVoice[];next_cursor:string|null}{if(!record(v)||!Array.isArray(v.items)||!(v.next_cursor===null||typeof v.next_cursor==='string'))throw Error('声音没有加载出来，请重试。');for(const r of v.items)if(!record(r)||typeof r.voice_key!=='string'||typeof r.display_name!=='string'||!['language','description'].every(k=>r[k]===null||typeof r[k]==='string'))throw Error('声音没有加载出来，请重试。');return v as {items:UserVoice[];next_cursor:string|null};}
export type QuickDefault={defaults:Defaults;model:{model_id:string;display_name:string};voice:{voice_key:string;display_name:string}}|null;
export async function validQuickDefault(_api:Api,d:Defaults|null):Promise<QuickDefault>{
 if(d?.is_explicit!==true)return null;
 if(d.reference_voice_id){
  const m=d.clone_model;
  if(d.preset_id||m?.online!==true||m?.provider_kind==='factory'||!m.model_id||m.model_id!==d.model_id||typeof d.reference_voice_name!=='string'||!d.reference_voice_name||!Number.isSafeInteger(d.reference_version)||Number(d.reference_version)<1)return null;
  return {defaults:d,model:{model_id:m.model_id,display_name:m.model_display_name},voice:{voice_key:d.reference_voice_id,display_name:d.reference_voice_name}};
 }
 if(!d.preset_id)return null;
 const p=d.preset;
 if(!p?.available||p.provider_health!=='ok')return null;
 return {defaults:d,model:{model_id:p.model_id,display_name:p.model_display_name},voice:{voice_key:p.voice_key,display_name:p.voice_display_name}};
}
