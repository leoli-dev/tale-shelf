import type {components} from '../../api/schema';
import {validStudioPolicy,record,type Model,type Options,type OptionSchema} from './types.ts';
export type Preset=Omit<components['schemas']['Preset'],'options'>&{options:Options};
export type PresetGroup={model_key:string;display_name:string;present:boolean;presets:Preset[]};
function demo(v:unknown){
 if(v===null)return true;
 return record(v)&&['id','model_id','voice_key'].every(k=>typeof v[k]==='string')&&['pending','ready','failed'].includes(String(v.status))&&(v.duration_ms===null||Number.isSafeInteger(v.duration_ms))&&(v.error_message===null||typeof v.error_message==='string')&&(v.file_url===null||v.file_url===`/api/v1/tts/demos/${encodeURIComponent(String(v.id))}/file`)&&record(v.options);
}
export function presetView(v:unknown):Preset{
 if(!record(v)||!validStudioPolicy(v.studio_policy)||!['id','provider_id','model_id','model_key','voice_key','name','note','summary','voice_display_name','model_display_name','provider_label','provider_kind'].every(k=>typeof v[k]==='string')||!['minimax','xai','voicestudio','fake'].includes(String(v.provider_kind))||!['enabled','is_site_default','book_only','available'].every(k=>typeof v[k]==='boolean')||!['version','sort_order'].every(k=>Number.isSafeInteger(v[k]))||Number(v.version)<=0||!record(v.options)||!Object.values(v.options).every(x=>typeof x==='boolean'||typeof x==='string'||typeof x==='number'&&Number.isFinite(x))||!['unknown','ok','offline','auth_failed','error'].includes(String(v.provider_health))||!record(v.capabilities)||!Number.isSafeInteger(v.capabilities.max_input_chars)||!['chars','cjk_double'].includes(String(v.capabilities.count_rule))||!['none','char','sentence'].includes(String(v.capabilities.timestamps))||!Array.isArray(v.capabilities.languages)||!v.capabilities.languages.every(x=>typeof x==='string')||!(v.capabilities.engine_switch_cost_ms===undefined||Number.isSafeInteger(v.capabilities.engine_switch_cost_ms)&&Number(v.capabilities.engine_switch_cost_ms)>=0)||!demo(v.demo))throw Error('预设没有加载出来，请重试。');
 return v as Preset;
}
export function presetGroups(v:unknown):PresetGroup[]{if(!record(v)||!Array.isArray(v.items))throw Error();return v.items.map(g=>{if(!record(g)||typeof g.model_key!=='string'||typeof g.display_name!=='string'||typeof g.present!=='boolean'||!Array.isArray(g.presets))throw Error();return {model_key:g.model_key,display_name:g.display_name,present:g.present,presets:g.presets.map(presetView)};});}
export function schemaDefaults(model:{option_schema:{fields:{key:string;default:unknown}[]}}):Options{return Object.fromEntries(model.option_schema.fields.filter(f=>f.default!==null).map(f=>[f.key,f.default])) as Options;}

export function compatibleVoice(model:Model,voice:string){
 switch(model.studio_policy?.voice){
  case 'fixed':return voice==='default';
  case 'reference':return !['','default','alloy'].includes(voice.trim().toLowerCase());
  default:return true;
 }
}

export function obsoleteFields(model:Model,draft:Options){
 if(!model.studio_policy)return [];
 return Object.keys(draft).filter(key=>{
  const field=model.option_schema.fields.find(f=>f.key===key);
  if(!field)return !(key==='instructions'&&draft[key]===''||key==='speed'&&draft[key]===1);
  return field.type==='enum'&&!field.choices?.some(c=>c.value===draft[key]);
 });
}

// Start a fresh configuration on switch, keeping compatible administrator choices.
export function presetDefaults(kind:string,model:Model):Options {
 if(kind!=='voicestudio')return schemaDefaults(model);
 const values=demoOptions(model.option_schema,model.default_options);
 for(const field of model.option_schema.fields){
  if(field.type==='enum'&&!field.choices?.some(c=>c.value===values[field.key]))values[field.key]=field.default as string;
 }
 return values;
}

export function demoOptions(schema:OptionSchema,defaults:Options):Options {
 const entries=schema.fields.map(f=>[f.key,defaults[f.key]??f.default] as const);
 return Object.fromEntries(entries.filter(([,v])=>v!=null).sort(([a],[b])=>a.localeCompare(b))) as Options;
}

export function presetParameters(schema:OptionSchema,draft:Options){
 const options:Options={}, errors:Record<string,string>={};
 for(const field of schema.fields){
  const {key,min,max}=field;
  const raw=draft[key]??field.default;
  if(field.default===null&&(raw===null||raw===''))continue;
  if(field.type==='integer'||field.type==='number'){
   const n=Number(raw);
   if(field.type==='integer'&&field.default===null&&(!/^\d+$/.test(String(raw))||Object.is(n,-0)||!Number.isSafeInteger(n)||min!==undefined&&n<min||max!==undefined&&n>max)){
    errors[key]=`请输入 ${min} 到 ${max} 之间的整数，或留空。`;
    continue;
   }
   if(typeof raw==='string'&&!raw.trim()||!Number.isFinite(n)){
    errors[key]='请输入有效数字。';
    continue;
   }
   options[key]=n;
  }else options[key]=raw as string|boolean;
 }
 return {options,errors};
}
