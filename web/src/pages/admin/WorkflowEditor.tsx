import {useEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {json,type Api} from '../../features/library/data';
import {readingCatalog,readingModels,type ReadingModel} from '../../features/tts/reading-ai';
import {Banner} from '../../ui/Banner';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {AlignmentMaintenance} from './AlignmentMaintenance';
import {Switch} from '../../ui/Switch';
import {SttSettingsCard,sttSettings,type SttSettings} from './SttSettingsCard';
import {FlowOverview,WorkflowSteps} from './WorkflowSteps';
import {detectorEndpoint,testDetectorConnection} from './hanziflow';
import {enabled,listening,modes,requirements,roles,workflowData,type Purpose,type Settings,type Workflow} from './workflow-data';
import './Workflow.css';

type Props={
  api:Api;onRevoke:()=>void;go:(tab:'speech'|'synthesis'|'recognition')=>void;
  routing?:boolean;onDirty:(dirty:boolean)=>void;
};
type Data={workflow:Workflow;services:ReadingModel[];stt:SttSettings};
const purposes=Object.keys(roles) as Purpose[];

function failure(e:unknown){
  return e instanceof ApiError?(e.status===412?'配置已变更，请重新读取。':e.detail||e.message):'无法读取完整配置，请重试。';
}
function unauthorized(e:unknown){
  return e instanceof ApiError&&(e.status===403||e.status===401||e.kind==='stale-session');
}
export function WorkflowEditor({api,onRevoke,go,routing=false,onDirty}:Props){
  const [local,setLocal]=useState<SttSettings|null>(null),[localDirty,setLocalDirty]=useState(false);
  const [quality,setQuality]=useState<boolean>(),[localReload,refreshLocal]=useState(0);
  const [data,setData]=useState<Data|null>(null),[draft,setDraft]=useState<Workflow|null>(null);
  const [error,setError]=useState(''),[status,setStatus]=useState(''),[reload,setReload]=useState(0);
  const [busy,setBusy]=useState(false),op=useRef<AbortController|null>(null);
  const [catalog,setCatalog]=useState<Record<string,string[]>>({});
  const dirty=quality!==undefined||JSON.stringify(data?.workflow)!==JSON.stringify(draft??undefined);
  useEffect(()=>{onDirty(localDirty||dirty||busy);return ()=>onDirty(false);},[localDirty,dirty,busy,onDirty]);
  useEffect(()=>{
    const ctrl=new AbortController(),options={signal:ctrl.signal,authorizationFeedback:'caller' as const};
    setData(null);setDraft(null);setQuality(undefined);setError('');setStatus('');setCatalog({});
    void Promise.all([api.request('/admin/speech-workflow',options),api.request('/admin/reading-models',options),api.request('/admin/stt',options)])
      .then(([result,list,stt])=>{
        if(ctrl.signal.aborted)return;
        const workflow=workflowData(result);
        setData({workflow,services:readingModels(list),stt:sttSettings(stt)});
        setDraft(workflow);
      }).catch(e=>{if(!ctrl.signal.aborted){if(unauthorized(e))onRevoke();else setError(failure(e));}});
    return ()=>{ctrl.abort();op.current?.abort();op.current=null;};
  },[api,reload]);
  useEffect(()=>{
    if(local&&data&&!busy&&!dirty&&!localDirty&&local.version>data.stt.version)setReload(n=>n+1);
  },[local?.version,busy,dirty,localDirty,data?.stt.version]);
  async function run(work:(signal:AbortSignal)=>Promise<()=>void>){
    if(op.current)return;
    const ctrl=new AbortController();
    op.current=ctrl;setBusy(true);setError('');setStatus('');
    try{
      const done=await work(ctrl.signal);
      if(!ctrl.signal.aborted)done();
    }catch(e){
      if(!ctrl.signal.aborted){if(unauthorized(e))onRevoke();else setError(failure(e));}
    }finally{
      if(!ctrl.signal.aborted){op.current=null;setBusy(false);}
    }
  }
  function refresh(){
    if(!(dirty||localDirty)||window.confirm('重新读取会丢弃未保存的更改。继续吗？'))setReload(n=>n+1);
  }
  if(!data||!draft)return error?<Banner kind="warn">{error} <Button onClick={refresh}>重新读取</Button></Banner>
    :<p role="status">正在读取{routing?'识别设置':'工作流'}…</p>;
  const {settings:w,stt,version}=draft,{services,stt:raw}=data;
  const connection=enabled(services,'openai'),official=connection?.shared;
  const alignment=stt.alignment.service==='openai'
    ?{...raw,enabled:!!official,endpoint_url:'https://api.openai.com/v1/audio/transcriptions',model:stt.alignment.model,health_status:'unknown' as const}
    :{...raw,model:stt.alignment.model||raw.model};
  const localStatus=local&&local.version===raw.version?local:raw;
  const ready=(p:Purpose)=>stt[p].service==='local'?localStatus.enabled:!!official;
  const targetName=(p:Purpose)=>stt[p].service==='local'?'本地 · '+(stt[p].model||raw.model.split(/[/\\]/).pop()||'未配置'):'OpenAI · '+stt[p].model;
  const allowed=quality??raw.generation_quality??false;
  const problem=routing
    ?!allowed&&w.mode!=='disabled'&&w.transcribe?'关闭质检授权前，请先在工作流停用「错字与漏读」。':
      purposes.some(p=>stt[p].service==='openai'&&(!official||!stt[p].model.trim()))?'使用官方 STT 前，请启用 OpenAI 连接、开放给所有用户并填写模型。':''
    :requirements(w,services)||(w.mode!=='disabled'&&w.transcribe&&(!ready('automatic')||!raw.generation_quality)
      ?'请到「语音识别」启用对应服务并允许生成音频质检。':'');
  function patch(change:Partial<Settings>){
    setStatus('');setError('');
    setDraft(old=>old&&({...old,settings:{...old.settings,...change}}));
  }
  function save(){
    if(!dirty||problem||localDirty)return;
    if(routing&&stt.alignment.service==='openai'&&data?.workflow.stt.alignment.service!=='openai'
      &&!window.confirm('启用后，逐词跟读会自动将待处理的音频发送到 OpenAI 官方 API，包括排队中的任务。该服务按用量计费，确认切换吗？'))return;
    void run(async signal=>{
      const next=workflowData(await api.request('/admin/speech-workflow',{method:'PUT',signal,authorizationFeedback:'caller',...json({settings:w,stt,allow_quality:quality},version)}));
      if(next.version<=version)throw Error('stale');
      const current=routing?sttSettings(await api.request('/admin/stt',{signal,authorizationFeedback:'caller'})):raw;
      return ()=>{setData({workflow:next,services,stt:current});setDraft(next);setQuality(undefined);if(routing)refreshLocal(n=>n+1);setStatus(routing?'识别用途已保存':'工作流已保存');};
    });
  }
  function discover(item:ReadingModel){
    void run(async signal=>{
      const list=readingCatalog(await api.request('/admin/reading-models/verify',{method:'POST',signal,authorizationFeedback:'caller',
        ...json({profile_id:item.id,profile_version:item.version})}));
      return ()=>{setCatalog(c=>({...c,[item.id]:list.models}));setStatus('已获取 '+list.models.length+' 个模型。可在模型框选择或手填 ID。');};
    });
  }
  function test(target:Purpose|'hanziflow'){
    const hf=target==='hanziflow',cloud=!hf&&stt[target].service==='openai';
    const destination=hf?enabled(services,'hanziflow')?.base_url:cloud?'OpenAI 官方 API':raw.endpoint_url;
    if(!destination||!window.confirm('将内置中文测试音频发送给 '+(hf?detectorEndpoint(destination):destination)+' 进行一次测试？不使用书稿或私人录音。'+(cloud?'此请求可能计费。':'')))return;
    void run(async signal=>{
      if(hf){
        const message=await testDetectorConnection(api,version,signal);
        return ()=>setStatus(message);
      }
      const v=await api.request('/admin/speech-workflow/test/{target}',{method:'POST',signal,authorizationFeedback:'caller',pathParams:{target},
        ...json({consent:true},version)}) as {message:string;latency_ms:number};
      if(typeof v?.message!=='string'||!Number.isSafeInteger(v.latency_ms))throw Error('invalid test');
      return ()=>setStatus(roles[target]+' · '+v.message+'，耗时 '+v.latency_ms+' 毫秒');
    });
  }
  const cloudText=[...new Set([w.segment,w.annotate,w.analyze].flatMap(r=>!r||r.service==='local'?[]:[r.service==='openai'?'OpenAI':'DeepSeek']))];
  const cloudAudio=w.transcribe&&stt.automatic.service==='openai';
  const title=routing?'识别用途':'智能工作流';
  const changesMode=!routing&&data.workflow.settings.mode!=='disabled'&&w.mode!==data.workflow.settings.mode;
  return <>
    <section className="flow-editor p0-card" aria-label={title} aria-busy={busy}>
      <fieldset disabled={busy||localDirty}>
        <div className="flow-head">
          <div><h2>{title}</h2>
            <p>{routing?'三个环节独立选择识别服务。使用 OpenAI 时共用「AI 服务商」中的官方密钥。':'适用于 VoiceStudio 中文朗读。先选用户的默认模式，再按顺序设置每一步。'}</p>
          </div>
          {!routing&&<label className="p0-label">生成方式
            <select className="p0-select" value={w.mode} onChange={e=>patch({mode:e.target.value as Settings['mode']})}>
              {Object.entries(modes).map(([value,name])=><option key={value} value={value}>{name}</option>)}
            </select>
          </label>}
        </div>
        {routing?<div className="flow-stt">
          <div className="flow-step flow-row flow-authorization">
            <div><b>允许生成音频质检</b>
              <p>适用于手动质检和智能工作流转写。用户每次须另行同意发送音频。逐词跟读独立运行。</p>
            </div>
            <Switch label="允许生成音频质检" checked={allowed} hideLabel onChange={v=>{
              setQuality(v===raw.generation_quality?undefined:v);setError('');setStatus('');
            }}/>
          </div>
          {purposes.map(p=>{
            const route=stt[p],cloud=route.service==='openai',timing=p!=='automatic';
            function change(next:typeof route){
              setDraft(old=>old&&({...old,stt:{...old.stt,[p]:next}}));setStatus('');setError('');
            }
            return <div key={p} className="flow-step">
              <div className="flow-row">
                <div><b>{roles[p]}</b><p>{{alignment:'为跟读字幕生成逐词时间轴。',manual:'用户主动检查已有音频的漏读、复读。',automatic:'在合成中逐段转写，对照正文找出疑点。'}[p]}
                  {timing?'需要词级时间戳。':'只需转写文本。'}</p></div>
                <Button disabled={dirty||!ready(p)||(p==='automatic'&&!raw.generation_quality)} title={dirty?'请先保存用途':'发送内置测试音频'} onClick={()=>test(p)}>测试{p==='automatic'?'自动转写':roles[p]}</Button>
              </div>
              <div className="flow-route">
                <label className="p0-label">识别服务
                  <select aria-label={roles[p]+'服务'} className="p0-select" value={route.service}
                    onChange={e=>change(e.target.value==='local'?{service:'local',model:''}:{service:'openai',model:timing?'whisper-1':'gpt-transcribe'})}>
                    <option value="local">本地 STT</option><option value="openai">OpenAI 官方 API</option>
                  </select>
                </label>
                <label className="p0-label">模型 ID
                  <input className="p0-input" aria-label={roles[p]+'模型'} readOnly={cloud&&timing} value={route.model}
                    maxLength={cloud?256:4096} spellCheck={false} autoCapitalize="none" placeholder={cloud?'模型 ID':raw.model||'留空沿用本地配置'}
                    onChange={e=>change({...route,model:e.target.value})}/>
                </label>
              </div>
              {cloud&&<p className="flow-warning">{p==='alignment'?'逐词跟读会自动将生成音频发往 OpenAI，按用量计费。':'将向 OpenAI 发送音频，按用量计费。'}{!official&&<button type="button" className="flow-link" onClick={()=>go('speech')}>设置官方连接</button>}</p>}
              {!cloud&&!raw.enabled&&<p>本地识别未启用，可在下方配置。</p>}
              {p!=='alignment'&&!allowed&&<p>上方的「允许生成音频质检」尚未开启。</p>}
            </div>;
          })}
        </div>:<>
          <FlowOverview w={w}/>
          <div className="flow-summary">
            <Icon name={w.mode==='disabled'?'pause':w.listen!=='off'?'warning':'check'}/>
            <span>{w.mode==='disabled'?'当前设置仅作预设。选择生成方式并保存后，用户才能启用智能优化。':
              w.listen!=='off'?<strong className="flow-warning">额外听审使用 GPT-6.3 Astra（{listening[w.listen]}），仅限 OpenAI 官方 API，费用非常高。</strong>:
              w.transcribe&&w.acoustic&&w.retake&&stt.automatic.service==='local'?'云端听审已关闭。新建智能任务默认快速检查，每段最多重读一次，不逐段调用文字模型。':
              w.analyze?'云端听审已关闭。默认由综合分析文字模型择优，存疑也会完成。':'云端听审已关闭。'}
              {w.mode!=='disabled'&&<>
                {!!cloudText.length&&<span className="flow-warning"> 正文将发送给 {cloudText.join('、')}。</span>}
                {cloudAudio&&<span className="flow-warning"> 转写将向 OpenAI 发送合成音频。</span>}
                {' '}服务中断时不会自动更换服务商。
              </>}</span>
          </div>
          <WorkflowSteps settings={w} services={services} patch={patch} catalog={catalog} discover={discover} go={go}
            stt={targetName('automatic')} test={<button type="button" className="flow-link" onClick={()=>test('hanziflow')}>测试 HanziFlow</button>}/>
        </>}
      </fieldset>
      <div className="flow-foot" data-sticky={!!(busy||dirty||error||problem||status)}>
        <div role={error||problem?'alert':'status'} className={error||problem||changesMode?'flow-warning':''}>
          {busy?'正在处理…':localDirty?'请先完成下方的本地连接设置。':error||problem||status||(changesMode
            ?'保存生成方式会撤销未完成的智能任务授权，可能导致任务失败。可先到「资源管理」查看处理中的任务。'
            :dirty?'有未保存的更改':'已保存 · 保存设置不会调用模型')}
          {error&&<Button disabled={busy} onClick={refresh}>重新读取</Button>}
        </div>
        <div className="stt-actions">
          {dirty&&<Button disabled={busy} onClick={()=>{setDraft(data.workflow);setQuality(undefined);setStatus('');setError('');}}>撤销</Button>}
          <Button variant="primary" disabled={busy||localDirty||!dirty||!!problem} title={problem||(!dirty?'没有更改':undefined)} onClick={save}>保存{routing?'用途':'工作流'}</Button>
        </div>
      </div>
    </section>
    {routing&&<SttSettingsCard key={localReload} api={api} onRevoke={onRevoke} onChange={setLocal}
      locked={busy||dirty} onDirty={setLocalDirty}/>}
    {routing&&<AlignmentMaintenance api={api} onRevoke={onRevoke} stt={alignment}/>}
  </>;
}
