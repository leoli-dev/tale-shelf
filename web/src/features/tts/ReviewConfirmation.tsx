import {useState} from 'react';
import {Button} from '../../ui/Button';
import {Sheet} from '../../ui/Sheet';
import {Banner} from '../../ui/Banner';
import {partNumbers} from './part-numbers';
import {FinishChoice,type Completion} from './FinishChoice';
import {finishOption,type Batch} from './review-data';
import './ReviewConfirmation.css';

type Props={
  action?:Batch;cancel:()=>void;commit:(batch:Batch)=>void;
  model?:string;reviewHref?:string;error?:string;busy?:boolean;fallbackFocus?:()=>HTMLElement|null;
};

export function ConfirmBatch({action,cancel,commit,model,reviewHref,error,busy,fallbackFocus}:Props){
  const [choice,setChoice]=useState<Completion>();
  const listening=action?.kind==='listen',listen=listening&&choice!=='text',finish=action?.kind==='finish'||choice==='text';
  const title=finish?'自动完成剩余段落':action?.kind==='originals'?'批量采用原版':listen?'交给 Astra 自动选择':'核对已有录音';
  const option=action&&(listen||finish)?finishOption(action.items):undefined;
  const judge=option&&action?.items[0]?.text_judge;
  const preferText=judge&&!listening&&!action?.items.some(p=>p.listen_outcome);
  const mode=option?(choice??(preferText?'text':option)):'manual';
  const batch:Batch|undefined=action&&{...action,kind:mode==='text'?'finish':action.kind,items:listen&&mode==='manual'?action.items.filter(p=>p.listen_version!=null):action.items,
    mode:mode==='manual'?undefined:mode};
  const max=batch?.items.reduce((sum,p)=>sum+(p.local_retries??0),0);
  return <Sheet open wide title={title} onClose={cancel} closeDisabled={busy} fallbackFocus={fallbackFocus} className="review-confirm">
    <div className="body" aria-busy={busy||(!batch&&!error)}>
      {error?<Banner kind="warn">{error}</Banner>:batch?<>
        <Details action={batch} model={model}/>
        {option&&<FinishChoice option={option} judge={judge} value={mode} change={setChoice} locked={!!busy} listening={listening} manual={listening} max={max}/>}
        <p>采用后不能改选。本节选完自动拼接。</p>
      </>:<p role="status">正在核对本节候选和听审权限…</p>}
      {reviewHref&&!busy&&<p><a href={reviewHref} onClick={cancel}>查看本节候选，按段选择 ›</a></p>}
    </div>
    <div className="foot">
      <Button data-initial-focus disabled={busy} onClick={cancel}>{error?'关闭':'取消'}</Button>
      {batch&&!error&&<Button variant="primary" disabled={busy||finish&&!batch.mode} onClick={()=>commit(batch)}>
        {busy?'正在提交…':finish?'确认自动完成':listen?'确认发送并自动选择':'确认采用原版'}
      </Button>}
    </div>
  </Sheet>;
}

function Details({action,model}:{action:Batch;model?:string}){
  const {items,kind}=action;
  const send=items.filter(p=>p.listen_version!=null);
  const versions=items.reduce((sum,p)=>sum+p.takes.length,0);
  const max=send.reduce((sum,p)=>sum+Math.max(1,2*(p.takes.length-1)),0);
  const engine=items[0].model;
  const label=model||(engine==='cosyvoice'?'CosyVoice 3':engine==='qwen3-tts'?'Qwen3-TTS':engine);
  const reviewed=items.filter(p=>p.listen_outcome==='undecided').length;
  const blocked=items.filter(p=>p.listen_outcome==='blocked').length;
  const solos=items.filter(p=>p.takes.length===1).length;
  return <>
    <b>{items[0].book} · {items[0].section}</b>
    <p className="review-scope">{label} · 共 {items.length} 段，{versions} 份录音</p>
    {items.length>8?<details className="review-range"><summary>查看段号（{items.length} 段）</summary>
      第 {partNumbers(items.map(p=>p.part))} 段</details>:<p className="review-range">第 {partNumbers(items.map(p=>p.part))} 段</p>}
    {kind==='listen'?<>
      <strong>GPT-6.3 Astra · 费用非常高</strong>
      <p>通过 OpenAI 官方 API 听审，推理强度固定为低（low），最多 {max} 次听审请求。</p>
      <p>{send.length===items.length?'发送上述段落':'仅发送第 '+partNumbers(send.map(p=>p.part))+' 段'}的原文、前后各最多 24 字和候选录音。已审过的录音不会重复送审。</p>
      <p>单版最多听一次，多版交换顺序盲听两次。明显错漏或声音异常的单版跳过付费听审。{!action.mode&&'复用已有结果，不重新合成或转写。只有明确通过的版本才会自动采用。'}</p>
    </>:kind==='finish'?<>
      {!!(reviewed||blocked)&&<p>{reviewed>0&&<>Astra 未选定 {reviewed} 段。</>}{blocked>0&&<>本地检查拦下 {blocked} 段，未送审。</>}</p>}
      <strong>{action.mode==='text'?'本次不调用 Astra。':'本次不调用 OpenAI。'}{solos>0&&<>{solos} 段只有一版。</>}</strong>
    </>:<>
      <p>这些段落将直接使用原版，即使尚未听完。{versions>items.length&&<>将放弃 {versions-items.length} 份重读候选。</>}</p>
      <p>不会调用模型或重新合成。未选的段落保持不变。</p>
    </>}
  </>;
}
