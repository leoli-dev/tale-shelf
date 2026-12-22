import type { createApiClient } from '../../api/client';
import type { components } from '../../api/schema';
import {replacementCount} from './replacements.ts';
export type Api=ReturnType<typeof createApiClient>;
export type Encoding=components['schemas']['ImportEncoding'];
export type Candidate=components['schemas']['ImportCandidate'];
export type ImportFile=components['schemas']['ImportFile'];
export type ImportSummary=components['schemas']['ImportSummary'];
export type ImportDetail=components['schemas']['ImportDetail'];
export function object(v:unknown):Record<string,unknown>{if(!v||typeof v!=='object'||Array.isArray(v))throw new Error('服务器返回了无法识别的响应。');return v as Record<string,unknown>;}
export function string(v:unknown):string{if(typeof v!=='string')throw new Error('服务器返回了无法识别的响应。');return v;}
function number(v:unknown):number{if(typeof v!=='number'||!Number.isSafeInteger(v)||v<0)throw new Error('服务器返回了无法识别的响应。');return v;}
export const encodings:Encoding[]=['utf-8','utf-16le','utf-16be','gb18030','big5'];
export function candidates(v:unknown):Candidate[]{if(!Array.isArray(v))throw new Error('服务器返回了无法识别的响应。');return v.map(c=>{const r=object(c);if(!encodings.includes(r.encoding as Encoding))throw new Error('编码无效。');return {encoding:r.encoding as Encoding,preview:string(r.preview),replacement_count:number(r.replacement_count)};});}
export function importFile(v:unknown):ImportFile{
 const r=object(v);
 if(!['pending','ready','needs_encoding','failed'].includes(r.status as string))throw new Error('文件状态无效。');
 if(r.encoding!==null&&!encodings.includes(r.encoding as Encoding))throw new Error('编码无效。');
 const count=r.factory_replacement_count===undefined?0:replacementCount(r.factory_replacement_count);
 const chars=r.char_count===null?null:number(r.char_count);
 if(count&&(r.status!=='ready'||!r.encoding||chars===null||count>chars))throw new Error('符号替换数量与正文不符。');
 return {idx:number(r.idx),chapter_idx:number(r.chapter_idx),position:number(r.position),
  rel_path:string(r.rel_path),title:string(r.title),byte_size:number(r.byte_size),sha256:string(r.sha256),
  status:r.status as ImportFile['status'],encoding:r.encoding as Encoding|null,char_count:chars,
  factory_replacement_count:count,error_code:r.error_code===null?null:string(r.error_code),candidates:candidates(r.candidates)};
}
export function summary(v:unknown):ImportSummary{const r=object(v),c=object(r.counts);if(!['uploading','committed'].includes(r.status as string))throw new Error('导入状态无效。');return {id:string(r.id),status:r.status as ImportSummary['status'],book_title:r.book_title===null?null:string(r.book_title),book_author:string(r.book_author),target_book_id:r.target_book_id===null?null:string(r.target_book_id),committed_book_id:r.committed_book_id===null?null:string(r.committed_book_id),created_at_ms:number(r.created_at_ms),counts:{pending:number(c.pending),ready:number(c.ready),needs_encoding:number(c.needs_encoding),failed:number(c.failed)}};}
export function detail(v:unknown):ImportDetail{const s=summary(v),r=object(v);if(!Array.isArray(r.files)||!Array.isArray(r.chapters))throw new Error('导入目录无效。');return {...s,files:r.files.map(importFile),chapters:r.chapters.map(c=>{const cc=object(c);return {idx:number(cc.idx),title:string(cc.title)};})};}
export async function getDetail(api:Api,id:string):Promise<ImportDetail>{return detail(await api.request('/imports/{id}',{pathParams:{id}}));}
export {navigate} from '../navigation/navigation.ts';
export function message(error:unknown):string{return error instanceof Error?error.message:'请求未完成，请稍后再试。';}
