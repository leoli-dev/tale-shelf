import {useEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {json,type Api} from '../../features/library/data';
import {measurements,toneLabel,readingModel,readingModels,readingResult,type Advice,type ReadingEdit,type ReadingModel} from '../../features/tts/reading-ai';
import {Button} from '../../ui/Button';
import {Tag} from '../../ui/Tag';
import {Icon} from '../../ui/Icon';
import {ReadingModelForm,modelEdit,serviceDefaults,type Service} from './ReadingModelForm';
import {workflowData} from './workflow-data';
import {detectorEndpoint,testDetectorConnection} from './hanziflow';
import './ReadingModelsCard.css';

function ProbeReport({result}:{result:Advice}){
  const score=result.checks.filter(c=>c.expected===c.actual).length;
  return <div className="reading-report" role="status">
    <div className="reading-report-head"><b>六词测试 · 答对 {score} / 6</b><span>{measurements(result)}</span></div>
    <ul>{result.checks.map(c=><li key={c.phrase} className={c.actual===c.expected?'':'mismatch'}>
      <b>{[...c.phrase].map((ch,i)=>ch===c.character?<u key={i}>{ch}</u>:ch)}</b>
      <span>{c.actual?toneLabel(c.actual):'未答'}</span>
      {c.actual!==c.expected&&<strong>应读 {toneLabel(c.expected)}</strong>}
    </li>)}</ul>
    <p className="p0-help">下划线标出被测的字。自动选词与最终合成效果还需核对。</p>
  </div>;
}

export function ReadingModelsCard({api,onRevoke,onDirty}:{api:Api;onRevoke:()=>void;onDirty?:(v:boolean)=>void}){
  const [list,setList]=useState<ReadingModel[]|null>(null);
  const [editing,setEditing]=useState<{service:Service;item:ReadingModel|null}|null>(null);
  const [detector,setDetector]=useState<{id:string;version:number;message:string}>();
  const [deleting,setDeleting]=useState('');
  const [testing,setTesting]=useState('');
  const [results,setResults]=useState<Map<string,Advice>>(()=>new Map());
  const [error,setError]=useState('');
  const [busy,setBusy]=useState('');
  const operation=useRef<AbortController|null>(null);
  const locked=!!busy;
  useEffect(()=>{onDirty?.(!!editing||locked);return ()=>onDirty?.(false);},[editing,locked,onDirty]);
  function close(){
    setEditing(null);setDeleting('');setTesting('');setError('');
  }
  async function run(kind:string,work:(signal:AbortSignal)=>Promise<()=>void>){
    if(operation.current)return;
    const controller=new AbortController();
    operation.current=controller;setBusy(kind);setError('');
    try{
      const finish=await work(controller.signal);
      if(!controller.signal.aborted){close();finish();}
    }catch(e){
      if(controller.signal.aborted)return;
      if(e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session')){
        close();setList(null);setResults(new Map());onRevoke();return;
      }
      const uncertain=kind==='save'||kind==='remove';
      if(e instanceof ApiError&&e.code==='KEYRING_UNAVAILABLE'){
        setError('服务器的主密钥环不可用，请检查密钥环配置后再试。');
      }else if(uncertain&&(!(e instanceof ApiError)||!e.status||e.status>=500||e.status===412)){
        close();setList(null);setResults(new Map());
        setError('连接可能已变更，请重新读取后核对。');
      }else setError(e instanceof ApiError?e.message:'没有收到完整的连接数据，请重新读取。');
    }finally{
      if(operation.current===controller){operation.current=null;setBusy('');}
    }
  }
  function load(){
    return run('read',async signal=>{
      const items=readingModels(await api.request('/admin/reading-models',{signal,authorizationFeedback:'caller'}));
      return ()=>{setList(items);setResults(new Map());};
    });
  }
  useEffect(()=>{
    close();setList(null);setResults(new Map());void load();
    return ()=>{operation.current?.abort();operation.current=null;};
  },[api]);
  function testDetector(item:ReadingModel){
    if(operation.current||!window.confirm('将内置中文测试音频发往 '+detectorEndpoint(item.base_url)+'？不会发送书稿或私人录音。'))return;
    setDetector(undefined);
    void run(item.id,async signal=>{
      const opt={signal,authorizationFeedback:'caller' as const};
      const site=workflowData(await api.request('/admin/speech-workflow',opt));
      const items=readingModels(await api.request('/admin/reading-models',opt));
      if(!items.some(m=>m.id===item.id&&m.version===item.version&&m.base_url===item.base_url))throw Error('stale detector');
      const message=await testDetectorConnection(api,site.version,signal);
      return ()=>setDetector({id:item.id,version:item.version,message});
    });
  }
  function test(item:ReadingModel){
    if(operation.current)return;
    setResults(old=>{const next=new Map(old);next.delete(item.id);return next;});
    void run(item.id,async signal=>{
      const r=await api.request('/admin/reading-models/{id}/test',{method:'POST',pathParams:{id:item.id},
        signal,authorizationFeedback:'caller',...json({consent:true},item.version)});
      const result=readingResult(r,item,null);
      return ()=>setResults(old=>new Map(old).set(item.id,result));
    });
  }
  function save(draft:ReadingEdit,old:ReadingModel|null){
    void run('save',async signal=>{
      const options={signal,authorizationFeedback:'caller' as const,...json(draft,old?.version)};
      const item=readingModel(await (old
        ?api.request('/admin/reading-models/{id}',{...options,method:'PUT',pathParams:{id:old.id}})
        :api.request('/admin/reading-models',{...options,method:'POST'})));
      if(old?(item.id!==old.id||item.version!==old.version+1):list?.some(i=>i.id===item.id))throw Error('invalid saved model');
      return ()=>setList(current=>old?(current??[]).map(row=>row.id===item.id?item:row):[...current??[],item]);
    });
  }
  function remove(item:ReadingModel){
    void run('remove',async signal=>{
      await api.request('/admin/reading-models/{id}',{method:'DELETE',pathParams:{id:item.id},
        headers:{'If-Match':`"${item.version}"`},signal,authorizationFeedback:'caller'});
      return ()=>setList(current=>(current??[]).filter(row=>row.id!==item.id));
    });
  }
  const current=editing?.item??null;
  const services=Object.keys(serviceDefaults) as Service[];
  return <section id="pronunciation" tabIndex={-1} className="p0-card stt-card reading-models" aria-label="AI 服务商" aria-busy={locked}>
    <div className="stt-head">
      <div className="stt-grow">
        <h2>AI 服务商</h2>
        <p>每个服务保存一组连接。保存后可测试，再到「智能工作流」为各步骤选择模型。保存连接不会调用模型。</p>
      </div>
    </div>
    {busy==='read'&&<p role="status">正在读取连接…</p>}
    {editing?<ReadingModelForm api={api} service={editing.service} saved={current} busy={locked} save={d=>save(d,current)} cancel={close} onRevoke={onRevoke}/>:list&&<>
      {services.map(service=>{
        const item=list.find(p=>p.service===service),hf=service==='hanziflow';
        const heading=serviceDefaults[service].name;
        if(!item)return <div key={service} className="reading-model stt-head">
          <div className="stt-grow"><h3>{heading}</h3><p>{{
            local:'自托管的 OpenAI 兼容文字接口。可用于分句、注音、综合分析。',
            openai:'可共用同一把密钥进行文字处理、语音转写和可选的云端听审。',
            deepseek:'使用官方接口处理文字。只发送对应步骤所需的内容。',
            hanziflow:'独立的本地发音检测服务。仅接收合成音频，返回带声调的拼音。',
          }[service]}</p></div>
          <Button disabled={locked} onClick={()=>{close();setEditing({service,item:null});}}><Icon name="plus"/>&nbsp;连接 {heading}</Button>
        </div>;
        const result=results.get(item.id);
        return <div className="reading-model" key={item.id}>
          <div className="stt-head">
            <div className="stt-grow"><h3>{heading}{item.name!==heading&&<> · {item.name}</>}<Tag>{!item.enabled?'已停用':item.shared?'所有用户':'仅管理员'}</Tag></h3>
              <p className="reading-model-id">{item.base_url}</p>
              <p>{hf?'独立发音检测 · ':<>默认模型 {item.model} · </>}{item.has_api_key?'已保存密钥':hf?'无密钥':'缺少密钥'} · 超时 {item.timeout_seconds} 秒</p>
            </div>
            <div className="stt-actions">
              {hf&&item.enabled&&<Button disabled={locked} onClick={()=>testDetector(item)}>{busy===item.id?'正在测试…':'测试发音检测'}</Button>}
              {!hf&&item.has_api_key&&<Button disabled={locked} onClick={()=>{close();setTesting(item.id);}}>测试六词</Button>}
              {(hf||item.has_api_key)&&<Button disabled={locked} title={item.enabled?'停用此连接':'启用后仅管理员可用'}
                onClick={()=>{close();save({...modelEdit(item),enabled:!item.enabled,shared:false},item);}}>{item.enabled?'停用':'仅管理员启用'}</Button>}
              <Button disabled={locked} onClick={()=>{close();setEditing({service,item});}}><Icon name="edit"/>&nbsp;编辑</Button>
              <Button disabled={locked} onClick={()=>{close();setDeleting(item.id);}}>删除</Button>
            </div>
          </div>
          {deleting===item.id&&<div className="stt-test-box warn">
            <b>删除「{item.name}」及其已保存的密钥？</b>
            <p>引用此连接的步骤将不可用。请先检查工作流和进行中的任务。</p>
            <div className="stt-actions">
              <Button disabled={locked} onClick={close}>取消</Button>
              <Button variant="danger" disabled={locked} onClick={()=>remove(item)}>确认删除</Button>
            </div>
          </div>}
          {testing===item.id&&<div className="reading-confirm">
            <b>向 {heading} 发送一次内置例句</b>
            <p className="reading-sample"><b>银行</b>门口，他放下<b>行李</b>，<b>重新</b>量了一遍包裹的<b>重量</b>。妹妹<b>长大</b>后想学<b>音乐</b>。</p>
            <p>使用 {item.model}（{item.base_url}），最多输出 {item.max_output_tokens} tokens。可能计费，不发送书稿。</p>
            <div className="stt-actions">
              <Button disabled={locked} onClick={close}>取消</Button>
              <Button variant="primary" disabled={locked} onClick={()=>test(item)}>{busy===item.id?'正在测试…':'确认发送测试'}</Button>
            </div>
          </div>}
          {hf&&detector?.id===item.id&&detector.version===item.version&&<div className="stt-test-box" role="status">{detector.message}</div>}
          {result?.profile_version===item.version&&testing!==item.id&&<ProbeReport result={result}/>}
        </div>;
      })}
      {list.filter(item=>item.service==='archived').map(item=><div className="reading-model stt-head" key={item.id}>
        <div className="stt-grow"><h3>{item.name}<Tag>旧配置 · 已停用</Tag></h3><p>{item.model} · 升级后仅保留一组生效的 OpenAI 连接。</p></div>
        {deleting===item.id?<><Button disabled={locked} onClick={close}>取消</Button>
          <Button variant="danger" disabled={locked} onClick={()=>remove(item)}>确认删除旧密钥</Button></>:<Button disabled={locked} onClick={()=>setDeleting(item.id)}>删除旧连接</Button>}
      </div>)}
    </>}
    {error&&<div className="stt-test-box warn" role="alert"><p>{error}</p>
      {!editing&&<Button disabled={locked} onClick={()=>void load()}>重新读取连接</Button>}
    </div>}
    <p className="reading-endpoint"><Icon name="cloud"/> 密钥在服务器加密保存，不会回传到浏览器。</p>
  </section>;
}
