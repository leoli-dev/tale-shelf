import {useEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {json,type Api} from '../library/data';
import {measurements,readingPolicy,readingResult,toneLabel,type Advice,type ReadingPolicy} from './reading-ai';
import './ReadingSuggestions.css';

type Props={
  api:Api;sectionId:string;manual:string;revision?:string;locked:boolean;
  onPending:(busy:boolean)=>void;onApply:(readings:string,revision:string)=>void;
};
export function ReadingSuggestions({api,sectionId,manual,revision,locked,onPending,onApply}:Props){
  const [policy,setPolicy]=useState<ReadingPolicy|null>(null);
  const [model,setModel]=useState('');
  const [report,setReport]=useState<Advice|null>(null);
  const [picks,setPicks]=useState<string[]>([]);
  const [busy,setBusy]=useState<'loading'|'sending'|null>(null);
  const [error,setError]=useState('');
  const active=useRef<AbortController|null>(null);
  const profile=policy?.items.find(p=>p.id===model);
  const disabled=locked||!!busy;
  const tooLong=!!policy&&policy.characters>policy.max_characters;
  const full=manual.split(/\r?\n/).filter(s=>s.trim()).length>=32;
  const stale=policy&&revision&&revision!==policy.revision_id;
  const selected=report?.items.filter(i=>picks.includes(i.phrase)).map(i=>i.line)??[];
  const combined=[manual,...selected].filter(Boolean).join('\n');

  useEffect(()=>{
    setPolicy(null);setModel('');setReport(null);setError('');setBusy(null);
    return ()=>{active.current?.abort();active.current=null;onPending(false);};
  },[api,sectionId,onPending]);
  useEffect(()=>{setReport(null);setPicks([]);setError('');},[manual]);
  async function request(send:boolean){
    if(disabled||active.current||send&&(!policy||!profile||tooLong||full||stale))return;
    const op=new AbortController();
    active.current=op;setError('');setReport(null);setPicks([]);
    setBusy(send?'sending':'loading');
    if(send)onPending(true);
    try{
      const base={pathParams:{id:sectionId},signal:op.signal};
      if(send&&policy&&profile){
        const data=await api.request('/sections/{id}/reading-advice',{...base,method:'POST',
          ...json({profile_id:profile.id,profile_version:profile.version,revision_id:policy.revision_id,consent:true,
            ...(manual?{cosy_readings:manual}:{})})});
        if(op.signal.aborted)return;
        const report=readingResult(data,profile,policy.revision_id);
        setReport(report);setPicks(report.items.map(i=>i.phrase));
      }else{
        const data=await api.request('/sections/{id}/reading-advice',base);
        if(op.signal.aborted)return;
        const policy=readingPolicy(data);
        setPolicy(policy);setModel(policy.items.length===1?policy.items[0].id:'');
      }
    }catch(e){
      if(op.signal.aborted)return;
      if(e instanceof ApiError&&(e.status===412||e.status===404)){
        setPolicy(null);setModel('');setError('正文或可用模型已变化，请重新读取后再确认。');
      }else if(e instanceof ApiError&&e.status===422)setError('请检查本节正文和已填注音的格式。');
      else setError(e instanceof ApiError?e.message:'无法确认注音结果。已填写的读音没有变化。');
    }finally{
      if(active.current===op){active.current=null;setBusy(null);if(send)onPending(false);}
    }
  }
  return <div className="reading-suggestions" aria-busy={!!busy}>
    {!policy?<div className="reading-actions">
      <Button disabled={disabled} onClick={()=>void request(false)}>{busy?'读取中…':'AI 辅助注音'}</Button>
      <span>先查看可用模型，不发送正文。</span>
    </div>:<>
      <div className="reading-actions"><b>AI 辅助注音</b>
        <Button disabled={disabled} onClick={()=>void request(false)}>刷新模型</Button>
      </div>
      {!policy.items.length?<p className="p0-help">暂无可用模型。管理员可在「语音来源」中添加并启用。</p>:<>
        <label className="p0-label">注音模型
          <select className="p0-select" value={model} disabled={disabled} onChange={e=>{setReport(null);setPicks([]);setError('');setModel(e.target.value);}}>
            <option value="">选择模型</option>
            {policy.items.map(p=><option key={p.id} value={p.id}>{p.name} · {p.model}</option>)}
          </select>
        </label>
        {profile&&<>
          <p className="p0-help">接收方 {profile.name} · <bdi>{profile.recipient}</bdi> · 本节 {policy.characters} 字 · 最多输出 {profile.max_output_tokens} tokens</p>
          {tooLong?<p role="alert">本节超过 {policy.max_characters} 字，无法一次注音。</p>
            :full?<p role="alert">已填满 32 个词，请先删减部分注音。</p>
            :stale?<p role="alert">正文已变化，请清空旧注音再获取建议。</p>
            :!report&&<>
              <p className="p0-help">仅本次向 {profile.name} 发送整节正文、字词位置及候选读音，可能计费。不会发送录音、手填注音或其他章节。建议需核对后采用。</p>
              <Button disabled={disabled} onClick={()=>void request(true)}>{busy==='sending'?'正在获取建议…':'同意发送本节正文并获取建议'}</Button>
            </>}
        </>}
        {report&&<>
          <p className="p0-help" role="status">{report.items.length?'可选 '+report.items.length+' 个词':'没有可用建议'}{report.skipped?' · 已过滤或合并 '+report.skipped+' 项':''} · {measurements(report)}</p>
          {!!report.items.length&&<>
            <p className="p0-help">每个选中的词会应用到本节所有匹配处。请核对语境，短横线表示保留原字。</p>
            <div className="reading-picks">
              {report.items.map(i=><label key={i.phrase} className="p0-check">
                <input type="checkbox" disabled={disabled} checked={picks.includes(i.phrase)}
                  onChange={e=>setPicks(e.target.checked?[...picks,i.phrase]:picks.filter(p=>p!==i.phrase))}/>
                <span className="reading-word">{i.phrase}</span>
                <span>{i.line.split(' ').slice(1).map((syllable,index)=>syllable==='-'?null:
                  <b key={index}>{[...i.phrase][index]} {toneLabel(syllable)}</b>)}</span>
                <small>{i.occurrences} 处</small>
              </label>)}
            </div>
          </>}
          <div className="reading-actions">
            {!!report.items.length&&<Button variant="primary" disabled={disabled||!selected.length||[...combined].length>2048}
              title={!selected.length?'请至少选择一项':undefined}
              onClick={()=>{if(selected.length&&!disabled){onApply(combined,policy.revision_id);setReport(null);}}}>
              采用所选读音（{selected.length}）
            </Button>}
            <Button disabled={disabled} onClick={()=>setReport(null)}>关闭建议</Button>
          </div>
        </>}
      </>}
    </>}
    {error&&<p role="alert">{error}</p>}
  </div>;
}
