import {usePageTrail} from '../../features/navigation/TrailProvider';
import { useEffect,useRef,useState,useSyncExternalStore } from 'react';
import { Button } from '../../ui/Button';
import { Banner } from '../../ui/Banner';
import { Progress } from '../../ui/Progress';
import { ChoiceList } from '../../ui/ChoiceList';
import { Icon } from '../../ui/Icon';
import {ApiError} from '../../api/client';
import {ReplacementDialog,ReplacementNotice} from '../../features/import/ReplacementReview';
import {confirmationFields,folderReplacements} from '../../features/import/replacements';
import { folderPlan,hashFiles } from '../../features/import/folder-plan';
import { uploadRunner,canUpload } from '../../features/import/upload-runner';
import { encodings,importFile,message,navigate,object,string,type Api,type ImportDetail,type ImportFile } from '../../features/import/types';
import { ResumeSelection } from '../../features/import/resume-selection';
import { FolderPicker } from './ImportPlan';
import './ImportReview.css';
export function fileFailure(file:ImportFile){return file.error_code==='INVALID_ENCODING'?'所选编码无法读取这个文件，请选择其他编码':file.error_code==='SECTION_TOO_LARGE'?'每节正文不能超过五十万字':file.error_code==='FILE_TOO_LARGE'?'TXT 文件不能超过 5 MiB':'上传失败，请重新选择文件夹后重试。';}
export function ImportReview({api,params}:{api:Api;params:Record<string,string>}){
 const id=params.id;const snapshot=useSyncExternalStore(uploadRunner.subscribe,uploadRunner.getSnapshot);
 const value=uploadRunner.current(api)?snapshot.imports.get(id):undefined,[loading,setLoading]=useState(!value),[error,setError]=useState(''),[busy,setBusy]=useState(false),[mismatches,setMismatches]=useState<ImportFile[]>([]),[extra,setExtra]=useState<string[]>([]);
 const [targetTitle,setTargetTitle]=useState<string|undefined>();
 const [review,setReview]=useState<{id:string;skipped:number;items:ReturnType<typeof folderReplacements>}|null>(null);
 useEffect(()=>{setTargetTitle(undefined);if(!value?.target_book_id)return;let current=true;void api.request('/books/{id}',{pathParams:{id:value.target_book_id}}).then(object).then(b=>{if(current)setTargetTitle(string(b.title));}).catch(()=>{});return()=>{current=false;};},[api,value?.target_book_id]);
 usePageTrail({targetBookId:value?.target_book_id??undefined,bookTitle:targetTitle});
 const selection=useRef(new ResumeSelection(uploadRunner)),alive=useRef(true),submission=useRef<{body:string;key:string}|null>(null);
 useEffect(()=>()=>{alive.current=false;selection.current.cancel();},[]);
 useEffect(()=>{let current=true;const scope=uploadRunner.scope(api);void uploadRunner.refresh(id,scope).catch(e=>{if(current&&uploadRunner.valid(scope))setError(message(e));}).finally(()=>{if(current&&uploadRunner.valid(scope))setLoading(false);});return()=>{current=false;};},[api,id]);
 async function select(files:File[]){if(!value)return;const scope=uploadRunner.scope(api);setBusy(true);setError('');setMismatches([]);setExtra([]);try{if(await selection.current.prepare(value,files,api)){setMismatches(selection.current.mismatches);setExtra(selection.current.extra);}}catch(e){if(alive.current&&uploadRunner.valid(scope))setError(message(e));}finally{if(alive.current&&uploadRunner.valid(scope))setBusy(selection.current.busy);}}
 async function encoding(file:ImportFile,encoding:string){const scope=uploadRunner.scope(api);setBusy(true);setError('');try{const result=importFile(await api.request('/imports/{id}/files/{idx}',{method:'PATCH',pathParams:{id,idx:String(file.idx)},headers:{'Content-Type':'application/json'},body:JSON.stringify({encoding})}));if(!alive.current||!uploadRunner.valid(scope))return;void result;await uploadRunner.refresh(id,scope);}catch(e){if(alive.current&&uploadRunner.valid(scope))setError(message(e));}finally{if(alive.current&&uploadRunner.valid(scope))setBusy(false);}}
 const replacements=value?.status==='uploading'?folderReplacements(value.files):[];
 async function commit(skip_failed:boolean,confirmed?:ReturnType<typeof folderReplacements>){
  if(!value||value.status!=='uploading'||busy)return;
  if(replacements.length&&!confirmed){
   setReview({id,skipped:skip_failed?value.files.length-value.counts.ready:0,items:replacements});
   return;
  }
  setReview(null);
  const scope=uploadRunner.scope(api);setBusy(true);setError('');try{
  let target_book_version:number|undefined;
  if(value.target_book_id){const b=object(await api.request('/books/{id}',{pathParams:{id:value.target_book_id}}));if(typeof b.version!=='number')throw new Error('书的版本无效。');target_book_version=b.version;}
  const body=JSON.stringify({skip_failed,...target_book_version!==undefined?{target_book_version}:{},...confirmationFields(confirmed??[])});
  if(submission.current?.body!==body)submission.current={body,key:crypto.randomUUID()};
  const book=object(await api.request('/imports/{id}/commit',{method:'POST',pathParams:{id},headers:{'Content-Type':'application/json','Idempotency-Key':submission.current.key},body}));
  const committed_book_id=string(book.id);if(!alive.current||!uploadRunner.valid(scope))return;uploadRunner.set({...value,status:'committed',committed_book_id},scope);navigate(`/books/${committed_book_id}`);
 }catch(e){
  if(alive.current&&uploadRunner.valid(scope)){
   setError(message(e));
   if(e instanceof ApiError&&e.code==='IMPORT_REPLACEMENTS_UNCONFIRMED'){
    await uploadRunner.refresh(id,scope).catch(()=>{if(alive.current&&uploadRunner.valid(scope))setError('无法更新符号替换清单，请刷新页面后重试。');});
   }
  }
 }finally{if(alive.current&&uploadRunner.valid(scope))setBusy(false);}}
 if(loading)return <p role="status">正在加载…</p>;
 if(!value)return <Banner kind="warn">{error||'找不到请求的内容。'}<Button onClick={()=>{setLoading(true);void uploadRunner.refresh(id).catch(e=>setError(message(e))).finally(()=>setLoading(false));}}>重试</Button></Banner>;
 const total=value.files.length,done=value.files.filter(f=>f.status==='ready'||f.status==='needs_encoding').length,notReady=total-value.counts.ready;
 return <div className="import-review">{value.status==='committed'&&value.committed_book_id&&<Banner>导入已完成。<a href={`/books/${value.committed_book_id}`}>打开导入的书</a></Banner>}{error&&<Banner kind="warn">{error}</Banner>}
 {review?.id===id&&value.status==='uploading'&&<ReplacementDialog items={review.items} skipped={review.skipped} onClose={()=>setReview(null)} onConfirm={()=>void commit(review.skipped>0,review.items)}/>}
 <section className="p0-card"><div className="import-upload-heading"><h2>上传</h2><span className="num">{done} / {total} 个文件</span></div><Progress value={done/Math.max(1,total)*100} label="上传进度"/><p>已完成 {value.counts.ready} 个，{value.counts.needs_encoding} 个需要你选择编码，{value.counts.pending} 个正在上传。</p>{value.status==='uploading'&&value.counts.pending+value.counts.failed>0&&snapshot.active===0&&<FolderPicker label="重新选择文件夹" disabled={busy} onFiles={files=>void select(files)}/>}</section>
 {(notReady>0||mismatches.length>0||extra.length>0)&&<section className="p0-card"><h2>需要处理</h2><p>自动识别不可靠时，请看预览选一个读起来正常的编码。</p><ol className="p0-importtree">{value.files.filter(f=>f.status!=='ready').map(f=><li key={f.idx}><div className={`p0-irow import-issue${f.status==='failed'||snapshot.errors.has(`${id}:${f.idx}`)||mismatches.some(m=>m.idx===f.idx)?' failure':''}`}><span className="serif">{value.chapters.find(c=>c.idx===f.chapter_idx)?.title} › {f.title}</span><span className="p0-stat warn">{f.status==='needs_encoding'?'需要选择编码':f.error_code==='CONTENT_MISMATCH'||mismatches.some(m=>m.idx===f.idx)?'上传失败　内容与选择的文件不一致':snapshot.errors.get(`${id}:${f.idx}`)??(f.status==='failed'?fileFailure(f):'等待上传')}</span>{f.status!=='needs_encoding'&&<Button className="p0-small" disabled={busy||value.status!=='uploading'||!canUpload(f)||!selection.current.canSend(f.idx)} title={!canUpload(f)?'请跳过这个文件，之后再单独添加':!selection.current.matches.has(f.idx)?'请重新选择同一个文件夹':undefined} onClick={()=>selection.current.send(value,f.idx)}>重试</Button>}</div>{(f.status==='needs_encoding'||f.status==='failed'&&f.error_code==='INVALID_ENCODING')&&<><span id={`encoding-${f.idx}`} className="import-sr">{f.title} 的编码</span><ChoiceList labelId={`encoding-${f.idx}`} value="" disabled={busy||value.status!=='uploading'} onChange={enc=>void encoding(f,enc)} choices={(f.candidates.length?f.candidates:encodings.map(encoding=>({encoding,preview:'',replacement_count:0}))).map(c=>({value:c.encoding,label:c.encoding==='gb18030'?'GB18030':c.encoding==='big5'?'Big5':c.encoding.toUpperCase(),help:`${c.preview}${c.replacement_count?`（${c.replacement_count} 处无法识别）`:''}`}))}/></>}</li>)}</ol>{extra.length>0&&<Banner kind="warn">内容与选择的文件不一致<ul>{extra.map(path=><li key={path}>{path}</li>)}</ul></Banner>}{(mismatches.length>0||extra.length>0)&&<Button disabled={busy||!value.files.some(f=>canUpload(f)&&selection.current.matches.has(f.idx))} onClick={()=>{selection.current.confirm(value);setMismatches([]);setExtra([]);}}>继续上传匹配的文件</Button>}</section>}
 <ReplacementNotice items={replacements}/>
 <section className="p0-card"><h2>已就绪</h2><ol className="p0-importtree">{value.chapters.map(c=>{const files=value.files.filter(f=>f.chapter_idx===c.idx),ready=files.filter(f=>f.status==='ready');return <li key={c.idx}><div className="p0-irow import-ready"><span className="serif">{c.title}</span><span className="meta">{ready.length} 节　{ready.reduce((n,f)=>n+(f.char_count??0),0).toLocaleString()} 字</span><span className={`p0-stat ${ready.length===files.length?'ok':'warn'}`}>{ready.length===files.length?<><Icon name="check"/> 就绪</>:`${files.length-ready.length} 个未就绪`}</span></div></li>;})}</ol></section>
 {value.status==='uploading'&&<div className="p0-savebar" role="region" aria-label="导入操作"><span className="grow" role="status">{notReady?`还有 ${notReady} 个文件没有就绪`:'全部文件已就绪'}<small>{notReady?'可以跳过它们先完成导入，之后再单独添加。':'可以完成导入。'}</small></span>{notReady>0&&<Button disabled={busy||snapshot.active>0} title={snapshot.active?'请等待当前上传完成':undefined} onClick={()=>void commit(true)}>跳过未就绪的文件</Button>}<Button variant="primary" disabled={busy||notReady>0} title={notReady?'请处理未就绪的文件，或选择跳过':undefined} onClick={()=>void commit(false)}>{busy?'正在处理…':'完成导入'}</Button></div>}
 </div>;
}
