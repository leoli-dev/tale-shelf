import type {paths} from '../../api/schema';
export type Provider=paths['/admin/tts/providers/{id}']['get']['responses'][200]['content']['application/json'];
export type Kind=paths['/admin/tts/kinds']['get']['responses'][200]['content']['application/json'][number];
export type Model=paths['/admin/tts/providers/{id}/models']['get']['responses'][200]['content']['application/json']['items'][number];
export type Voice=paths['/admin/tts/providers/{id}/voices']['get']['responses'][200]['content']['application/json']['items'][number];
export type OptionSchema=Model['option_schema'];
export type Options=Model['default_options'];
export type Api=import('../../routes').RouteProps['api'];
export function record(value:unknown):value is Record<string,unknown>{return typeof value==='object'&&value!==null&&!Array.isArray(value);}
function failure():never{throw Error('语音来源没有加载出来，请刷新页面重试。');}
export function parseProvider(value:unknown):Provider{
 if(!record(value)||!['id','kind','kind_display_name','label','base_url','health_status'].every(k=>typeof value[k]==='string')||!['fake','minimax','xai','voicestudio','factory'].includes(String(value.kind))||!['unknown','ok','offline','auth_failed','error'].includes(String(value.health_status))||!['enabled','has_secret'].every(k=>typeof value[k]==='boolean')||!['version','max_concurrency','chunk_chars','request_timeout_s','model_count','enabled_model_count'].every(k=>Number.isSafeInteger(value[k]))||!['health_message','catalog_error'].every(k=>value[k]===null||typeof value[k]==='string')||!['health_checked_at_ms','catalog_refreshed_at_ms'].every(k=>value[k]===null||Number.isSafeInteger(value[k]))||!record(value.settings))failure();
 return value as Provider;
}
export function parseItems<T>(value:unknown,parse:(item:unknown)=>T):T[]{if(!record(value)||!Array.isArray(value.items))failure();return value.items.map(parse);}
export function parseSchema(value:unknown):OptionSchema{
 if(!record(value)||!Array.isArray(value.fields))failure();
 for(const field of value.fields){if(!record(field)||typeof field.key!=='string'||typeof field.label!=='string'||!['number','integer','enum','boolean','string'].includes(String(field.type))||!('default'in field))failure();for(const key of ['min','max','step','max_length'])if(field[key]!==undefined&&typeof field[key]!=='number')failure();if(field.type==='enum'&&(!Array.isArray(field.choices)||!field.choices.every(c=>record(c)&&typeof c.value==='string'&&typeof c.label==='string')))failure();}
 return value as OptionSchema;
}
export function validStudioPolicy(p:unknown){
 return p===undefined||record(p)&&typeof p.notice==='string'&&p.upstream_confirmed===false
  &&(p.voice==='fixed'||p.voice==='reference'||p.voice==='any')&&(p.language==='metadata'||p.language==='request');
}
export function parseModel(value:unknown):Model{if(!record(value)||!validStudioPolicy(value.studio_policy)||!['id','provider_id','model_key','display_name'].every(k=>typeof value[k]==='string')||(value.clone_enabled!=null&&typeof value.clone_enabled!=='boolean')||(value.clone_supported!==undefined&&typeof value.clone_supported!=='boolean')||typeof value.enabled!=='boolean'||typeof value.present!=='boolean'||!Number.isSafeInteger(value.sort_order)||(value.default_voice_key!==null&&typeof value.default_voice_key!=='string')||!record(value.default_options)||!record(value.capabilities))failure();parseSchema(value.option_schema);return value as Model;}
export function parseVoice(value:unknown):Voice{if(!record(value)||!['id','provider_id','model_key','voice_key','display_name','kind'].every(k=>typeof value[k]==='string')||!['builtin','cloned','designed','profile','manual'].includes(String(value.kind))||typeof value.present!=='boolean'||!['language','gender','description'].every(k=>value[k]===null||typeof value[k]==='string'))failure();return value as Voice;}
export function parseKinds(value:unknown):Kind[]{if(!Array.isArray(value))failure();return value.map(k=>{if(!record(k)||!['fake','minimax','xai','voicestudio','factory'].includes(String(k.kind))||typeof k.display_name!=='string'||typeof k.default_base_url!=='string'||typeof k.needs_secret!=='boolean'||typeof k.allow_http!=='boolean'||!['default_max_concurrency','default_chunk_chars','max_chunk_chars','default_timeout_s'].every(key=>Number.isSafeInteger(k[key])))failure();parseSchema(k.settings_schema);return k as Kind;});}
export const healthText={unknown:'未检查',ok:'在线',offline:'离线',auth_failed:'密钥无效',error:'出错'} as const;
export function relative(time:number|null){if(time===null)return '尚未';const minutes=Math.max(0,Math.floor((Date.now()-time)/60000));return minutes<1?'刚刚':minutes<60?`${minutes} 分钟前`:minutes<1440?`${Math.floor(minutes/60)} 小时前`:`${Math.floor(minutes/1440)} 天前`;}
export function optionSummary(schema:OptionSchema,options:Options){return schema.fields.filter(f=>f.default!==null||options[f.key]!=null).map(f=>{const v=options[f.key]??f.default;return `${f.label} ${f.type==='enum'?f.choices?.find(c=>c.value===v)?.label??String(v):f.type==='boolean'?v?'开启':'关闭':f.type==='number'&&typeof v==='number'?v.toFixed(2).replace(/0$/,''):String(v)}`;}).join('　');}
