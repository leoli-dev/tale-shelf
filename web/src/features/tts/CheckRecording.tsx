import {useRef,useState} from 'react';
import type {Api} from '../library/data';
import type {Rendition} from './audio-data';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {qualityHeaders,useQualityConsent} from './QualityConsent';
import {uncertainWrite} from './preset-selection';

type Props={canCheck:boolean;api:Api;item:Rendition;refresh:()=>void};
export function CheckRecording({api,item:r,close,refresh,canCheck}:Props&{close:()=>void}){
 const [busy,setBusy]=useState(false),[error,setError]=useState('');
 const sending=useRef(false);
 const [pending,setPending]=useState<{key:string;version:number}>();
 const scope=JSON.stringify([r.id,r.revision_id,r.provider_label,r.voice_display_name,r.model_display_name]);
 const consent=useQualityConsent(api,scope,'所选版本',busy||!!pending,canCheck);
 const c=r.media_check,d=c?.diagnostic;
 const result={passed:'未发现漏读或复读',approved:'已人工确认正常',review:'有疑点，建议试听',missing:'已确认漏读',repeat:'已确认复读',pending:'等待检查',reserved:'检查中',invalidated:'记录已失效',unavailable:'检查未完成'};
 async function submit(){
  if(sending.current||(!pending&&!consent.version))return;
  sending.current=true;setBusy(true);setError('');
  const attempt=pending??{key:crypto.randomUUID(),version:consent.version!};
  try{
   await api.request('/jobs/audio/{id}/check',{method:'POST',pathParams:{id:r.id},
    headers:{'Content-Type':'application/json','Idempotency-Key':attempt.key,...qualityHeaders(attempt.version)},
    body:JSON.stringify({revision_id:r.revision_id,confirm_audio_and_charges:true})});
   refresh();close();
  }catch(e){
   if(uncertainWrite(e)){setPending(attempt);setError('结果未确认，请用原授权重试。');}
   else{setPending(undefined);consent.reset();setError('无法提交，请核对已有任务和质检授权。');refresh();}
  }finally{sending.current=false;setBusy(false);}
 }
 return <Sheet open wide sheet title={canCheck?"检查漏读和复读":"朗读检查记录"} onClose={close} closeDisabled={busy} className="generate-sheet quality-sheet">
  <div className="body">
   <section><h3>第 {r.revision_number} 版正文 · {r.preset_name??r.voice_display_name}</h3>
    <p>{r.provider_label} · {r.model_display_name} {r.voice_display_name!==r.preset_name&&r.preset_name&&' · '+r.voice_display_name}</p>
    {c&&<><p>上次检查 · {c.state?result[c.state]:'暂无结果'}</p>
     {d&&<p>首个疑点在 {d.left}–{d.right} 秒，识别结果可能有误。</p>}</>}
    {canCheck&&<>
    <p>将整节录音转成文字，与第 {r.revision_number} 版正文对照。可在生成队列里试听可疑片段，原音频保持不变。</p>
    {r.check_only&&<p role="status">这版音频仅可检查，暂不支持局部修复。</p>}
    {consent.control}
    </>}
   </section>
  </div>
  <div className="foot">{error&&<p role="alert">{error}</p>}
   <div className="quality-buttons"><Button disabled={busy} onClick={close}>关闭</Button>
   {(pending||consent.available)&&<Button variant="primary" disabled={busy||(!pending&&!consent.version)} onClick={()=>void submit()}>{pending?'重试确认':'授权并检查'}</Button>}</div>
  </div>
 </Sheet>;
}
