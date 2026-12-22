import {useState,type ReactNode} from 'react';
import type {ReadingModel} from '../../features/tts/reading-ai';
import {Switch} from '../../ui/Switch';
import {Button} from '../../ui/Button';
import {Icon,type IconName} from '../../ui/Icon';
import {serviceDefaults} from './ReadingModelForm';
import {enabled,labels,listening,textServices,type Settings,type TextRoute,type TextStep} from './workflow-data';

export function FlowOverview({w}:{w:Settings}){
  const checks=[w.acoustic,w.transcribe,w.tones].filter(Boolean).length;
  const steps:[IconName,string,string][]=[
    ['book','读稿',w.segment&&w.annotate?'分句与注音':w.segment?'语义分句':w.annotate?'多音字注音':'本地整理'],
    ['wave','合成','所选预设'],
    ['captionsCheck','检测',checks?checks+' 项检测':w.listen==='always'?'全程听审':'未开启'],
    ['history','择优',w.listen!=='off'?'可选听审':w.analyze?'文字模型':w.retake?'本地检测':'不重读'],
    ['headphones','成书',w.listen!=='off'||w.analyze?'可自动完成':'可批量复核'],
  ];
  function focus(order:string){
    const target=document.getElementById('workflow-stage-'+order);
    target?.focus({preventScroll:true});
    target?.scrollIntoView({block:'start',behavior:matchMedia('(prefers-reduced-motion:reduce)').matches?'instant':'smooth'});
  }
  return <nav className="flow-overview" aria-label="朗读流程">
    {steps.map(([icon,label,detail],i)=><button key={label} type="button" onClick={()=>focus('0'+(i+1))}>
      <Icon name={icon}/><b>{label}</b><small>{detail}</small>
    </button>)}
  </nav>;
}

function Stage({title,order,children}:{title:string;order:string;children:ReactNode}){
  return <li className="flow-stage" id={'workflow-stage-'+order} tabIndex={-1}>
    <div className="flow-stage-label"><span aria-hidden="true">{order}</span><h3>{title}</h3></div>
    <div className="flow-stage-body">{children}</div>
  </li>;
}
function Step({name,detail,active,change,children,locked=false}:{name:string;detail:ReactNode;active:boolean;change:(v:boolean)=>void;children?:ReactNode;locked?:boolean}){
  return <div className="flow-step">
    <div className="flow-row">
      <div><b>{name}</b><p>{detail}</p></div>
      <Switch label={name} checked={active} onChange={change} hideLabel disabled={!active&&locked}/>
    </div>
    {active&&children}
  </div>;
}

