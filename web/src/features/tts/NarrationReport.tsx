import {useEffect,useRef,useState} from 'react';
import type {components} from '../../api/schema';
import {json,message,type Api} from '../library/data';
import {Banner} from '../../ui/Banner';
import {Button} from '../../ui/Button';
import {Sheet} from '../../ui/Sheet';
import {ReviewAudio} from './ReviewAudio';
import {Activity,RequestCounts,validActivity,type Resolution} from './NarrationActivity';
import {partNumbers} from './part-numbers';
import './AutomaticNarration.css';

type Report=components['schemas']['NarrationReport'];
type State=Report['summary'];
const names:Record<State['phase'],string>={
  reading:'正在规划朗读',annotation:'正在注音',tone:'发音与声调检测',analysis:'综合分析',generating:'正在合成',asr:'独立听写',listen:'核对读音与停顿',
  synthesis:'局部重读',second:'分句重读',ab:'盲听第一遍',ba:'交换顺序复听',review:'待试听复核',finishing:'自动择优',merging:'正在合并音频',complete:'完成'
};
export const issues:Record<NonNullable<State['issue']>,string>={
  missing:'疑似漏读',repeat:'疑似复读或添字',substitution:'疑似错字',pronunciation:'读音存疑',
  phrasing:'断句存疑',prosody:'语速或语气存疑',noise:'杂音',signal:'声音异常',uncertain:'判断不一致'
};
export const readings:Record<NonNullable<Report['choices'][number]['reading_method']>,string>={
  cosy:'原生注音',cosy_without_hints:'未用 AI 注音',qwen_retake:'带调拼音',qwen_homophone:'同音同调字',qwen_particle:'轻声替读'
};
const integer=(v:number,limit=Number.MAX_SAFE_INTEGER)=>Number.isSafeInteger(v)&&v>=0&&v<=limit;
function parse(raw:unknown){
  const data=raw as Report;
  const s=data?.summary, r=data?.review;
  if(!s||!Object.hasOwn(names,s.phase)||!integer(data.total)||!integer(s.checked,data.total)
    ||!integer(s.replaced,s.checked)||!integer(s.readings,32)||!integer(s.repair_limit,6)
    ||!integer(s.extra_tts,s.repair_limit)||!integer(s.requests)||data.next!=null&&(!integer(data.next,s.checked)||!data.next)
    ||!integer(s.finish_tts??0,2*s.checked)||!validActivity(data)
    ||data.listen_pending!==undefined&&(!Array.isArray(data.listen_pending)||data.listen_pending.length>Math.min(128,s.checked)||
      new Set(data.listen_pending.map(x=>x.part)).size!==data.listen_pending.length||
      data.listen_pending.some(x=>!integer(x.part,s.checked)||!x.part||!['blocked','undecided','unavailable','interrupted'].includes(x.outcome)))
    ||[data.tone_notes,data.astra_parts].some(parts=>parts!==undefined&&(!Array.isArray(parts)||parts.length>Math.min(128,s.checked)
      ||new Set(parts).size!==parts.length||parts.some(n=>!integer(n,s.checked)||!n)))
    ||!Array.isArray(data.choices)||data.choices.length>Math.min(128,s.checked)
    ||data.choices.some(c=>!integer(c.part,s.checked)||!c.part||!integer(c.attempt,5)||typeof c.manual!=='boolean'
      ||c.finish!=null&&(!['only','local_match','best','text','text_fallback'].includes(c.finish)||c.manual||data.astra_parts?.includes(c.part))
      ||typeof c.split!=='boolean'||(c.reading_method!=null&&!Object.hasOwn(readings,c.reading_method))
      ||!Object.hasOwn(issues,c.issue??'')||c.seed!==null&&!integer(c.seed,2147483647))
    ||r!==null&&(!r||s.phase!=='review'||!integer(r.part,data.total)||r.part!==s.checked+1||
      typeof r.passage!=='string'||!r.passage||typeof r.digest!=='string'||!/^[a-f0-9]{64}$/.test(r.digest))){
    throw Error('自动朗读报告不完整，请重新读取。');
  }
  return data;
}
export function narrationLabel(s:State,status:string){
  if(status==='completed')return '优化完成 · 换段 '+s.replaced;
  if(status==='canceled'||status==='failed')return '自动朗读报告';
  if(s.phase==='review'&&s.review_counts)return '待复核 '+s.review_counts.pending+' 段';
  if(s.phase==='merging')return '查看朗读报告';
  if(s.phase==='finishing'&&s.finishing?.remaining)return status==='paused'?'选择剩余处理方式':'查看进度或停止择优';
  if((s.phase==='listen'||s.phase==='ab'||s.phase==='ba')&&s.current_part&&s.current_part<=s.checked&&status==='running')
    return names[s.phase]+' · 第 '+s.current_part+' 段';
  return s.phase==='review'?'待复核 · 第 '+s.current_part+' 段':(status==='paused'?'已暂停':status==='running'?names[s.phase]:'全自动朗读')+' · 已检 '+s.checked+' 段';
}
function CompletionSummary({report}:{report:Report}){
  const pending=report.listen_pending??[];
  const blocked=pending.filter(p=>p.outcome==='blocked').map(p=>p.part);
  const undecided=pending.filter(p=>p.outcome==='undecided').map(p=>p.part);
  const stopped=pending.filter(p=>p.outcome==='interrupted'||p.outcome==='unavailable').map(p=>p.part);
  const local=report.choices.filter(c=>c.finish==='local_match').map(c=>c.part);
  const text=report.choices.filter(c=>c.finish==='text').map(c=>c.part);
  const fallback=report.choices.filter(c=>c.finish==='text_fallback').map(c=>c.part);
  const uncertain=report.choices.filter(c=>c.finish==='best'||c.finish==='only').map(c=>c.part);
  return <>
    {!!undecided.length&&<p>听审未选定 {undecided.length} 段 · 第 {partNumbers(undecided)} 段</p>}
    {!!blocked.length&&<p>本地检查拦下 {blocked.length} 段，未送听审 · 第 {partNumbers(blocked)} 段</p>}
    {!!stopped.length&&<p>听审中断 · 第 {partNumbers(stopped)} 段。请先核对服务和费用。</p>}
    {!!local.length&&<p>本地重读后转写相符、声音正常 · 第 {partNumbers(local)} 段。未再交给 Astra 听审。</p>}
    {!!text.length&&<p>文字模型根据检测结果选定 {text.length} 段 · 第 {partNumbers(text)} 段。择优没有追加音频听审，可能仍有疑点。</p>}
    {!!fallback.length&&<Banner kind="warn">文字模型未能选定，已按本地检测结果择优 · 第 {partNumbers(fallback)} 段</Banner>}
    {!!uncertain.length&&<Banner kind="warn">仍有疑点，已择优保留 {uncertain.length} 段 · 第 {partNumbers(uncertain)} 段。已选定，无需操作。</Banner>}
  </>;
}
function finishLabel(c:Report['choices'][number]){
  if(c.finish==='text'||c.finish==='text_fallback')return (c.finish==='text'?'文字模型选定':'本地择优')+(c.attempt?'重读版':'原版');
  if(c.finish==='only')return '仅一版可用，存疑保留';
  if(c.finish==='local_match')return '采用本地重读，转写相符';
  return '存疑择优 · '+(c.attempt?'采用重读':'保留原版');
}
type Props={api:Api;id:string;title:string;close:()=>void;refresh:()=>void};
export function NarrationReport({api,id,title,close,refresh}:Props){
  const [report,setReport]=useState<Report|null>(null);
  const [after,setAfter]=useState(0);
  const [error,setError]=useState('');
  const [heard,setHeard]=useState(false),[busy,setBusy]=useState(false),[epoch,setEpoch]=useState(0);
  const pending=useRef<AbortController|null>(null);
  const reader=useRef<AbortController|null>(null);
  useEffect(()=>{
    const controller=new AbortController();
    reader.current=controller;
    let timer:ReturnType<typeof setTimeout>|undefined;
    setHeard(false);setError('');setReport(null);
    async function read(){
      if(controller.signal.aborted)return;
      try{
        const raw=await api.request('/jobs/{id}/narration',{pathParams:{id},query:after?{after:String(after)}:{},signal:controller.signal});
        if(controller.signal.aborted)return;
        const page=parse(raw);
        if(page.next!=null&&page.next<=after)throw Error();
        setReport(page);
        if(page.activity?['running','queued','retry_wait'].includes(page.activity.status):page.summary.phase==='finishing')
          timer=setTimeout(()=>void read(),page.activity?.control?1500:5000);
      }catch(e){
        if(!controller.signal.aborted){setReport(null);setError(message(e));}
      }
    }
    void read();
    return ()=>{clearTimeout(timer);controller.abort();pending.current?.abort();};
  },[api,id,epoch,after]);
  const summary=report?.summary,r=report?.review;
  async function resolve(action:Resolution){
    const a=report?.activity,f=summary?.finishing;
    if(!a||!f?.remaining||a.control||pending.current||error)return;
    if(action==='pause'?!['running','queued'].includes(a.status):a.paused_at_ms===null)return;
    reader.current?.abort();
    const op=new AbortController();pending.current=op;setBusy(true);
    const options={method:'POST' as const,pathParams:{id},signal:op.signal};
    try{
      if(action==='pause')await api.request('/jobs/{id}/pause',options);
      else await api.request('/jobs/{id}/narration/resolve',{...options,
        ...json({action,paused_at_ms:a.paused_at_ms,remaining:f.remaining,confirm:true})});
      if(!op.signal.aborted){setAfter(0);setEpoch(v=>v+1);refresh();}
    }catch{
      if(!op.signal.aborted){setReport(null);setError('未能确认处理结果，请刷新报告核对任务状态。');refresh();}
    }finally{pending.current=null;if(!op.signal.aborted)setBusy(false);}
  }
  async function accept(){
    if(!r||!heard||error||pending.current)return;
    const op=new AbortController();pending.current=op;setBusy(true);
    try{
      const result=await api.request('/jobs/{id}/narration',{method:'POST',pathParams:{id},signal:op.signal,
       ...json({digest:r.digest,part:r.part,accept_original:true})}) as {status:string};
      if(op.signal.aborted)return;
      if(result?.status!=='queued')throw Error();
      refresh();close();
    }catch{
      if(!op.signal.aborted){setReport(null);setError('无法确认放行结果，请刷新报告核对进度。');refresh();}
    }finally{pending.current=null;if(!op.signal.aborted)setBusy(false);}
  }
  return <Sheet open wide sheet title="自动朗读报告" subtitle={title} subtitleKind="book" onClose={close}
    closeDisabled={busy} className="generate-sheet quality-sheet auto-report">
    <div className="body" aria-busy={busy}>
      {error&&<Banner kind="warn">{error}</Banner>}
      {!error&&!report&&<p role="status">正在读取优化记录…</p>}
      {report&&summary&&<>
        <Activity report={report} locked={busy} stage={names[summary.phase]} apply={action=>void resolve(action)}/>
        {!r&&summary.phase==='review'&&<a className="review-entry" href={`/reviews?job=${encodeURIComponent(id)}`} onClick={close}>前往待复核，比较各段候选 ›</a>}
        <div className={'auto-bounds'+(report.activity&&summary.finish_tts!=null?' with-retakes':'')}>
          <div><strong>{summary.checked} / {report.total}</strong><span>首轮已检查</span></div>
          <div><strong>{summary.replaced} 段</strong><span>采用重读</span></div>
          <div><strong>{summary.repair_limit?summary.extra_tts+' / '+summary.repair_limit:'未开启'}</strong><span>首轮额外合成</span></div>
          {report.activity&&summary.finish_tts!=null&&<div><strong>{summary.finish_tts} 次</strong><span>择优补读</span></div>}
        </div>
        <p>{summary.readings>0&&<>自动注音 {summary.readings} 个词 · </>}检测及规划请求 {summary.requests} 次，含本地检查和结果未明的预留。实际费用以服务商账单为准。</p>
        <RequestCounts activity={report.activity}/>
        {!report.activity&&!!summary.finish_tts&&<p>自动完成时另用 VoiceStudio 重读 {summary.finish_tts} 次。</p>}
        {(!!report.tone_notes?.length||!!report.astra_parts?.length||!!report.listen_pending?.length||report.choices.some(c=>c.finish))&&
          <details><summary>本页检测与择优说明</summary>
        {!!report.tone_notes?.length&&<p>宽松模式 · 第 {partNumbers(report.tone_notes)} 段转写相符、声音正常，拼音未完整核对，已继续。</p>}
        {!!report.astra_parts?.length&&<p>Astra 听审 · 已从现有录音中选定 {report.astra_parts.length} 段。</p>}
        <CompletionSummary report={report}/>
        </details>}
        {r?<section>
          <h3>第 {r.part} 段 · {issues[summary.issue??'uncertain']}</h3>
          <p>没有候选稳定通过复听，尚未发布。原段播放结束后可选择保留并继续。若仍有误，可关闭报告并取消任务。</p>
          <p className="auto-held">{r.passage}</p>
          <ReviewAudio key={r.digest} narration id={id} digest={r.digest} label={title+' · 待确认原段'}
            onEnded={()=>{if(!error)setHeard(true);}} onError={()=>{setHeard(false);setError('试听已失效，请刷新报告。');}}/>
          <p>保留后将继续本次授权的任务，后续调用仍可能计费。</p>
        </section>:null}
        {report.choices.length>0&&<section>
          <h3>存疑段处理记录</h3>
          {report.choices.map(c=><div className="auto-line" key={c.part}>
            <b>第 {c.part} 段 · {issues[c.issue??'uncertain']}</b>
            <span>{c.finish?finishLabel(c):report.astra_parts?.includes(c.part)?'Astra 采用'+(c.attempt===0?'原版':c.attempt>2?'手动重读 '+(c.attempt-2):'自动重读 '+c.attempt)
              :c.manual?(c.attempt===0?'手动保留原段':'手动选择候选'):c.attempt===0?'保留原段':'采用第 '+c.attempt+' 轮'+(c.split?'分句':'重读')+(c.reading_method?' · '+readings[c.reading_method]:'')+(c.seed===null?'':' · 种子 '+c.seed)}</span>
          </div>)}
        </section>}
        {!!after&&<Button disabled={busy} onClick={()=>setAfter(0)}>返回首批记录</Button>}
        {report.next!=null&&<Button disabled={busy} onClick={()=>setAfter(report.next!)}>下一批记录</Button>}
        <p>多版盲听时，交换顺序两次意见一致才记为 Astra 通过。自动完成时保留的存疑段落单独标记。</p>
      </>}
    </div>
    <div className="foot"><div className="quality-buttons">
      {r&&<Button disabled={!heard||busy||!!error} title={!heard?'请先听完原段':undefined} variant="primary" onClick={()=>void accept()}>保留这段原音并继续</Button>}
      <Button disabled={busy} onClick={()=>setEpoch(x=>x+1)}>刷新报告</Button>
      <Button disabled={busy} onClick={close}>关闭报告</Button>
    </div></div>
  </Sheet>;
}
