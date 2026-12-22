import type {components} from '../../api/schema';
import {record} from '../tts/types.ts';
export type Progress=components['schemas']['PlaybackProgress'];
const timestamp=(v:unknown)=>Number.isSafeInteger(v)&&Number(v)>=0&&Number(v)<=Number.MAX_SAFE_INTEGER;
export function progressItems(value:unknown,id:string):Progress[]{
 if(!record(value)||!Array.isArray(value.items)||value.items.length>1||!value.items.every(p=>record(p)&&p.rendition_id===id&&timestamp(p.client_ts_ms)&&timestamp(p.position_ms)&&timestamp(p.duration_ms)&&Number(p.duration_ms)>0&&Number(p.position_ms)<=Number(p.duration_ms)&&typeof p.completed==='boolean'))throw Error('收听位置读取失败，请重试。');
 return value.items as Progress[];
}
export function listeningView(value:unknown):components['schemas']['ListeningState']{
 if(!record(value)||typeof value.section_id!=='string'||typeof value.rendition_id!=='string'||!timestamp(value.position_ms)||!timestamp(value.client_ts_ms))throw Error('收听位置读取失败，请重试。');
 return value as components['schemas']['ListeningState'];
}