type Props={
  settings:Settings;services:ReadingModel[];stt:string;go:(tab:'speech'|'synthesis'|'recognition')=>void;
  patch:(d:Partial<Settings>)=>void;test:ReactNode;
  catalog:Record<string,string[]>;discover:(item:ReadingModel)=>void;
};
export function WorkflowSteps({settings:w,services,stt,go,patch,test,catalog,discover}:Props){
  const [last,setLast]=useState<Partial<Record<TextStep,TextRoute>>>({});
  const official=enabled(services,'openai'),hf=enabled(services,'hanziflow');
  const first=textServices.find(s=>enabled(services,s));
  function link(tab:'speech'|'synthesis'|'recognition',name:string){
    return <button type="button" className="flow-link" onClick={()=>go(tab)}>{name} <Icon name="arrow"/></button>;
  }
  function textStep(key:TextStep,detail:string){
    const r=w[key],item=r&&enabled(services,r.service),title=labels[key];
    function route(service:TextRoute['service']){
      return {service,model:enabled(services,service)?.model??''};
    }
    function toggle(active:boolean){
      if(r)setLast(prev=>({...prev,[key]:r}));
      patch({[key]:active&&first?(last[key]??route(first)):null});
    }
    return <Step name={title} active={!!r} locked={!first} change={toggle}
      detail={<>{detail} {!first&&link('speech','连接文字服务')}</>}>
      {r&&<div className="flow-route">
        <label className="p0-label">服务商
          <select className="p0-select" aria-label={title+'服务商'} value={r.service}
            onChange={e=>patch({[key]:route(e.target.value as TextRoute['service'])})}>
            {textServices.map(s=><option key={s} value={s} disabled={!enabled(services,s)}>
              {serviceDefaults[s].name}{!enabled(services,s)?'（未启用）':''}
            </option>)}
          </select>
        </label>
        <label className="p0-label">模型 ID
          <input className="p0-input" aria-label={title+'模型'} list={'flow-'+key} value={r.model} autoComplete="off"
            autoCapitalize="none" maxLength={256} spellCheck={false} onChange={e=>patch({[key]:{...r,model:e.target.value}})}/>
          <datalist id={'flow-'+key}>{item&&[...new Set([item.model,...catalog[item.id]??[]])].map(id=><option value={id} key={id}/>)}</datalist>
        </label>
        {item&&<Button variant="icon" aria-label={'刷新'+title+'模型列表'} title="从服务商获取模型列表" onClick={()=>discover(item)}><Icon name="refresh"/></Button>}
      </div>}
      {item&&!item.shared&&<p className="flow-warning">此连接仅供管理员使用。</p>}
    </Step>;
  }
  return <ol className="flow-track">
    <Stage order="01" title="准备正文">
      <div className="flow-step"><b>本地文本处理</b><p>始终开启。整理标点、数字和段落边界，保留书稿原文。</p></div>
      {textStep('segment','根据上下文分句，减少词中断开和句尾拖长。')}
      {textStep('annotate','手动规则优先。CosyVoice3 在合成时应用注音，其他引擎仅在开启声调检测时生成参考读音。')}
    </Stage>
    <Stage order="02" title="合成语音">
      <div className="flow-step flow-row">
        <div><b>沿用生成时的语音预设</b>
          <p>CosyVoice3 支持指定读音。Qwen3-TTS 可按规则调整用字和停顿，其他引擎使用支持的处理步骤。</p>
        </div>{link('synthesis','管理 TTS')}
      </div>
    </Stage>
    <Stage order="03" title="逐段检测">
      <Step name="错字与漏读" active={w.transcribe} change={transcribe=>patch({transcribe})}
        detail={<>用转写结果比对正文。{stt} {link('recognition','配置 STT')}</>}/>
      <Step name="发音与声调" active={w.tones} locked={!hf} change={tones=>patch({tones})}
        detail={<>HanziFlow 只接收合成音频。{hf?<>{hf.base_url} {test}</>:link('speech','连接 HanziFlow')}</>}>
        <label className="p0-label">拼音未完整对齐时
          <select className="p0-select" aria-label="拼音未完整对齐时" value={w.tone_policy??'lenient'}
            onChange={e=>patch({tone_policy:e.target.value as Settings['tone_policy']})}>
            <option value="lenient">宽松（默认）</option>
            <option value="strict">严格</option>
          </select>
        </label>
        {w.tone_policy==='strict'?<p>即使转写相符、声音正常，拼音未对齐仍列为疑点。</p>:
          <><p>转写相符、声音正常且没有读音冲突时，只在报告里记录未对齐的段落。其他疑点仍按流程处理。</p>
          {(!w.transcribe||!w.acoustic)&&<p className="flow-warning">请同时开启「错字与漏读」和「语速、停顿与噪声」，否则仍按严格方式处理。</p>}</>}
        <p>仅对新任务生效。已有候选可在生成队列中自动完成。</p>
      </Step>
      <Step name="语速、停顿与噪声" active={w.acoustic} change={acoustic=>patch({acoustic})}
        detail="本地测量语速、静音和音量异常，无需调用模型。"/>
      {textStep('analyze','文字模型逐版分析正文与检测结果，也负责多版本择优。只发送文字和检测数据，无法直接听出语调。')}
    </Stage>
    <Stage order="04" title="处理疑点">
      <Step name="自动重读与择优" active={w.retake} change={retake=>patch({retake})}
        detail="快速检查每段最多重读一次。其他模式首次优化每段最多重读两轮。重读后重新检测。">
        <label className="flow-limit">首次优化 · 每节额外合成上限
          <select className="p0-select" value={w.limit} onChange={e=>patch({limit:Number(e.target.value)})}>
            {[1,2,3,4,5,6].map(n=><option value={n} key={n}>{n} 次</option>)}
          </select>
        </label>
        {w.transcribe&&<p>快速检查全程共用此上限。若另选本地补读或文字模型择优，首轮结束后还可能补读，整节可能超过此数。每段合计仍最多重读 2 次。</p>}
      </Step>
      <div className="flow-step">
        <b>文字模型择优 · 无需高级听审</b>
        {w.analyze?<><p>使用「综合分析」的 {w.analyze.model}。每版分析一次，多版只比较一次。原版加两次重读合计最多 4 次文字请求，不含分句和注音。</p>
          <p>比较时只看正文与检测数据。即使都有疑点也选一版，文字模型没有选出时按本地检测结果择优。</p>
          <p>{w.analyze.service==='local'?'文字请求交给本地 LLM。':'云端文字请求按所选服务计费。'}要让音频留在本地，请同时使用本地 STT 和本地语音合成。</p></>:
          <p>在「逐段检测」开启综合分析并选择文字模型，即可不用 Astra 自动选版。</p>}
      </div>
      <div className="flow-expensive">
        <Step name="额外听审 · GPT-6.3 Astra" active={w.listen!=='off'} locked={!official}
          change={active=>patch({listen:active?'fallback':'off'})}
          detail={<><strong>费用非常高，仅限 OpenAI 官方 API。</strong> 向 OpenAI 发送原文和合成音频，听辨语调、断句与发音。{!official&&link('speech','连接 OpenAI')}</>}>
          <label className="p0-label">何时发送音频
            <select className="p0-select" value={w.listen} onChange={e=>patch({listen:e.target.value as Settings['listen']})}>
              <option value="fallback">{listening.fallback}</option>
              <option value="suspect">{listening.suspect}</option>
              <option value="always">{listening.always}</option>
            </select>
          </label>
          <p>{w.listen==='fallback'
            ?w.retake?'先检测和重读，仅将仍有疑点的原段和可比较的候选发给听审模型。':'只发送检测存疑的片段。'
            :w.listen==='suspect'?'一旦检测到疑点就发送原段，如有重读也会逐一听审。':'每段都发送，包括检测通过的片段以及重读的候选。'}</p>
          <p>推理强度固定为低（low）。多个候选交换顺序盲听两次，每次都可能计费。新任务选择「本地重读择优」时，只有原版可能送审，重读版本只在本地比较。</p>
          <p>已有候选可在「生成队列」点「Astra 自动选择」。确认后才会发送。已听审过的段落可点「自动完成剩余」，不会再发给 Astra。</p>
        </Step>
      </div>
    </Stage>
    <Stage order="05" title="交付音频">
      <div className="flow-step"><b>选定后自动拼接</b>
        <p>{w.analyze&&w.listen==='off'?'可选择文字模型择优，有疑点也会继续拼接并写入报告。':w.listen==='off'?'待复核的片段可在队列中整批完成。':'生成时可选择跳过高级听审，或在听审后自动完成或暂停复核。'}</p>
        {w.retake&&w.transcribe&&<p>本地补读需要 VoiceStudio 和本地 STT。补读录音不会再交给 Astra。</p>}</div>
    </Stage>
  </ol>;
}
