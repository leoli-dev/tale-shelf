import { ApiError } from '../../api/client.ts';
import type { Api } from './types.ts';
export type Preview={file:File|null;title:string;text:string;encoding:string;sourceText?:string;factory_replacement_count:number};
export type SaveProgress={saved:number;locked:boolean;lock:()=>void};
class UnconfirmedSave extends Error {constructor(){super('保存结果未确认');this.name='UnconfirmedSave';}}
/** 已发出的创建请求结果未知时不得重放。 */
export async function saveSections(api:Api,chapterId:string,preview:Preview[],initialVersion:number,progress:SaveProgress,current:()=>boolean,onVersion:(version:number)=>void,confirmed=false){
 if(progress.locked)return;
 if(!confirmed&&preview.slice(progress.saved).some(item=>item.factory_replacement_count))throw new Error('请先确认替换正文中的符号。');
 let version=initialVersion;
 for(let idx=progress.saved;idx<preview.length;idx++){
  if(!current())return;
  const item=preview[idx];let body:BodyInit;const headers:Record<string,string>={'If-Match':`"${version}"`};
  const count=item.factory_replacement_count;
  if(item.file){
   const form=new FormData();
   form.set('file',item.file);form.set('title',item.title);form.set('encoding',item.encoding);
   if(count)form.set('confirmed_factory_replacements',String(count));
   body=form;
  }else{
   headers['Content-Type']='application/json';
   body=JSON.stringify({title:item.title,text:item.sourceText??item.text,...(count?{confirmed_factory_replacements:count}:{})});
  }
  try{
   const response=await api.requestWithMeta('/chapters/{chapter_id}/sections',{method:'POST',pathParams:{chapter_id:chapterId},headers,body});
   if(!current())return;
   const section=response.body as Record<string,unknown>|null;
   // The ETag on this route belongs to the chapter, not SectionDetail.version.
   if(!response.etag||!/^"[1-9]\d*"$/.test(response.etag)||!Number.isSafeInteger(Number(response.etag.slice(1,-1)))||!section||typeof section!=='object'||typeof section.id!=='string'||section.chapter_id!==chapterId||typeof section.version!=='number'||!Number.isSafeInteger(section.version)||section.version<1)throw new UnconfirmedSave();
   version=Number(response.etag.slice(1,-1));progress.saved=idx+1;onVersion(version);
  }catch(error){
   if(!current())return;
   if(!(error instanceof ApiError)||error.kind==='network'||error.kind==='invalid-response'||error.status===408||(error.status??0)>=500){progress.lock();throw new UnconfirmedSave();}
   throw error;
  }
 }
}
