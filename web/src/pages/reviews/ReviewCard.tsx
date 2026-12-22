import {useState} from 'react';
import {issues,readings} from '../../features/tts/NarrationReport';
import {toneLabel} from '../../features/tts/reading-ai';
import {ReviewAudio} from '../../features/tts/ReviewAudio';
import {Banner} from '../../ui/Banner';
import {Button} from '../../ui/Button';
import {matches,concern,nameOf,type Evidence,type Decision,type Take,type Part} from '../../features/tts/review-data';

const outcomes:Record<NonNullable<Part['listen_outcome']>,string>={
  unavailable:'暂时无法连接 OpenAI，已停止后续请求。恢复后可重新选择要听审的段落。',
  interrupted:'听审未完成，部分请求可能已计费，系统不会自动重发。',
  blocked:'疑似错漏、数字读法变化或声音异常，未发送给 Astra。',
  undecided:'Astra 未能确定合格版本，已保留候选。',
};
function findingLabel(p:Part){
  const f=p.original_finding;
  if(!f)return '';
  const problem=f.fault==='clean'?'未发现明确错误':f.fault==='uncertain'?'听不清或无法确定':issues[f.fault];
  const confidence={high:'高',medium:'中',low:'低'}[f.confidence];
  const more=f.fault==='clean'&&f.confidence==='high'&&p.listen_outcome==='undecided'&&p.takes.length===1?'，目标读音未确认':'';
  return 'Astra 听原版 · '+problem+'，置信度'+confidence+more+'。';
}
function EvidenceLines({e,passage}:{e?:Evidence;passage:string}){
  if(!e)return null;
  const {transcript:v,tones:t,signal:s}=e;
  const lines=[
    v&&matches[v],
    t&&(t.partial?'拼音仅部分对齐，核对了 '+t.compared+' 字':!t.aligned?'拼音未对齐，无法判断是否读错':
      t.compared?'已核对 '+t.compared+' 字的读音':'缺少可核对的读音'),
    ...t?.issues.map(m=>'「'+[...passage][m.offset]+'」'+(m.explicit?'注音':'字典读音')+' '+toneLabel(m.expected)+'，识别为 '+toneLabel(m.heard))??[],
    s&&[s.characters_per_second+' 字/秒','最长停顿 '+(s.longest_gap_ms/1000).toFixed(2)+' 秒',s.suspicious&&'声音异常'].filter(Boolean).join(' · '),
  ].filter(Boolean);
  return lines.length?<ul className="review-evidence">{lines.map((line,i)=><li key={i}>{line}</li>)}</ul>:null;
}
type CardProps={part:Part;scoped:boolean;selected:boolean;toggle:()=>void;locked:boolean;generating:boolean;submit:(p:Part,decision:Decision)=>void};
export function ReviewCard({part:p,scoped,selected,toggle,locked,generating,submit}:CardProps){
  const [played,setPlayed]=useState<string[]>([]),[rule,setRule]=useState('');
  const first=p.takes[0],supportsRule=['cosyvoice','qwen3-tts'].includes(p.model);
  const unavailable=locked||!p.current;
  function generate(){
    if(!unavailable&&!generating&&p.remaining&&window.confirm('仅将这一段重新发送给原语音合成服务一次。可能产生合成费用，继续吗？')){
      submit(p,{action:'regenerate',attempt:first.attempt,digest:first.digest,confirm_synthesis:true,remaining:p.remaining,...rule.trim()?{rule:rule.trim()}:{}});
    }
  }
  function choose(t:Take,heard:boolean){
    if(unavailable)return;
    if(!heard&&!window.confirm('第 '+p.part+' 段的'+nameOf(t)+'尚未听完。确认采用这个版本吗？提交后不能改选。'))return;
    submit(p,{action:'accept',attempt:t.attempt,digest:t.digest});
  }
  return <article className="p0-card review-part" data-selected={selected}>
    <div className="review-title">
      <div>
        {!scoped&&<p>{p.book}　/　{p.chapter}　<a href={'/reviews?job='+encodeURIComponent(p.job_id)}>只看本节</a></p>}
        <h2>{!scoped&&p.section+' · '}第 {p.part} 段 <strong>{concern(p)}</strong></h2>
      </div>
      {scoped&&(p.current||p.listen_version!=null)&&<label className="review-check">
        <input type="checkbox" aria-label={'选择第 '+p.part+' 段'} checked={selected} disabled={locked} onChange={toggle}/>选择本段
      </label>}
    </div>
    <blockquote>{p.before&&<span>…{p.before}</span>}<mark>{p.passage}</mark>{p.after&&<span>{p.after}…</span>}</blockquote>
    {!p.current&&<Banner kind="warn">{p.listen_version?'工作流已变更，可在本节单独授权 Astra 听审。':'配置或授权已变化，暂时只能试听。请在生成队列核对。'}</Banner>}
    {(p.listen_outcome||p.original_finding)&&<Banner kind="warn">{findingLabel(p)}
      {p.listen_outcome&&outcomes[p.listen_outcome]}{p.takes.length===1&&'本段只有原版。'}
    </Banner>}
    <div className="review-choices">
      {p.takes.map(t=>{
        const name=nameOf(t);
        const key=t.attempt+'/'+t.digest,heard=played.includes(key);
        return <div key={key} className="review-take">
          <div className="review-facts">
            <div><b>{name}</b> · {(t.duration_ms/1000).toFixed(1)} 秒</div>
            <div className="review-analysis">
              <p>{t.score===null?'未评分':<span title="综合错漏、发音和声音异常，仅供同段比较，不代表准确率">参考分 {t.score} / 100</span>}{t.issue?' · '+(t.issue==='uncertain'?'待确认':issues[t.issue]):''}{t.split?' · 分句':''}
                {t.reading_method&&' · '+readings[t.reading_method]}{t.seed!==null&&' · 种子 '+t.seed}</p>
              <EvidenceLines e={t.evidence} passage={p.passage}/>
            </div>
          </div>
          <ReviewAudio id={p.job_id} narration take={{part:p.part,attempt:t.attempt,duration_ms:t.duration_ms}} digest={t.digest}
            label={p.section+'第 '+p.part+' 段 · '+name}
            onEnded={()=>setPlayed(old=>old.includes(key)?old:[...old,key])}
            onError={()=>setPlayed(old=>old.filter(k=>k!==key))}/>
          {p.current&&<Button variant="primary" disabled={locked} aria-label={'第 '+p.part+' 段，采用'+name} title={heard?'采用此版本并结束本段复核':'可以直接采用，提交前会请你确认'}
            onClick={()=>choose(t,heard)}>采用{name}</Button>}
        </div>;
      })}
    </div>
    {p.remaining&&p.current?<details>
      <summary>重读本段 · 还可生成 {p.remaining} 个候选</summary>
      <p>使用原合成服务，只生成一个新候选，不会自动采用。{supportsRule?'留空可只更换种子。':''}</p>
      <div className="review-edit">
        {supportsRule&&<label className="p0-label">指定一个词的读音（可选）
          <input className="p0-input" value={rule} maxLength={128} placeholder="银行 - hang2" disabled={locked}
            autoCapitalize="none" spellCheck={false} onChange={e=>setRule(e.target.value)}/>
        </label>}
        <Button disabled={unavailable||generating} title={generating?'请等待本次重读完成':undefined} onClick={generate}>生成新候选</Button>
      </div>
      {supportsRule&&<p>词语须在高亮部分只出现一次。每字一个带调拼音，横线表示保留原字。{p.model==='qwen3-tts'?'此引擎对指定读音的支持有限。':''}</p>}
    </details>:p.current&&<p>本段已达手动重读上限。</p>}
  </article>;
}
