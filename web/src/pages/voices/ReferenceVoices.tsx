import {Signal} from '../../ui/Signal';
import {useEffect,useRef,useState,type FormEvent} from 'react';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {AudioDownload} from '../../ui/AudioDownload';
import {Sheet} from '../../ui/Sheet';
import {Banner} from '../../ui/Banner';
import {Icon} from '../../ui/Icon';
import {Tag} from '../../ui/Tag';
import {StatusChip} from '../../ui/StatusChip';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {ActionMenu} from '../../ui/ActionMenu';
import {json,message,type Api} from '../../features/library/data';
import {LANGUAGES,durationLabel,languageLabel,sizeLabel,sttAvailabilityView,transcriptView,referenceVoicesView,type ReferenceVoice} from '../../features/voices/data';
import {useReferenceVoices} from '../../features/voices/useReferenceVoices';
import {VoicePreviewButton} from '../../features/voices/VoicePreviewButton';
import {DemoNotice,useDemo} from '../../features/tts/DemoProvider';
import './ReferenceVoices.css';

const MAX_UPLOAD_BYTES=50*1024*1024;
type Uploading={file:File|null;name:string;language:string;transcript:string}|null;
type Editing={voice:ReferenceVoice;name:string;language:string;transcript:string}|null;

/** 单张声音卡片。试听时通过 `playing` 类高亮整张卡片。 */
function VoiceCard({voice,busy,onEdit,onDelete}:{voice:ReferenceVoice;busy:boolean;onEdit:(voice:ReferenceVoice,transcribe:boolean)=>void;onDelete:(voice:ReferenceVoice)=>void}){
 const preview=useDemo();
 return <li className={`rv-card rv-vcard${preview.playing===voice.id?' playing':''}`}>
  <VoicePreviewButton voice={voice}/>
  <div className="rv-vbody">
   <div className="rv-vtitle"><b>{voice.name}</b><Tag>{languageLabel(voice.language)}</Tag><StatusChip kind={voice.minimax_eligible?'ok':''}>{voice.minimax_eligible?'全渠道可用':'仅 VoiceStudio（< 10 秒）'}</StatusChip></div>
   <div className="rv-vmeta"><span>{durationLabel(voice.duration_ms)}（WAV · {sizeLabel(voice.byte_size)}）</span>{voice.has_transcript?<span>已配参考文本（{Array.from(voice.transcript).length} 字）</span>:<span className="rv-warn">尚未填写参考文本</span>}{voice.default_book_count>0&&<span>{voice.default_book_count} 本书默认使用</span>}</div>
   {voice.has_transcript?<p className="rv-vtext">「{voice.transcript}」</p>:<p className="rv-vtext missing">未填写参考文本。补充与录音逐字一致的文本后，克隆稳定度会显著提升。</p>}
  </div>
  <div className="rv-vops">
   <AudioDownload id={voice.id} label={voice.name} src={voice.audio_url} extension="wav"/>
   <Button className="p0-small" onClick={()=>onEdit(voice,!voice.has_transcript)}>{voice.has_transcript?'编辑与转写':'自动转写'}</Button>
   <ActionMenu label={`${voice.name} 的更多操作`} disabled={busy}><Button onClick={()=>onDelete(voice)}>删除</Button></ActionMenu>
  </div>
 </li>;
}

