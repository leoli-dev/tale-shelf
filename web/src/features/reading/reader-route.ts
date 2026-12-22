import {ApiError} from '../../api/client.ts';
import {detail,sectionUrl,type Api} from '../library/data.ts';
import {readSnapshot,type SectionTarget} from '../history/snapshot.ts';

const changing='阅读位置持续变化，请重新读取。';
const recoveryKey='taleshelfReaderRecovery';
const missing=()=>new ApiError('http','找不到这个页面',404);

// Read-only route resolution only. Editing, writes and reconciliation continue to
// call readSnapshot directly and must reject any target/hierarchy mismatch.
export async function readReaderSnapshot(api:Api,target:SectionTarget,revision?:string|null,signal?:AbortSignal){
 let current=target;
 for(let attempt=0;attempt<3;attempt++){
  try{return await readSnapshot(api,current,revision,signal);}
  catch(error){
   if(signal?.aborted||!(error instanceof ApiError&&error.status===404))throw error;
   const section=detail(await api.request('/sections/{id}',{pathParams:{id:target.id},signal}));
   if(section.id!==target.id||section.book_id!==target.bookId)throw missing();
   // An unchanged chapter cannot repair a deleted book/revision/section.
   if(section.chapter_id===current.chapterId)throw error;
   current={...target,chapterId:section.chapter_id};
  }
 }
 throw Error(changing);
}

function stateObject(value:unknown):Record<string,unknown>{return value&&typeof value==='object'&&!Array.isArray(value)?value as Record<string,unknown>:{};}
export function clearReaderRecovery(state:unknown){const next={...stateObject(state)};delete next[recoveryKey];return next;}
export function hasReaderRecovery(state:unknown){return Object.hasOwn(stateObject(state),recoveryKey);}

// The counter belongs to this history entry, so route remounts cannot restart an
// unbounded redirect chain. Preserve every query parameter and router position.
export function readerReplacement(state:unknown,target:SectionTarget,chapterId:string,search:string){
 if(chapterId===target.chapterId)return null;
 const previous=stateObject(stateObject(state)[recoveryKey]),scope=`${target.bookId}/${target.id}`;
 const count=previous.scope===scope&&Number.isSafeInteger(previous.count)&&Number(previous.count)>=0?Number(previous.count):0;
 if(count>=3)throw Error(changing);
 return {url:sectionUrl(target.bookId,chapterId,target.id)+search,state:{...stateObject(state),[recoveryKey]:{scope,count:count+1}}};
}
