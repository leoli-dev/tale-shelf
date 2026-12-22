import type {Defaults} from './audio-data.ts';
import {presetView,type Preset} from './presets.ts';
import {record} from './types.ts';
import {ApiError} from '../../api/client.ts';
import {demoIdentity} from './demo-identity.ts';
export function presetConfiguration(p:Preset|undefined){return p?demoIdentity(p.model_id,p.voice_key,p.options):'';}
export function uncertainWrite(error:unknown){return !(error instanceof ApiError)||error.kind==='network'||error.kind==='invalid-response'||(error.status??0)>=500;}
export function presetsView(value:unknown):Preset[]{
 if(!record(value)||!Array.isArray(value.items))throw Error('预设没有加载出来，请重试。');
 const items=value.items.map(presetView);
 if(items.some(p=>!p.enabled||p.book_only))throw Error("预设没有加载出来，请重试。");
 return items;
}
export function initialPreset(items:Preset[],defaults:Defaults|null){
 const preferred=defaults?.preset_id??defaults?.effective_preset_id;
 const online=items.filter(p=>p.available&&p.provider_health==='ok');
 return online.find(p=>p.id===preferred)?.id??online.find(p=>p.is_site_default)?.id??online[0]?.id??'';
}
