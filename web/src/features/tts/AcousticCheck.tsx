import {useEffect,useRef,useState} from 'react';
import type {Api} from '../library/data';
import type {Rendition} from './audio-data';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {acousticView,comparisonCopy,labels,type AcousticReport} from './acoustics';

type Props={api:Api;item:Rendition};
export function AcousticCheck({api,item,close}:Props&{close:()=>void}){
 const request=useRef<AbortController|null>(null);
 const [busy,setBusy]=useState(false),[error,setError]=useState('');
 const [report,setReport]=useState<AcousticReport>();
 useEffect(()=>()=>request.current?.abort(),[]);
 function cancel(){request.current?.abort();close()}
 async function run(){
  if(request.current)return;
  const controller=new AbortController();
  request.current=controller;
  setBusy(true);setError('');
  try{
   const data=await api.request('/audio/{id}/acoustics',{method:'POST',pathParams:{id:item.id},
    headers:{'Content-Type':'application/json'},body:JSON.stringify({revision_id:item.revision_id}),signal:controller.signal});
   if(!controller.signal.aborted)setReport(acousticView(data));
  }catch(e){
   if(controller.signal.aborted)return;
   const status=(e as {status?:number})?.status;
   setError(status===429?'已有分析正在进行，请稍后再试。':status===503?'分析超时，请稍后再试。':'无法分析。请确认音频和版本仍可用，旧录音可能缺少校验信息。');
  }finally{request.current=null;if(!controller.signal.aborted)setBusy(false)}
 }
 const tooLong=item.duration_ms>600000;
 return <Sheet open wide sheet title="检查尖音和音色变化" onClose={cancel} className="generate-sheet quality-sheet">
  <div className="body">
   <section>
    <h3>{item.preset_name??item.voice_display_name} · 正文第 {item.revision_number} 版</h3>
    <p>在本地查找持续的尖音和音色突变，标出可试听的时间段。音频不会发给第三方，分析免费，关闭后不保存结果。</p>
    <p>语气和录音环境也会影响结果，请试听确认。此功能无法判断是否漏读。</p>
    {tooLong&&<p role="status">仅支持 10 分钟以内的音频。</p>}
    <div role="status">
     {busy&&'正在分析，最多需要 60 秒…'}
     {report&&<>
      <h3>{report.events.length?'建议听辨的时段':'已分析范围内未触发提示'}</h3>
      <p>全长 {(report.duration_ms/1000).toFixed(2)} 秒，可估计音高的帧占 {report.voiced_percent}%。{comparisonCopy(report)}</p>
      <p>{report.reference==='unavailable'?'无可用的同源参考音，已跳过参考比较。':report.reference==='insufficient'?'参考音中可比语音不足。':report.reference_comparisons?'已与同源参考音比较 '+report.reference_comparisons+' 个片段。':'成品可比语音不足，无法与参考音比较。'}</p>
      <ol>{report.events.map((e,i)=><li key={i}>{(e.start_ms/1000).toFixed(2)}–{(e.end_ms/1000).toFixed(2)} 秒 · {labels[e.kind]}</li>)}</ol>
      {report.truncated&&<p>仅显示 32 条提示。</p>}
     </>}
    </div>
    {error&&<p role="alert">{error}</p>}
   </section>
  </div>
  <div className="foot"><div className="quality-buttons">
   <Button onClick={cancel}>{busy?'取消分析':'关闭'}</Button>
   {!tooLong&&!report&&<Button variant="primary" disabled={busy} onClick={()=>void run()}>开始分析</Button>}
  </div></div>
 </Sheet>;
}
