import type {components} from '../../api/schema';
import {record} from './types.ts';
export const MAX_BATCH_TX_JOBS=2000;
const count=(n:unknown)=>Number.isSafeInteger(n)&&Number(n)>=0;
const positive=(n:unknown)=>Number.isSafeInteger(n)&&Number(n)>=1;
export function batchChunkCount(willQueue:number){return Math.max(1,Math.ceil(willQueue/MAX_BATCH_TX_JOBS));}
export function batchPreview(value:unknown):components['schemas']['BatchPreview']{
 if(!record(value)||!['will_queue','skipped','already_queued','total_chars'].every(k=>count(value[k]))||!(value.eta_seconds===null||count(value.eta_seconds)))throw Error('批量统计没有加载出来，请重试。');
 return value as components['schemas']['BatchPreview'];
}
export function batchSubmitted(value:unknown):components['schemas']['BatchSubmitted']{
 if(!record(value)||typeof value.batch_id!=='string'||!value.batch_id.trim()||!['queued','skipped','already_queued'].every(k=>count(value[k]))||(value.chunks!==undefined&&!positive(value.chunks)))throw Error('无法确认入队结果，请重试。');
 return value as components['schemas']['BatchSubmitted'];
}
