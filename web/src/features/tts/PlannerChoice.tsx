import {useEffect,useState} from 'react';
import type {Api} from '../library/data';
import {Button} from '../../ui/Button';
import {useWorkflowPolicy} from './AutomaticNarration';
import {ReadingSuggestions} from './ReadingSuggestions';
import type {useVoiceSource} from './VoiceSource';

export type PlannerVersion=''|'vs-zh-v1'|'vs-zh-v2'|'cosy-zh-v2';
type Approval=import('../../api/schema').components['schemas']['AutomaticNarration'];
export type NarrationOptions={narration_auto?:Approval;cosy_auto?:Approval;cosy_readings?:string;cosy_readings_revision_id?:string;cosy_seed?:number;cosy_seed_phrases?:string};

export function autoOptions(version:PlannerVersion, grant?:Approval):NarrationOptions {
  if(!grant)return {};
  if(version==='cosy-zh-v2')return {cosy_auto:grant};
  return version==='vs-zh-v2'?{narration_auto:grant}:{};
}

const isSeed=(s:string)=>/^[0-9]{1,10}$/.test(s)&&Number(s)<=2147483647;

export function plannerHeaders(version:PlannerVersion):Record<string,string>{
  return version?{'X-TTS-Planner':version}:{};
}

// Personal generation resolves the VoiceStudio schema default (zh).
// The reference recording language is independent of that choice.
export function usePlannerChoice(picker:ReturnType<typeof useVoiceSource>,options:{api:Api;sectionId?:string}){
  const single=options.sectionId?{api:options.api,sectionId:options.sectionId}:undefined;
  const source=picker.personal?picker.model:picker.presets.preset;
  const factory=source?.provider_kind==='factory';
  const compatible=!factory&&picker.payload&&source?.provider_kind==='voicestudio'
    &&source.model_key&&source.model_key!=='kittentts'
    &&(picker.personal?picker.model?.languages.includes('zh'):picker.presets.preset?.options.language==='zh');
  const cosy=!factory&&source?.model_key==='cosyvoice';
  const v1=!factory&&!!source&&['cosyvoice','qwen3-tts','omnivoice','moss-tts-nano'].includes(source.model_key);
  const v2=cosy?'cosy-zh-v2':'vs-zh-v2';
  const scope=!factory&&compatible?JSON.stringify([single?.sectionId,picker.payload,picker.configuration,picker.version,source.model_key]):'';
  const [chosen,setChosen]=useState<{scope:string;version:PlannerVersion|'smart'}|null>(null);
  const {policy,waiting,failed,refresh}=useWorkflowPolicy(options.api,scope);
  const [raw,setRaw]=useState('');
  const [pending,setPending]=useState(false);
  const [revision,setRevision]=useState<string>();
  const [previous,setPrevious]=useState<{value:string;revision?:string}>();
  const [seed,setSeed]=useState('');
  const [phrases,setPhrases]=useState('');
  useEffect(()=>{setChosen(null);setRaw('');setSeed('');setPhrases('');setRevision(undefined);setPrevious(undefined);setPending(false);},[scope]);
  const mandatory=policy?.mode==='required';
  const choice=mandatory?'smart':scope&&chosen?.scope===scope?chosen.version:policy?.mode==='smart'?'smart':'';
  const smart=choice==='smart';
  const version:PlannerVersion=choice==='smart'?v2:choice;
  const readings=version==='cosy-zh-v2'?raw.trim():'';
  const fixed=version==='cosy-zh-v2'?seed.trim():'';
  const overrides=single&&version==='cosy-zh-v2'?phrases.trim():'';
  const rules=overrides.split(/\r?\n/).map(s=>s.trim()).filter(Boolean);
  const badSeed=!!fixed&&!isSeed(fixed);
  const badPhrase=rules.length>32||rules.some(s=>{
    const i=s.search(/\s/);
    return i<1||!isSeed(s.slice(0,i))||!/[\p{L}\p{N}]/u.test(s.slice(i));
  });
  const invalid=badSeed||badPhrase||pending||waiting||failed||smart&&!policy?.ready;
  const extra:NarrationOptions={
    ...(readings?{cosy_readings:readings}:{}),
    ...(readings&&revision?{cosy_readings_revision_id:revision}:{}),
    ...(fixed&&!badSeed?{cosy_seed:Number(fixed)}:{}),
    ...(overrides&&!badPhrase?{cosy_seed_phrases:overrides}:{}),
  };
  return {version,extra,invalid,narration:smart,policy,control:compatible?<div className="tts-planner">
    {waiting?<p role="status">正在读取智能工作流…</p>:failed?
      <p role="alert">无法核对生成方式。<Button disabled={picker.locked} onClick={refresh}>重新读取</Button></p>:
      <label className="p0-label">本次中文朗读
        <select className="p0-select" value={choice} disabled={picker.locked||pending||mandatory} onChange={e=>{
          const next=e.target.value;
          if(next===''||(v1&&next==='vs-zh-v1')||next===v2||next==='smart'&&policy?.ready)setChosen({scope,version:next});
        }}>
          {!mandatory&&<option value="">普通生成</option>}
          {policy?.mode!=='disabled'&&<option value="smart" disabled={!policy?.ready}>智能优化{mandatory?'（管理员要求）':!policy?.ready?'（暂不可用）':''}</option>}
          {!mandatory&&<option value={v2}>仅本地分句与手动设置</option>}
          {!mandatory&&v1&&<option value="vs-zh-v1">旧版中文分句（v1）</option>}
        </select>
      </label>}
    {version===v2&&<p className="p0-help">优先按段落分句，缩短疑似断词的静音，补足换段停顿。{source?.model_key==='qwen3-tts'
      ?'同一段内有多处繁体字时，Qwen3-TTS 会尝试在合成副本中转为简体。明确的时刻也可转成中文读法，例如“早上 6:05”读作“早上六点零五分”。原文和字幕不变。'
      :!cosy&&'首轮保留原字，不强制指定读音。'}{!smart&&'可另行授权错漏检查。'}</p>}
    {smart&&source?.model_key==='qwen3-tts'&&!!policy?.limit&&<p className="p0-help">读音存疑时可尝试带调拼音。{policy.limit>1&&'仍未通过时可尝试最多两处同音字修正或轻声 de 等虚词调整。'}原书不变。</p>}
    {version==='cosy-zh-v2'&&<>
      <details>
        <summary>指定词语读音{readings?`（已填 ${readings.split(/\r?\n/).filter(x=>x.trim()).length} 个词）`:'（可选）'}</summary>
        {single&&!smart&&<ReadingSuggestions {...single} key={scope} manual={readings} revision={revision} locked={picker.locked} onPending={setPending}
          onApply={(value,id)=>{setPrevious({value:raw,revision});setRaw(value);setRevision(id);}}/>}
        <label className="p0-label">本次注音
          <textarea className="p0-input" spellCheck={false} autoCapitalize="none" value={raw} disabled={picker.locked||pending} onChange={e=>{
            setRaw(e.target.value);setPrevious(undefined);if(!e.target.value.trim())setRevision(undefined);
          }}
            rows={3} maxLength={2048} placeholder={'重阳 chong2 yang2\n行长 hang2 -'}/>
        </label>
        {previous&&<Button disabled={picker.locked||pending} onClick={()=>{setRaw(previous.value);setRevision(previous.revision);setPrevious(undefined);}}>撤销本次采用</Button>}
        <p className="p0-help">优先标注试听时读错的字，注音未必生效。每行一个词，最多 32 个词，每词 1 至 8 字。用空格分开每个字的拼音，声调用 1 至 5 表示，短横线保留原字，ü 写成 v。重叠词按最长匹配。原文、字幕和本书默认设置均不保存注音。</p>
      </details>
      <details>
        <summary>固定种子{fixed&&!badSeed?`（${fixed}）`:!overrides?'（可选）':''}{overrides?` · ${rules.length} 处单独指定`:''}</summary>
        <label className="p0-label">本次合成种子
          <input className="p0-input" type="text" inputMode="numeric" value={seed} disabled={picker.locked}
            placeholder="留空由来源决定" aria-invalid={badSeed} onChange={e=>setSeed(e.target.value)}/>
        </label>
        <p className="p0-help">固定种子便于对比不同注音的效果。每个合成块默认用这个数，修复时另换。只影响本次生成。实际效果取决于来源。</p>
        {single&&<>
          <label className="p0-label">给部分段落换种子
            <textarea className="p0-input" value={phrases} disabled={picker.locked} aria-invalid={badPhrase}
              rows={2} maxLength={2048} spellCheck={false} autoCapitalize="none" onChange={e=>setPhrases(e.target.value)}
              placeholder={'7 远处的渔船\n42 潮水退去之后'}/>
          </label>
          <p className="p0-help">每行填写种子、空格和一段本节只出现一次的原文，最多 32 行。整块换种子，每块限一行。加入队列仍会生成整节。</p>
        </>}
      </details>
      {badSeed&&<p role="alert">请填写 0 至 2147483647 之间的整数，或清空种子。</p>}
      {badPhrase&&<p role="alert">每行先写 0 至 2147483647 之间的整数，再用空格隔开原文片段，最多 32 行。</p>}
    </>}
    {version&&<p className="p0-help">短分句可能增加费用。每批最多 32 节，每节按正文长度自动分段。每段首读含故障重试最多发送 3 次，质检重读另计。切换分句只影响新任务，可重复入队。</p>}
  </div>:null};
}
