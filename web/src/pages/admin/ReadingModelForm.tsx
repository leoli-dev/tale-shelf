import {useEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {json,type Api} from '../../features/library/data';
import {validModel,validServiceUrl,readingCatalog,type ReadingCatalog,type ReadingModel,type ReadingEdit} from '../../features/tts/reading-ai';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {detectorAddress,detectorEndpoint} from './hanziflow';

export type Service=NonNullable<ReadingEdit['service']>;
export const serviceDefaults={
  local:{name:'本地 LLM',base_url:'',model:''},
  openai:{name:'OpenAI 官方 API',base_url:'https://api.openai.com/v1',model:'gpt-6-luna'},
  deepseek:{name:'DeepSeek',base_url:'https://api.deepseek.com',model:''},
  hanziflow:{name:'HanziFlow',base_url:'',model:'hanziflow'},
};
export function modelEdit(saved:ReadingModel|null,service:Service='openai'):ReadingEdit{
  if(!saved)return {...serviceDefaults[service],service,api_key_action:'keep',enabled:true,shared:false,max_output_tokens:1536,timeout_seconds:60};
  const {name,model,max_output_tokens,timeout_seconds,enabled,shared,base_url}=saved;
  if(saved.service==='archived')throw Error('archived connection');
  return {service:saved.service,base_url,name,model,max_output_tokens,timeout_seconds,enabled,shared,api_key_action:'keep'};
}
type Props={api:Api;saved:ReadingModel|null;service:Service;busy:boolean;save:(edit:ReadingEdit)=>void;cancel:()=>void;onRevoke:()=>void};

export function ReadingModelForm({api,saved,service,busy,save,cancel,onRevoke}:Props){
  const [form,setForm]=useState(()=>modelEdit(saved,service));
  const hf=service==='hanziflow',editableUrl=service==='local'||hf;
  const input=form.base_url?.trim().replace(/\/+$/,'')??'';
  const detector=hf?detectorAddress(input,saved?.base_url):null;
  const base=detector?.base??input;
  const changed=!!saved?.has_api_key&&form.api_key_action==='keep'&&base!==saved.base_url;
  const invalidUrl=!validServiceUrl(base);
  const [catalog,setCatalog]=useState<ReadingCatalog|null>(null);
  const [checking,setChecking]=useState(false);
  const [error,setError]=useState('');
  const [custom,setCustom]=useState(false);
  const pending=useRef<AbortController|null>(null);
  useEffect(()=>()=>{pending.current?.abort();},[]);
  const change=(d:Partial<ReadingEdit>)=>setForm(f=>({...f,...d}));
  const hasKey=!!form.api_key?.trim()||!!saved?.has_api_key&&form.api_key_action==='keep';
  const clear=form.api_key_action==='clear';
  const locked=busy||checking;
  const model=form.model.trim(),name=form.name.trim();
  const invalidKey=!!form.api_key&&!/^[!-~]+$/.test(form.api_key.trim());
  const invalidName=name.startsWith('sk-');
  const invalidModel=!!model&&!validModel(model);
  const invalid=invalidUrl||changed||!name||!model||invalidKey||invalidModel||invalidName||!hf&&!hasKey&&(!saved||form.enabled);
  const options=catalog?.models??[serviceDefaults[service].model].filter(Boolean);
  const listed=options.includes(model);
  const mode=!form.enabled?'off':form.shared?'shared':'admin';
  function updateUrl(value:string){
    change({base_url:value,api_key:undefined,api_key_action:clear?'clear':'keep'});
    setCatalog(null);setCustom(false);setError('');
  }
  function updateKey(key:string,remove=false){
    setCatalog(null);setError('');setCustom(false);
    change({api_key:key.trim()?key:undefined,api_key_action:remove?'clear':key.trim()?'replace':'keep',
      ...(remove?{enabled:false,shared:false}:{})});
  }
  async function verify(){
    if(!hasKey||locked||pending.current||invalidKey)return;
    const op=new AbortController();
    pending.current=op;setError('');setChecking(true);setCatalog(null);
    try{
      if(changed||invalidUrl||hf)return;
      const data=form.api_key?{api_key:form.api_key.trim(),service,base_url:base}:{profile_id:saved?.id,profile_version:saved?.version};
      const value=await api.request('/admin/reading-models/verify',{method:'POST',signal:op.signal,authorizationFeedback:'caller',...json(data)});
      if(op.signal.aborted)return;
      const result=readingCatalog(value);
      setCatalog(result);
      setCustom(!result.models.includes(model));
    }catch(e){
      if(op.signal.aborted)return;
      if(e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session')){onRevoke();return;}
      setError(e instanceof ApiError&&e.status===412?'设置已变化，请取消编辑并重新读取。':
        e instanceof ApiError?e.message:'未能获取模型列表，可以手动填写模型 ID。');
    }finally{
      if(!op.signal.aborted){pending.current=null;setChecking(false);}
    }
  }
  return <form autoComplete="off" onSubmit={e=>{
    e.preventDefault();
    if(!invalid&&!locked)save({...form,name,model,base_url:base,api_key:form.api_key?.trim()});
  }}>
    <fieldset disabled={locked} className="stt-fields">
      <h3>{serviceDefaults[service].name} · {saved?'编辑连接':'新建连接'}</h3>
      <div className="reading-key">
        <label className="p0-label">API 根地址（Base URL）
          <input type="url" className="p0-input" required readOnly={!editableUrl} placeholder={hf?'http://host:3916/v1':'http://host:port/v1'}
            maxLength={512} autoCapitalize="none" spellCheck={false} value={form.base_url}
            onChange={e=>updateUrl(e.target.value)}/>
        </label>
        {hf&&<>
          {detector?.suggestV1?<><p className="reading-warning">已保存的地址缺少 /v1。使用标准接口时请补上，使用自定义根路径可保留原值。</p>
            <Button onClick={()=>updateUrl(base+'/v1')}>补上 /v1</Button></>
            :<p className="p0-help">标准根地址以 /v1 结尾。新地址只填主机和端口会自动补上 /v1，也可粘贴完整接口地址。</p>}
          {!invalidUrl&&<p className="p0-help">实际请求地址 <bdi>{detectorEndpoint(base)}</bdi></p>}
        </>}
        <p className="p0-help">{editableUrl?<>{!hf&&'服务会在此地址后添加 /models 或 /chat/completions。'}HTTP 仅适合可信内网，会明文传输密钥和内容。</>:'官方接口地址固定。'}</p>
        {changed&&<p role="alert">地址已更改。请重新输入密钥或清除原密钥。</p>}
        <label className="p0-label" htmlFor="reading-key">API 密钥{hf&&"（可选）"}</label>
        <div className="reading-key-entry">
          <input className="p0-input" id="reading-key" type="password" autoComplete="new-password" maxLength={4096}
            autoCapitalize="none" spellCheck={false} value={form.api_key??''} aria-invalid={invalidKey} disabled={clear}
            placeholder={clear?'保存后清除':saved?.has_api_key?'已加密保存，留空保留':'粘贴项目的 API 密钥'}
            onChange={e=>updateKey(e.target.value)}/>
          {!hf&&<Button disabled={!hasKey||locked||invalidKey||changed||invalidUrl} title={!hasKey?'请先输入密钥':undefined} onClick={()=>void verify()}>
            <Icon name="refresh"/>&nbsp;{checking?'正在验证…':'验证密钥并获取模型'}
          </Button>}
        </div>
        <p className="p0-help">{hf?'使用 IP 白名单时可留空。请放行 TaleShelf 的 API 和生成服务所在机器的出口 IP。':'验证时仅查询上方地址的模型列表。'}密钥在服务器加密存储。{service==='openai'&&<a href="https://platform.openai.com/api-keys" target="_blank" rel="noopener noreferrer">管理 API 密钥</a>}</p>
        {invalidKey&&<p role="alert">请检查密钥内是否有空格或非英文字符。</p>}
        {saved?.has_api_key&&<Button disabled={locked} onClick={()=>updateKey('',!clear)}>{clear?'取消清除':'清除已保存密钥'}</Button>}
        {error&&<p className="reading-warning" role="alert">{error}</p>}
        {catalog&&<p className="reading-verified" role="status"><Icon name="check"/> 密钥验证通过 · {catalog.models.length} 个候选模型 · {catalog.latency_ms} 毫秒</p>}
      </div>
      <div className="stt-form-grid">
        <div><label className="p0-label">显示名称
          <input className="p0-input" required maxLength={64} value={form.name} aria-invalid={invalidName} onChange={e=>change({name:e.target.value})}/>
        </label></div>
        {!hf&&<><div><label className="p0-label">默认模型
          <select className="p0-select" value={custom||!listed?'':model} onChange={e=>{
            const next=e.target.value;setCustom(!next);if(next)change({model:next});
          }}>
            {options.map(id=><option value={id} key={id}>{id}</option>)}
            <option value="">手动填写模型 ID</option>
          </select>
        </label></div>
        {(custom||!listed)&&<div className="stt-full"><label className="p0-label">模型 ID
          <input className="p0-input" required spellCheck={false} autoCapitalize="none" maxLength={256}
            value={form.model} aria-invalid={invalidModel} onChange={e=>{setCustom(true);change({model:e.target.value});}}/>
        </label></div>}
        <div className="stt-full">
          {invalidName||invalidModel?<p role="alert">请检查名称与模型 ID。密钥只能填入密钥框。</p>:
            <p className="p0-help">{catalog&&!listed?'当前模型不在候选列表。':''}用于测试和手动注音。分句、自动注音和综合分析使用「智能工作流」中指定的模型。</p>}
        </div>
        </>}<div className="stt-full"><label className="p0-label">使用范围
          <select className="p0-select" value={mode} onChange={e=>change({enabled:e.target.value!=='off',shared:e.target.value==='shared'})}>
            <option value="off">{hf?'停用':'停用 · 仅测试'}</option>
            <option value="admin" disabled={!hf&&!hasKey}>仅管理员</option>
            <option value="shared" disabled={!hf&&!hasKey}>所有用户</option>
          </select></label>
          <p className={form.shared?'reading-warning':'p0-help'}>{form.shared?hf?'所有用户均可在授权范围内将合成音频发送给此发音检测服务。':'所有用户均可在授权范围内使用此连接。云端用量由该服务的项目承担。':
            clear?'保存会同时停用此连接并清除密钥。':'普通用户无法使用仅限管理员的连接。'}</p>
        </div>
        <div className="stt-full"><details>
          <summary>请求限制 · 超时 {form.timeout_seconds} 秒</summary>
          <div className="stt-form-grid">
            {!hf&&<div><label className="p0-label">输出上限（tokens）
              <input className="p0-input" required type="number" min={128} max={8192} value={form.max_output_tokens||''}
                onChange={e=>change({max_output_tokens:Number(e.target.value)})}/>
            </label></div>
            }<div><label className="p0-label">超时（秒）
              <input className="p0-input" required type="number" min={5} max={300} value={form.timeout_seconds||''}
                onChange={e=>change({timeout_seconds:Number(e.target.value)})}/>
            </label></div>
          </div>
          {!hf&&<p className="p0-help">网络超时后，云端请求仍可能计费。</p>}
        </details></div>
      </div>
    </fieldset>
    <div className="stt-foot"><p className="hint">保存配置不会调用模型。</p>
      <div className="stt-actions"><Button disabled={busy} onClick={cancel}>取消</Button>
        <Button type="submit" variant="primary" disabled={locked||invalid} title={invalid?'请填写完整的连接配置':undefined}>{busy?'正在保存…':'保存连接'}</Button>
      </div>
    </div>
  </form>;
}
