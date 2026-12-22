import {ApiError} from '../../api/client.ts';
import {book,detail,text,type Api,type Book,type Detail,type Text,type Revision} from '../library/data.ts';
export type Snapshot={section:Detail;directory:Book;body:Text};
export type SectionTarget={bookId:string;chapterId:string;id:string};
export async function readSnapshot(api:Api,target:SectionTarget,revision?:string|null,signal?:AbortSignal):Promise<Snapshot>{
 for(let attempt=0;attempt<3;attempt++){
  const [s,b]=await Promise.all([api.request('/sections/{id}',{pathParams:{id:target.id},signal}).then(detail),api.request('/books/{id}',{pathParams:{id:target.bookId},signal}).then(book)]);
  if(s.id!==target.id||s.book_id!==target.bookId||s.chapter_id!==target.chapterId||b.id!==target.bookId)throw new ApiError('http','找不到这个页面',404);
  const chapter=b.chapters.find(c=>c.id===target.chapterId),row=chapter?.sections.find(s=>s.id===target.id);
  if(!chapter||!row){if(attempt<2)continue;throw new ApiError('http','找不到这个页面',404);}
  const ordered=b.chapters.flatMap(c=>c.sections.map(v=>({chapter_id:c.id,section_id:v.id,title:v.title}))),at=ordered.findIndex(v=>v.section_id===target.id);
  const matches=(actual:Detail['prev'],expected:typeof ordered[number]|undefined)=>expected?actual?.section_id===expected.section_id&&actual.chapter_id===expected.chapter_id&&actual.title===expected.title:actual===null;
  if(!matches(s.prev,ordered[at-1])||!matches(s.next,ordered[at+1]))continue;
  const requested=revision??s.current_revision.id;
  const t=text(await api.request('/sections/{id}/text',{pathParams:{id:target.id},query:{revision_id:requested},signal}));
  const latest=detail(await api.request('/sections/{id}',{pathParams:{id:target.id},signal}));
  const neighbors=[s.prev,s.next].filter(Boolean);
  if(latest.book_id!==target.bookId||latest.chapter_id!==target.chapterId)throw new ApiError('http','找不到这个页面',404);
  if(latest.title!==s.title||latest.book_title!==s.book_title||latest.chapter_title!==s.chapter_title||s.book_title!==b.title||s.chapter_title!==chapter.title||row.title!==s.title||latest.version!==s.version||latest.position!==s.position||latest.current_revision.id!==s.current_revision.id||JSON.stringify([latest.prev,latest.next])!==JSON.stringify([s.prev,s.next])||row.version!==s.version||row.position!==s.position||row.revision_number!==s.current_revision.number||!neighbors.every(n=>b.chapters.find(c=>c.id===n!.chapter_id)?.sections.some(v=>v.id===n!.section_id)))continue;
  if(t.revision_id!==requested||(!revision&&(t.number!==s.current_revision.number||t.char_count!==s.current_revision.char_count))||Array.from(t.text).length!==t.char_count)throw new Error('正文版本读取不一致，请重新读取。');
  return{section:s,directory:b,body:t};
 }
 throw new Error('正文已在别处更新，请重新读取。');
}
// Match the existing server revision semantics once; retain raw textarea text
// separately so later local edits are not mistaken for normalization changes.
export function normalizeRevisionText(value:string){return value.replace(/^\uFEFF/u,'').replace(/\r\n?/g,'\n');}
export type SubmittedWrite={kind:'edit'|'restore';baseId:string;baseNumber:number;text:string;draftText?:string;sourceId?:string;sourceNumber?:number};
/** 比较并交换写入成功时只会产生 `baseNumber+1`，应检查该不可变版本。 */
export async function reconcile(api:Api,target:SectionTarget,submitted:SubmittedWrite,signal?:AbortSignal){
 const current=await readSnapshot(api,target,null,signal);
 if(current.section.current_revision.number<=submitted.baseNumber)return{state:'unknown' as const,current};
 let cursor:string|undefined;let candidate:Revision|undefined;
 do{const page=await api.request('/sections/{id}/revisions',{pathParams:{id:target.id},query:{limit:'100',...(cursor?{cursor}:{})},signal}) as {items:Revision[];next_cursor:string|null};if(!Array.isArray(page.items))throw new Error('历史读取失败，请重新读取。');candidate=page.items.find(v=>v.number===submitted.baseNumber+1);cursor=page.next_cursor??undefined;if(candidate)break;}while(cursor);
 if(!candidate)throw new Error('无法确认保存结果，请重新读取。');
 const candidateBody=text(await api.request('/sections/{id}/text',{pathParams:{id:target.id},query:{revision_id:candidate.id},signal}));
 if(candidateBody.revision_id!==candidate.id||candidateBody.number!==candidate.number)throw new Error('正文版本读取不一致，请重新读取。');
 const same=candidateBody.text===submitted.text&&candidate.origin===(submitted.kind==='edit'?'edit':'restore')&&(submitted.kind==='edit'||candidate.restored_from_number===submitted.sourceNumber);
 return{state:same?'saved' as const:'conflict' as const,current,candidate,candidateBody};
}
