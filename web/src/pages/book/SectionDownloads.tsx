import {useEffect,useState} from 'react';
import {Sheet} from '../../ui/Sheet';
import {AudioDownload} from '../../ui/AudioDownload';
import {audioView,type Rendition} from '../../features/tts/audio-data';
import {generatedDate,renditionDuration} from '../../features/tts/audio-presentation';
import type {Api,Section} from '../../features/library/data';

export function SectionDownloads({api,section,close}:{api:Api;section:Section;close:()=>void}){
 const [items,setItems]=useState<Rendition[]>(),[failed,setFailed]=useState(false);
 useEffect(()=>{
  const controller=new AbortController();
  void api.request('/sections/{id}/audio',{pathParams:{id:section.id},signal:controller.signal})
   .then(audioView).then(data=>setItems(data.items)).catch(()=>{if(!controller.signal.aborted)setFailed(true);});
  return ()=>controller.abort();
 },[api,section.id]);
 return <Sheet open title="下载音频" subtitle={section.title} onClose={close}>
  <div className="download-versions">{failed?<p role="alert">读取失败，请重新打开。</p>:!items?<p role="status">正在读取版本…</p>:!items.length?<p>暂无可下载的版本。</p>:items.map(r=>
   <div key={r.id}><span>{r.preset_name??r.voice_display_name} · {r.model_display_name}
    <small>正文 v{r.revision_number} · {renditionDuration(r.duration_ms)} · {generatedDate(r.created_at_ms)}</small></span>
    <AudioDownload id={r.id} label={section.title+'-'+r.voice_display_name} text/>
   </div>)}</div>
 </Sheet>;
}