export function ReferenceVoices({api}:{api:Api}){
 const voices=useReferenceVoices(api);
 const [busy,setBusy]=useState(false);
 const [uploading,setUploading]=useState<Uploading|null>(null),[uploadError,setUploadError]=useState('');
 const [editing,setEditing]=useState<Editing|null>(null),[editError,setEditError]=useState(''),[editConfirm,setEditConfirm]=useState(false),[autoTranscribe,setAutoTranscribe]=useState(false);
 const [deleting,setDeleting]=useState<ReferenceVoice|null>(null),[conflict,setConflict]=useState<{voice:ReferenceVoice;jobs:number}|null>(null);
 const [deleteError,setDeleteError]=useState('');
 const [transcribeBusy,setTranscribeBusy]=useState(false),[transcribeNote,setTranscribeNote]=useState(''),[transcribeError,setTranscribeError]=useState('');
 const [sttAvailable,setSttAvailable]=useState<boolean|null>(null);
 const fileInput=useRef<HTMLInputElement>(null),alive=useRef(true),saving=useRef(false);
 // An in-flight transcription is bound to its target voice and aborted when
 // the drawer closes or switches, so a late response can never land in another
 // voice's editor.
 const transcribeAbort=useRef<AbortController|null>(null),transcribeTarget=useRef<string|null>(null);
 useEffect(()=>{alive.current=true;return()=>{alive.current=false;transcribeAbort.current?.abort();};},[]);
 useEffect(()=>{
  const abort=new AbortController();
  api.request('/reference-voices/transcribe-availability',{signal:abort.signal})
   .then(value=>{if(!abort.signal.aborted)setSttAvailable(sttAvailabilityView(value));})
   .catch(()=>{if(!abort.signal.aborted)setSttAvailable(false);});
  return()=>abort.abort();
 },[api]);

 function abortTranscribe(){
  transcribeAbort.current?.abort();
  transcribeAbort.current=null;
  transcribeTarget.current=null;
  if(alive.current)setTranscribeBusy(false);
 }
 function openUpload(){setUploadError('');setUploading({file:null,name:'',language:'zh',transcript:''});}
 function closeUpload(){if(busy)return;setUploading(null);setUploadError('');}
 function pickFile(file:File|null){
  if(!file)return;
  if(file.size>MAX_UPLOAD_BYTES){setUploadError('参考语音不能超过 50 MB。');return;}
  setUploadError('');
  setUploading(current=>{
   if(!current)return current;
   const stem=Array.from(file.name.replace(/\.[^.]+$/,'')||'参考声音').slice(0,40).join('');
   return {...current,file,name:current.name||stem};
  });
 }
 async function submitUpload(e:FormEvent){
  e.preventDefault();
  if(!uploading||busy)return;
  if(!uploading.file){setUploadError('请先选择音频文件（WAV / MP3 / M4A / FLAC）。');return;}
  if(!uploading.name.trim()){setUploadError('请填写声音名称。');return;}
  setBusy(true);setUploadError('');
  const form=new FormData();
  form.set('file',uploading.file);
  form.set('name',uploading.name.trim());
  form.set('language',uploading.language);
  if(uploading.transcript.trim())form.set('transcript',uploading.transcript);
  try{
   await api.request('/reference-voices',{method:'POST',body:form});
   if(!alive.current)return;
   setUploading(null);setUploadError('');await voices.reload();
  }catch(e){if(alive.current)setUploadError(message(e));}
  finally{if(alive.current)setBusy(false);}
 }
 function openEdit(voice:ReferenceVoice,transcribe:boolean){
  abortTranscribe();
  setEditError('');setEditConfirm(false);
  setEditing({voice,name:voice.name,language:voice.language,transcript:voice.transcript});
  setTranscribeNote('');setTranscribeError('');
  // While STT is known to be unavailable the drawer opens for manual text
  // instead of failing a transcription the user cannot see succeed.
  setAutoTranscribe(transcribe&&sttAvailable!==false);
 }
 function closeEdit(){if(busy)return;abortTranscribe();setEditing(null);setEditError('');setEditConfirm(false);}
 async function runTranscribe(){
  if(!editing||transcribeBusy)return;
  const targetId=editing.voice.id;
  const abort=new AbortController();
  transcribeAbort.current=abort;transcribeTarget.current=targetId;
  setTranscribeBusy(true);setTranscribeNote('');setTranscribeError('');
  try{
   const draft=transcriptView(await api.request('/reference-voices/{id}/transcribe',{method:'POST',pathParams:{id:targetId},signal:abort.signal}));
   if(!alive.current||abort.signal.aborted||transcribeTarget.current!==targetId)return;
   setEditing(current=>current&&current.voice.id===targetId?{...current,transcript:draft.transcript}:current);
   setTranscribeNote(`已填入转写草稿（耗时 ${(draft.latency_ms/1000).toFixed(2)} 秒）。请边听边核对标点与错别字，点击「保存更改」后才会正式生效。`);
  }catch(e){if(alive.current&&!abort.signal.aborted&&transcribeTarget.current===targetId)setTranscribeError(message(e));}
  finally{if(transcribeAbort.current===abort){transcribeAbort.current=null;if(alive.current)setTranscribeBusy(false);}}
 }
 useEffect(()=>{
  if(editing&&autoTranscribe){setAutoTranscribe(false);void runTranscribe();}
 },[editing,autoTranscribe]);
 const editDirty=!!editing&&(editing.name.trim()!==editing.voice.name||editing.language!==editing.voice.language||editing.transcript!==editing.voice.transcript);
 function requestSaveEdit(e:FormEvent){
  e.preventDefault();
  if(!editing||busy||saving.current||editConfirm)return;
  if(!editDirty){setEditError('没有修改需要保存。');return;}
  setEditError('');setEditConfirm(true);
 }
 async function saveEdit(){
  if(!editing||busy||saving.current)return;
  setEditConfirm(false);
  if(!editDirty){setEditError('没有修改需要保存。');return;}
  if(!editing.name.trim()){setEditError('请填写声音名称。');return;}
  const before=editing;
  saving.current=true;setBusy(true);setEditError('');
  try{
   await api.request('/reference-voices/{id}',{method:'PATCH',pathParams:{id:before.voice.id},...json({name:before.name.trim(),language:before.language,transcript:before.transcript},before.voice.version)});
   if(!alive.current)return;
   setEditing(null);setEditError('');await voices.reload();
  }catch(e){
   if(!alive.current)return;
   if(e instanceof ApiError&&e.status===412){
    // Version conflict: refetch the library so neither the
    // list nor the editor keeps acting on a stale version. Untouched fields
    // adopt the stored row; the user's own edits stay and win on the next
    // save, against the fresh version.
    try{
     const fresh=referenceVoicesView(await api.request('/reference-voices'));
     if(!alive.current)return;
     const current=fresh.items.find(voice=>voice.id===before.voice.id);
     if(!current){
      setEditError('这个参考声音已被删除，请关闭后重新打开。');
     }else{
      // Per-field dirty tracking (F-1): a field the user never edited adopts
      // the freshly fetched server value, so an unedited transcript cannot
      // clobber a concurrent server change with the stale value the drawer
      // opened with. Edited fields keep the user's input. The version/ETag
      // always advances to the fetched row so the retry saves against it.
      const nameDirty=before.name!==before.voice.name;
      const languageDirty=before.language!==before.voice.language;
      const transcriptDirty=before.transcript!==before.voice.transcript;
      const anyDirty=nameDirty||languageDirty||transcriptDirty;
      setEditing(c=>c&&c.voice.id===current.id?{...c,voice:current,name:nameDirty?c.name:current.name,language:languageDirty?c.language:current.language,transcript:transcriptDirty?c.transcript:current.transcript}:c);
      setEditError(anyDirty?'这个参考声音已在别处更新；未编辑的字段已同步为最新内容，你的修改已保留，请核对后保存。':'这个参考声音已在别处更新，已载入最新内容，可重新保存。');
     }
    }catch{
     if(alive.current)setEditError(message(e));
    }finally{
     voices.reload();
    }
    return;
   }
   setEditError(message(e));
  }finally{
   saving.current=false;
   if(alive.current)setBusy(false);
  }
 }
 async function confirmDelete(force:boolean){
  const target=conflict?.voice??deleting;
  if(!target||busy)return;
  setBusy(true);setDeleteError('');
  try{
   await api.request('/reference-voices/{id}',{method:'DELETE',pathParams:{id:target.id},...(force?{query:{force:'true'}}:{})});
   if(!alive.current)return;
   setDeleting(null);setConflict(null);await voices.reload();
  }catch(e){
   if(!alive.current)return;
   if(e instanceof ApiError&&e.code==='REFERENCE_VOICE_IN_USE'){setConflict({voice:target,jobs:e.affectedJobs??0});setDeleteError('');}
   else setDeleteError(message(e));
  }finally{if(alive.current)setBusy(false);}
 }
 const items=voices.items;
 const empty=!busy&&items!==null&&!items.length;
 const deletingVoice=conflict?.voice??deleting;
 return <div className={`voices-page ${empty?'voices-empty':''}`}>
  <header className="rv-header">
   <div><h1 className="sr">参考声音</h1>
    <p className="rv-description">参考声音仅归当前账号私有，保存在听书架本地卷并随全站备份恢复。生成时选择「我的参考声音」，再选择管理员开放的模型和录音。Speech Factory 需要 3–30 秒的中文录音和与录音一致的逐字稿。建议先试一句完整的话，Breeze TTS 2 用 5–8 秒，Qwen 和 Cosy 用 3–5 秒。</p></div>
   <Button variant="primary" onClick={openUpload} aria-label="上传参考声音" title="上传参考声音"><Icon name="plus"/><span className="rv-upload-label">上传参考声音</span></Button>
  </header>
  <DemoNotice/>
  {voices.error&&<Banner kind="warn">{voices.error}<Button onClick={voices.reload}>重新读取</Button></Banner>}
  {!items&&!voices.error?<p role="status">正在读取参考声音…</p>
  :empty?<section className="rv-card"><Signal icon="wave"/><h2>添加第一段声音</h2><p>上传一段 3–30 秒的清晰单人干声（MiniMax 云端克隆需 10 秒以上），即可用喜欢的声线朗读整本书。</p><p className="rv-muted">支持 WAV / MP3 / M4A / FLAC，最大 50 MB；服务端会统一转存为单声道 WAV。</p><div className="rv-empty-actions"><Button variant="primary" onClick={openUpload}>上传第一条参考声音</Button></div></section>
  :items&&<ul className="rv-list" aria-label="我的参考声音列表" aria-busy={busy}>
   {items.map(voice=><VoiceCard key={voice.id} voice={voice} busy={busy} onEdit={openEdit} onDelete={v=>{setDeleteError('');setConflict(null);setDeleting(v);}}/>)}
  </ul>}

  <Sheet open={!!uploading} onClose={closeUpload} closeDisabled={busy} title="上传参考声音">
   {uploading&&<form className="rv-form" onSubmit={submitUpload}>
    {uploadError&&<p className="rv-form-error" role="alert">{uploadError}</p>}
    <div className="rv-file" onDragOver={e=>e.preventDefault()} onDrop={e=>{e.preventDefault();pickFile(e.dataTransfer.files?.[0]??null);}}>
     <input ref={fileInput} type="file" accept=".wav,.mp3,.m4a,.flac,audio/wav,audio/mpeg,audio/mp4,audio/flac,audio/x-m4a" tabIndex={-1} className="rv-file-input" aria-label="选择音频文件" onChange={e=>{pickFile(e.target.files?.[0]??null);e.target.value='';}}/>
     <Button type="button" disabled={busy} onClick={()=>fileInput.current?.click()}><Icon name="plus"/>选择文件</Button>
     <span className="rv-file-name" role="status">{uploading.file?`${uploading.file.name}（${sizeLabel(uploading.file.size)}）`:'选择或拖入音频文件（WAV / MP3 / M4A / FLAC）'}</span>
    </div>
    <p className="rv-muted">建议 10–25 秒无背景音乐的清晰单人语音（上限 50 MB，有效范围 3 秒–5 分钟；MiniMax 云端克隆需 ≥ 10 秒）。Factory 整节生成需要中文、3–30 秒录音和逐字稿，不会自动截取样音。</p>
    <label>声音名称<input data-initial-focus value={uploading.name} maxLength={40} required disabled={busy} onChange={e=>setUploading(c=>c&&({...c,name:e.target.value}))}/></label>
    <label>主要语言<select value={uploading.language} disabled={busy} onChange={e=>setUploading(c=>c&&({...c,language:e.target.value}))}>{LANGUAGES.map(l=><option key={l.value} value={l.value}>{l.label}</option>)}</select></label>
    <label>参考文本（Transcript · 推荐填写）<textarea value={uploading.transcript} maxLength={2000} placeholder="与录音逐字一致的参考文本能让克隆获得最稳定的音色和断句；也可以上传后在编辑抽屉里一键自动转写。" disabled={busy} onChange={e=>setUploading(c=>c&&({...c,transcript:e.target.value}))}/></label>
    <p className="rv-muted">仅保存在你的私有书库账号下。</p>
    <div className="rv-form-actions"><Button variant="primary" type="submit" disabled={busy}>{busy?'正在上传…':'上传参考声音'}</Button><Button disabled={busy} onClick={closeUpload}>关闭</Button></div>
   </form>}
  </Sheet>

  <Sheet open={!!editing} onClose={closeEdit} closeDisabled={busy} title="编辑参考声音" subtitle={editing?.voice.name} subtitleKind="book">
   {editing&&<form className="rv-form" onSubmit={requestSaveEdit}>
    {editError&&<p className="rv-form-error" role="alert">{editError}</p>}
    <label>声音名称<input data-initial-focus value={editing.name} maxLength={40} required disabled={busy} onChange={e=>setEditing(c=>c&&({...c,name:e.target.value}))}/></label>
    <label>主要语言<select value={editing.language} disabled={busy} onChange={e=>setEditing(c=>c&&({...c,language:e.target.value}))}>{LANGUAGES.map(l=><option key={l.value} value={l.value}>{l.label}</option>)}</select></label>
    <div className="rv-transcript-head"><label htmlFor="rv-edit-transcript">参考文本（Transcript）</label><Button className="p0-small" disabled={busy||transcribeBusy||sttAvailable===false} onClick={()=>void runTranscribe()}>{transcribeBusy?'正在转写…':editing.voice.transcript?'重新自动转写':'语音识别自动转写'}</Button></div>
    <textarea id="rv-edit-transcript" value={editing.transcript} maxLength={2000} placeholder="点击右上角「自动转写」，或手动输入这段录音里说出的每一句话…" disabled={busy} onChange={e=>setEditing(c=>c&&({...c,transcript:e.target.value}))}/>
    {sttAvailable===false&&<p className="rv-muted">语音识别暂不可用，可先手动输入参考文本</p>}
    {transcribeNote&&<p className="rv-draft-note" role="status">{transcribeNote}</p>}
    {transcribeError&&<p className="rv-draft-error" role="alert">{transcribeError}</p>}
    <p className="rv-muted">转写只是草稿：关闭本抽屉不会修改已保存的内容，点击「保存更改」后才会更新版本。</p>
    <div className="rv-form-actions"><Button variant="primary" type="submit" disabled={busy||!editDirty} title={!editDirty?'没有修改':undefined}>{busy?'正在保存…':'保存更改'}</Button><Button disabled={busy} onClick={closeEdit}>关闭</Button></div>
   </form>}
  </Sheet>

  <ConfirmDialog open={editConfirm} onClose={()=>setEditConfirm(false)} onConfirm={()=>void saveEdit()} busy={busy} title="保存参考声音修改？" subtitle={editing?.voice.name} label="确认保存">
   <p>保存后会更新参考声音版本：你所有使用它的未完成、可重试以及已生成待入库的 Speech Factory 整节任务会被取消，并安排清理来源副本；其他来源的在途任务也可能因录音内容变化而停止。已入库音频不受影响。</p>
  </ConfirmDialog>

  <ConfirmDialog open={!!deletingVoice} onClose={()=>{if(!busy){setDeleting(null);setConflict(null);setDeleteError('');}}} onConfirm={()=>void confirmDelete(!!conflict)} busy={busy} label={conflict?'强制删除':'删除'} danger
   title={conflict?'仍有任务在使用':'删除参考声音'} subtitle={deletingVoice?.name}>
   {deletingVoice&&<div>
    <p>将删除「{deletingVoice.name}」及其音频文件，此操作不可恢复。</p>
    {deletingVoice.default_book_count>0&&<p>已有 {deletingVoice.default_book_count} 本书将它设为默认；删除后需要重新选择本书默认声音。</p>}
    <p>删除后，使用这个参考声音的 Speech Factory 未完成任务（包括可复用的失败录音和已生成待入库的远端成果）会被取消，并安排清理来源副本；已入库音频不受影响，历史记录保留入队时的声音名称。</p>
    {conflict&&<p>仍有 {conflict.jobs} 个生成任务正在使用这个参考声音。确认强制删除会取消这些任务并清理来源副本，其他来源未完成的生成可能失败。</p>}
    {deleteError&&<p role="alert" className="rv-draft-error">{deleteError}</p>}
   </div>}
  </ConfirmDialog>
 </div>;
}
