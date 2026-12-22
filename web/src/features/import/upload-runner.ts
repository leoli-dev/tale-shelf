import { ApiError } from '../../api/client.ts';
import { getDetail,importFile,type Api,type ImportDetail,type ImportFile } from './types.ts';
import type { FolderPlan,PlanFile } from './folder-plan';
type Job={id:string;file:ImportFile;source:File};
export function canUpload(file:ImportFile){return ['pending','failed'].includes(file.status)&&!['SECTION_TOO_LARGE','FILE_TOO_LARGE'].includes(file.error_code??'');}
export type Snapshot={imports:ReadonlyMap<string,ImportDetail>;active:number;errors:ReadonlyMap<string,string>};
export type Admission=Readonly<{actor:string;generation:number}>;
/** 应用级单一上传执行器。替换会话时中止上传并丢弃全部字节。 */
export class UploadRunner {
 private api:Api|null=null;private actor='';private generation=0;private controller=new AbortController();
 private queue:Job[]=[];private active=0;private busy=new Set<string>();private listeners=new Set<()=>void>();
 private imports=new Map<string,ImportDetail>();private errors=new Map<string,string>();
 private changes=new Map<string,number>();private reads=new Map<string,number>();
 private snapshot:Snapshot={imports:this.imports,active:0,errors:this.errors};
 configure(api:Api,actor:string){if(this.api===api&&this.actor===actor)return;if(this.actor===actor&&this.api){this.api=api;this.emit();return;}this.reset();this.api=api;this.actor=actor;this.emit();}
 reset(){this.generation++;this.controller.abort();this.controller=new AbortController();this.api=null;this.actor='';this.queue=[];this.busy.clear();this.active=0;this.imports=new Map();this.errors=new Map();this.changes.clear();this.reads.clear();this.emit();}
 subscribe=(listener:()=>void)=>{this.listeners.add(listener);return ()=>{this.listeners.delete(listener);};};
 getSnapshot=()=>this.snapshot;
 current(api:Api){return this.api===api;}
 scope(api:Api):Admission|undefined{return this.current(api)?{actor:this.actor,generation:this.generation}:undefined;}
 valid(scope:Admission|undefined):scope is Admission{return Boolean(scope&&this.api&&scope.actor===this.actor&&scope.generation===this.generation);}
 private emit(){this.snapshot={imports:new Map(this.imports),active:this.active,errors:new Map(this.errors)};for(const l of this.listeners)l();}
 set(value:ImportDetail,scope:Admission|undefined){if(!this.valid(scope))return false;this.imports.set(value.id,value);this.changes.set(value.id,(this.changes.get(value.id)??0)+1);this.emit();return true;}
 async refresh(id:string,scope=this.api?this.scope(this.api):undefined){const api=this.api;if(!api||!this.valid(scope))return;const change=this.changes.get(id)??0,read=(this.reads.get(id)??0)+1;this.reads.set(id,read);const value=await getDetail(api,id);if(this.valid(scope)&&change===(this.changes.get(id)??0)&&read===this.reads.get(id)){this.set(value,scope);return value;}}
 start(value:ImportDetail,files:Map<number,File>,scope:Admission|undefined){if(!this.valid(scope)||value.status!=='uploading')return false;const current=this.imports.get(value.id)??value;if(current.status!=='uploading')return false;this.set(current,scope);for(const file of current.files){const source=files.get(file.idx),key=`${value.id}:${file.idx}`;if(source&&canUpload(file)&&!this.busy.has(key)){this.busy.add(key);this.queue.push({id:value.id,file,source});}}this.pump();return true;}
 private pump(){while(this.api&&this.active<3&&this.queue.length){const job=this.queue.shift()!;const generation=this.generation;this.active++;this.emit();void this.run(job,this.api,generation,this.controller.signal).finally(()=>{if(generation!==this.generation)return;this.active--;this.busy.delete(`${job.id}:${job.file.idx}`);this.emit();this.pump();if(this.active===0)void this.refresh(job.id).catch(()=>{});});}}
 private async run(job:Job,api:Api,generation:number,signal:AbortSignal){
  const key=`${job.id}:${job.file.idx}`;this.errors.delete(key);
  for(let attempt=0;attempt<=3;attempt++){
   try{const result=importFile(await api.request('/imports/{id}/files/{idx}',{method:'PUT',pathParams:{id:job.id,idx:String(job.file.idx)},headers:{'Content-Type':'application/octet-stream','X-Content-SHA256':job.file.sha256},body:job.source,signal}));
    if(generation!==this.generation)return;const current=this.imports.get(job.id);if(current)this.set({...current,files:current.files.map(f=>f.idx===result.idx?result:f),counts:count(current.files.map(f=>f.idx===result.idx?result:f))},this.scope(this.api!));return;
   }catch(error){if(generation!==this.generation||signal.aborted)return;
    const retry=error instanceof ApiError&&(error.kind==='network'||(error.status??0)>=500||error.status===429);
    if(!retry||attempt===3){this.errors.set(key,error instanceof ApiError&&error.kind==='network'?'无法连接服务器，请检查网络后重试。':error instanceof Error?error.message:'上传失败，请重新选择文件夹后重试。');this.emit();try{await this.refresh(job.id);}catch{/* Preserve last known state and retry action. */}return;}
    await new Promise<void>(resolve=>{const done=()=>{clearTimeout(timer);signal.removeEventListener('abort',done);resolve();};const timer=setTimeout(done,250*2**attempt);signal.addEventListener('abort',done,{once:true});});
   }
  }
 }
}
function count(files:ImportFile[]):ImportDetail['counts']{const counts={pending:0,ready:0,needs_encoding:0,failed:0};for(const f of files)counts[f.status]++;return counts;}
export const uploadRunner=new UploadRunner();
export function resumeMatches(value:ImportDetail,plan:FolderPlan):{matches:Map<number,File>;mismatches:ImportFile[];extra:PlanFile[]}{
 const sources=new Map(plan.chapters.flatMap(c=>c.files).map(f=>[f.rel_path,f]));const matches=new Map<number,File>(),mismatches:ImportFile[]=[];
 for(const file of value.files){const source=sources.get(file.rel_path);if(source&&source.byte_size===file.byte_size&&source.sha256===file.sha256)matches.set(file.idx,source.source);else if(['pending','failed'].includes(file.status))mismatches.push(file);sources.delete(file.rel_path);}
 return {matches,mismatches,extra:[...sources.values()]};
}
