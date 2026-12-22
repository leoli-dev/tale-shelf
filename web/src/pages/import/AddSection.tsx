import {useSiteStyle} from "../../theme/siteAppearance";
import {Segmented} from '../../ui/Segmented';
import {usePageTrail} from '../../features/navigation/TrailProvider';
import {ApiError} from '../../api/client';
import {NotFound} from '../../ui/NotFound';
import { useEffect,useRef,useState } from 'react';
import { saveSections,type Preview } from '../../features/import/save-sections';
import {previewPaste,replacementCount} from '../../features/import/replacements';
import {ReplacementDialog,ReplacementNotice} from '../../features/import/ReplacementReview';
import { Button } from '../../ui/Button';
import { Banner } from '../../ui/Banner';
import { ChoiceList } from '../../ui/ChoiceList';

import { uploadRunner } from '../../features/import/upload-runner';
import { candidates,encodings,message,navigate,object,string,type Api,type Candidate } from '../../features/import/types';
import './AddSection.css';
const encodingLabels:Record<string,string>={'utf-8':'UTF-8','utf-16le':'UTF-16 LE','utf-16be':'UTF-16 BE',gb18030:'GB18030',big5:'Big5'};
export function AddSection({api,params,onNotFound}:{api:Api;params:Record<string,string>;onNotFound?:()=>void}){
 const orbit=useSiteStyle()==="orbit-glass";
 const {bookId,chapterId}=params;
 const [context,setContext]=useState<{book:string;chapter:string;version:number}|null>(null),[error,setError]=useState(''),[missing,setMissing]=useState(false);
 const [mode,setMode]=useState<'txt'|'paste'>(new URLSearchParams(location.search).get('mode')==='paste'?'paste':'txt'),[title,setTitle]=useState(''),[text,setText]=useState(''),[encoding,setEncoding]=useState('auto');
 const [files,setFiles]=useState<File[]>([]),[preview,setPreview]=useState<Preview[]>([]),[choices,setChoices]=useState<Candidate[]>([]),[busy,setBusy]=useState(false);
 const alive=useRef(true),operation=useRef(0);useEffect(()=>()=>{alive.current=false;operation.current++;},[]);
 const [uncertainSave,setUncertainSave]=useState(false);
 const [confirming,setConfirming]=useState(false);
 const saved=useRef(0),fileInput=useRef<HTMLInputElement>(null),selectedEncodings=useRef(new Map<number,string>());
 const [activeFile,setActiveFile]=useState(0);
 async function load(){const serial=++operation.current,scope=uploadRunner.scope(api);if(!uncertainSave)setError('');try{const b=object(await api.request('/books/{id}',{pathParams:{id:bookId}}));if(!Array.isArray(b.chapters))throw new Error('目录无效。');const chapter=b.chapters.map(object).find(c=>c.id===chapterId);if(!chapter||typeof chapter.version!=='number')throw new ApiError('http','找不到这个页面',404);if(!alive.current||serial!==operation.current||!uploadRunner.valid(scope))return;setContext({book:string(b.title),chapter:string(chapter.title),version:chapter.version});}catch(e){if(alive.current&&serial===operation.current&&uploadRunner.valid(scope)){setError(message(e));if(e instanceof ApiError&&e.status===404){setMissing(true);setContext(null);onNotFound?.();}}}}
 useEffect(()=>{void load();},[api,bookId,chapterId]);
 async function prepare(){const serial=++operation.current,scope=uploadRunner.scope(api);const current=()=>alive.current&&serial===operation.current&&uploadRunner.valid(scope);setBusy(true);setError('');setChoices([]);try{
  if(mode==='paste'){if(current())setPreview([{file:null,title,...previewPaste(text),encoding:'utf-8'}]);return;}
  const result:Preview[]=[];if(encoding!=='auto')selectedEncodings.current.set(activeFile,encoding);else selectedEncodings.current.delete(activeFile);
  for(const [idx,file] of files.entries()){
   if(file.size>5*1024*1024)throw new Error('TXT 文件不能超过 5 MiB。');
   const form=new FormData();form.set('file',file);form.set('encoding',selectedEncodings.current.get(idx)??'auto');
   const decoded=object(await api.request('/imports/decode-preview',{method:'POST',body:form}));
   if(!current())return;if(decoded.confident!==true){setActiveFile(idx);setEncoding('auto');setChoices(candidates(decoded.candidates));return;}
   result.push({file,title:idx===0&&title?title:file.name.replace(/\.txt$/i,''),text:string(decoded.text),encoding:string(decoded.encoding),factory_replacement_count:replacementCount(decoded.factory_replacement_count)});
  }
  if(current()){saved.current=0;setPreview(result);}
 }catch(e){if(current())setError(message(e));}finally{if(current())setBusy(false);}}
 const replacements=preview.slice(saved.current).filter(p=>p.factory_replacement_count>0)
  .map(p=>({label:p.title,count:p.factory_replacement_count}));
 async function save(confirmed=false){
  if(!context||busy||uncertainSave)return;
  if(replacements.length&&!confirmed){setConfirming(true);return;}
  setConfirming(false);
  const scope=uploadRunner.scope(api);const current=()=>alive.current&&uploadRunner.valid(scope);setBusy(true);setError('');try{
  await saveSections(api,chapterId,preview,context.version,{get saved(){return saved.current;},set saved(n){saved.current=n;},get locked(){return uncertainSave;},lock(){setUncertainSave(true);}},current,version=>setContext({...context,version}),confirmed);
  if(current())navigate(`/books/${bookId}/chapters/${chapterId}`);
 }catch(e){if(current()){if(e instanceof Error&&e.name==='UnconfirmedSave'){setUncertainSave(true);setError(`已确认保存 ${saved.current} 节。本次保存结果未确认，已暂停保存。`);}else setError(`已保存 ${saved.current} 节。${message(e)}`);}}finally{if(current())setBusy(false);}}
 usePageTrail({bookTitle:context?.book,chapterTitle:context?.chapter});
 if(missing)return <NotFound/>;
 if(!context)return <>{error?<Banner kind="warn">{error}<Button onClick={()=>void load()}>重试</Button></Banner>:<p role="status">正在加载…</p>}</>;
 return <div className="add-section"><div className="add-heading"><div><div className="add-context">{context.book} / {context.chapter}</div><h1 className={orbit&&!preview.length?"sr":undefined}>{preview.length?'确认节正文':'添加一节'}</h1></div><a className="add-close" href={`/books/${bookId}/chapters/${chapterId}`}>关闭</a></div>{error&&<Banner kind="warn">{error}<Button onClick={()=>void load()}>重新加载</Button></Banner>}
 {confirming&&<ReplacementDialog items={replacements} onClose={()=>setConfirming(false)} onConfirm={()=>void save(true)}/>}
 <section className="add-card">{preview.length?<><h2 className="add-preview-title">{preview.length===1?preview[0].title:`共 ${preview.length} 节`}</h2>
 <ReplacementNotice items={replacements}/>
 <p>{replacements.length?'以下为替换后的正文预览。':'全文预览已加载完成。'}</p>
 {preview.map((p,i)=><div key={i}>{preview.length>1&&<h2 className="add-preview-title">{p.title}</h2>}<blockquote>{p.text}</blockquote></div>)}
 <div className="add-tools">
  {!saved.current&&!uncertainSave&&<Button disabled={busy} onClick={()=>{setPreview([]);setError('');}}>返回修改</Button>}
  <Button variant="primary" disabled={busy||uncertainSave} title={uncertainSave?'保存结果未确认':undefined} onClick={()=>void save()}>
   {busy?'正在保存…':replacements.length?'核对符号替换':preview.length===1?'确认保存这一节':`确认保存 ${preview.length-saved.current} 节`}
  </Button>
 </div></>:<>
 <label>节名称<input disabled={busy} type="text" value={title} maxLength={200} onChange={e=>setTitle(e.target.value)}/></label><h2>正文来源</h2><Segmented label="正文来源" value={mode} options={[{value:"txt",label:"上传 TXT",disabled:busy},{value:"paste",label:"粘贴正文",disabled:busy}]} onChange={value=>{setMode(value);setChoices([]);}}/>
 {mode==='txt'?<><label>TXT 文件<span className="add-filepick">{files.length?`更换文件　·　${files.map(f=>f.name).join('、')}`:'选择 TXT 文件'}<input disabled={busy} ref={fileInput} type="file" accept=".txt" multiple onChange={e=>{const selected=Array.from(e.target.files??[]);setFiles(selected);selectedEncodings.current.clear();setActiveFile(0);setEncoding('auto');setTitle(selected[0]?.name.replace(/\.txt$/i,'')??'');setChoices([]);}}/></span></label><label>文件编码<select disabled={busy} aria-label="文件编码" value={encoding} onChange={e=>setEncoding(e.target.value)}><option value="auto">自动识别</option>{encodings.map(e=><option key={e} value={e}>{encodingLabels[e]}</option>)}</select></label>{choices.length>0&&<div><p id="add-encoding">自动识别不可靠时，请看预览选一个读起来正常的编码。</p><ChoiceList labelId="add-encoding" value={encoding} disabled={busy} onChange={setEncoding} choices={choices.map(c=>({value:c.encoding,label:encodingLabels[c.encoding],help:c.preview}))}/></div>}</>:<label>正文<textarea disabled={busy} rows={4} value={text} onChange={e=>setText(e.target.value)}/></label>}
 <Button variant="primary" disabled={busy||!title.trim()||(mode==='txt'&&!files.length)} title={!title.trim()?'请填写节名称':undefined} onClick={()=>void prepare()}>{busy?'正在加载预览…':mode==='txt'&&files.length>1?`预览 ${files.length} 节`:'预览这一节'}</Button></>}</section></div>;
}
