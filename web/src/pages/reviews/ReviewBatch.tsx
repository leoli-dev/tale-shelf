import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {groups,inGroup,finishOption,listenBatch,type Batch,type Filter,type Part} from '../../features/tts/review-data';

type Props={
  items:Part[];visible:Part[];selected:number[];filter:Filter;busy:boolean;
  changeFilter:(filter:Filter)=>void;select:(parts:number[])=>void;prompt:(action:Batch)=>void;
};
export function ReviewBatch({items,visible,selected,filter,busy,changeFilter,select,prompt}:Props){
  const choices=visible.filter(p=>p.current||p.listen_version!=null);
  const picked=choices.filter(p=>selected.includes(p.part));
  const group=choices.slice(0,128);
  const all=picked.length>=group.length;
  const target=picked.length?picked:choices;
  const listen=target.filter(p=>p.listen_version!=null).slice(0,128);
  const finish=finishOption(target);
  const mixed=listen.some(p=>p.listen_version!==listen[0].listen_version)||
    !finish&&target.every(p=>p.current&&p.finish!=null)&&!!target.length;
  const reviewed=items.filter(p=>p.listen_outcome==='undecided').length;
  const blocked=items.filter(p=>p.listen_outcome==='blocked').length;
  return <div className="review-tools" data-active={!!picked.length}>
    <label className="review-filter">筛选疑点
      <select className="p0-select" aria-label="筛选疑点" value={filter} disabled={busy}
        onChange={e=>changeFilter(e.target.value as Filter)}>
        {(Object.keys(groups) as Filter[]).map(k=>{
          const count=items.filter(p=>inGroup(p,k)).length;
          return count||filter===k?<option key={k} value={k}>{groups[k]}（{count}）</option>:null;
        })}
      </select>
    </label>
    {!!choices.length&&<Button disabled={busy} onClick={()=>select(all?[]:group.map(p=>p.part))}>
      {all?'取消全选':choices.length>128?'选择前 128 段':'全选当前 '+choices.length+' 段'}
    </Button>}
    {choices.length>128&&<p>批量采用原版或 Astra 听审每次最多 128 段。只会听审确认页列出的段落。{finish&&'不听审时可一次自动完成本批疑点。'}</p>}
    {!!picked.length&&picked.length<=128&&picked.every(p=>p.current)&&<Button variant="primary" disabled={busy}
      onClick={()=>prompt({kind:'originals',items:picked})}>批量采用原版（{picked.length}）</Button>}
    {picked.length<=128&&!!listen.length&&!mixed&&<Button className="review-astra" disabled={busy} onClick={()=>prompt(listenBatch(target))}>
      <Icon name="headphones"/>Astra 自动选择（{listen.length}）
    </Button>}
    {finish&&!mixed&&<Button variant={listen.length?'secondary':'primary'} disabled={busy} onClick={()=>prompt({kind:'finish',items:target})}>
      <Icon name="check"/>{listen.length?target[0].text_judge?'跳过听审，自动完成':'仅本地完成':picked.length||filter!=='all'?'自动完成所选':'自动完成剩余'}（{target.length}）
    </Button>}
    {(reviewed>0||blocked>0)&&<p>本节{reviewed>0&&<>有 {reviewed} 段听审未选定</>}{reviewed>0&&blocked>0?'，':''}
      {blocked>0&&<>{blocked} 段本地拦下未送审</>}。{finish&&'可整批完成，不必逐段选择。'}</p>}
    {mixed?<p>工作流已变更，请刷新列表后再听审。</p>:!!listen.length&&
      <p>GPT-6.3 Astra · low · 费用非常高。{picked.length?'仅处理已选段落':'处理当前筛选结果'}，跳过已审过的候选。确认后才会发送。</p>}
    {filter==='tones'&&<p>这些原版的转写与原文相符、声音正常，也没有检测到读音冲突。拼音未完整对齐，无法确认每个字的发音。</p>}
  </div>;
}
