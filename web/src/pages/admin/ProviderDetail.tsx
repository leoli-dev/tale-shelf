import {compatibleVoice} from '../../features/tts/presets';
import {SectionLinks} from './SectionLinks';
import {usePageTrail} from '../../features/navigation/TrailProvider';
import {createPortal} from 'react-dom';
import {useEffect,useLayoutEffect,useRef,useState,type FormEvent} from 'react';
import type {RouteProps} from '../../routes';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {Sheet} from '../../ui/Sheet';
import {PresetList,type PresetRequest} from './PresetList';
import {Banner} from '../../ui/Banner';
import {ActionMenu} from '../../ui/ActionMenu';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {ManualVoiceSheet} from './ManualVoiceSheet';
import {ProviderStatus} from './Providers';
import {parseKinds,type Kind,parseProvider,parseItems,parseModel,record,relative,type Provider,type Model,type Voice} from '../../features/tts/types';
import {sortModels} from '../../features/tts/voice-catalog';
import {VoiceBrowser} from '../../features/tts/VoiceBrowser';
import {createModelReadGuard} from '../../features/tts/model-read-guard';
import {useVoiceInventory} from '../../features/tts/useVoices';
import {factoryOrigin} from '../../features/tts/factory';
import {FactoryModels} from './FactoryModels';
import '../../ui/Form.css';
import './Users.css';
import './ProviderDetail.css';
export function ProviderDetail({api,params,headerActions}:RouteProps){
 const [kindInfo,setKindInfo]=useState<Kind|null>(null);
 const id=params.id;const [provider,setProvider]=useState<Provider|null>(null),[models,setModels]=useState<Model[]>([]),[error,setError]=useState(''),[busy,setBusy]=useState(''),[notice,setNotice]=useState(''),[voiceReload,setVoiceReload]=useState(0),[connectionOpen,setConnectionOpen]=useState(false),[presetRequest,setPresetRequest]=useState<PresetRequest|null>(null),[manualSheet,setManualSheet]=useState(false),[confirm,setConfirm]=useState<'provider'|Voice|null>(null),[dialogError,setDialogError]=useState(''),[providerImpact,setProviderImpact]=useState<number|null>(null);
 const [authMode,setAuthMode]=useState('bearer');const [label,setLabel]=useState(''),[url,setUrl]=useState(''),[secret,setSecret]=useState(''),[concurrency,setConcurrency]=useState('2'),[chunk,setChunk]=useState('500'),[timeout,setTimeoutValue]=useState('60'),[useCustomCa,setUseCustomCa]=useState(false),[connectionError,setConnectionError]=useState('');const [connectionConfirm,setConnectionConfirm]=useState<{title:string;body:Record<string,unknown>}|null>(null),[toggleConfirm,setToggleConfirm]=useState(false);const pageFocus=useRef<HTMLElement>(null),connectionSaving=useRef(false);
 useEffect(()=>{let active=true;void api.request('/admin/tts/kinds').then(parseKinds).then(k=>{if(active)setKindInfo(k.find(v=>v.kind===provider?.kind)??null);}).catch(()=>{if(active)setError('语音来源没有加载出来，请刷新页面重试。');});return()=>{active=false;};},[api,provider?.kind]);
 const modelReads=useRef(createModelReadGuard());
 const pageAlive=useRef(true);
 useLayoutEffect(()=>{pageAlive.current=true;return()=>{pageAlive.current=false;};},[]);
 function publishModels(items:Model[]){if(pageAlive.current)setModels(sortModels(items));}
 const inventory=useVoiceInventory(api,id,voiceReload);
 const voiceChoices=inventory.rows??[];
 function apply(p:Provider,reset=false){setProvider(p);if(!reset)return;setAuthMode(p.settings.auth_header==='pin'?'pin':'bearer');setLabel(p.label);setUrl(p.base_url);setConcurrency(String(p.max_concurrency));setChunk(String(p.chunk_chars));setTimeoutValue(String(p.request_timeout_s));setUseCustomCa(p.settings.use_custom_ca===true);setSecret('');}
 async function load(){const read=modelReads.current.begin();const [p,m]=await Promise.all([api.request('/admin/tts/providers/{id}',{pathParams:{id}}),api.request('/admin/tts/providers/{id}/models',{pathParams:{id}})]);apply(parseProvider(p));if(modelReads.current.accepts(read))publishModels(parseItems(m,parseModel));}
 useEffect(()=>{let current=true;const read=modelReads.current.begin();void Promise.all([api.request('/admin/tts/providers/{id}',{pathParams:{id}}),api.request('/admin/tts/providers/{id}/models',{pathParams:{id}})]).then(([p,m])=>{if(current){apply(parseProvider(p),true);if(modelReads.current.accepts(read))publishModels(parseItems(m,parseModel));}}).catch(()=>{if(current)setError('语音来源没有加载出来，请刷新页面重试。');});return()=>{current=false;};},[api,id]);
 async function patchProvider(body:Record<string,unknown>,reset=false){if(!provider)return;const p=parseProvider(await api.request('/admin/tts/providers/{id}',{method:'PATCH',pathParams:{id},headers:{'content-type':'application/json','If-Match':`"${provider.version}"`},body:JSON.stringify(body)}));apply(p,reset);}
 function connectionDraft():{error?:string;body?:Record<string,unknown>;confirm?:{title:string;body:Record<string,unknown>}}|null{
  if(!provider)return null;
  if(provider.kind==='factory'){
   if(!label.trim()||Array.from(label).length>80)return {error:'名称须为 1–80 个字符。'};
   const origin=factoryOrigin(url);
   if(!origin)return {error:'请填写来源根地址或 /v1 地址，例如 https://factory.example.com。'};
   const currentCa=provider.settings.use_custom_ca===true;
   const targetChanged=origin!==provider.base_url||useCustomCa!==currentCa;
   const labelChanged=label.trim()!==provider.label;
   const secretValue=secret.trim();
   if((targetChanged||!provider.has_secret)&&!secretValue)return {error:targetChanged?'修改地址或专属 CA 设置后，需要重新填写认证密钥。':'请填写认证密钥。'};
   const body:Record<string,unknown>={};
   if(labelChanged)body.label=label.trim();
   if(targetChanged){body.base_url=origin;body.settings={use_custom_ca:useCustomCa};}
   if(secretValue)body.secret=secretValue;
   if(!Object.keys(body).length)return {error:'没有修改，无需保存。'};
   return {body,confirm:labelChanged&&!secretValue&&provider.enabled?{title:'修改来源名称？',body}:undefined};
  }
  const currentAuth=provider.settings.auth_header==='pin'?'pin':'bearer';
  const body:Record<string,unknown>={};
  if(label.trim()!==provider.label)body.label=label.trim();
  if(!provider.base_url.startsWith('internal:')&&url.trim()!==provider.base_url)body.base_url=url.trim();
  if(provider.kind==='voicestudio'&&authMode!==currentAuth)body.settings={auth_header:authMode};
  if(Number(concurrency)!==provider.max_concurrency)body.max_concurrency=Number(concurrency);
  if(Number(chunk)!==provider.chunk_chars)body.chunk_chars=Number(chunk);
  if(Number(timeout)!==provider.request_timeout_s)body.request_timeout_s=Number(timeout);
  if(secret)body.secret=secret;
  if(!Object.keys(body).length)return {error:'没有修改，无需保存。'};
  return {body};
 }
 async function saveConnection(body:Record<string,unknown>){
  if(!provider||connectionSaving.current||busy)return;
  connectionSaving.current=true;setBusy('connection');setConnectionError('');
  try{
   await patchProvider(body,true);
   setNotice('已保存');setConnectionConfirm(null);setConnectionOpen(false);
  }catch(e){
   const status=e instanceof ApiError?e.status:undefined;
   setConnectionError(status===412?'来源已在别处修改，请刷新页面后重新保存。':status===409?'来源还有未完成或待清理的任务，请先在生成队列中处理。':status===503?`服务器没有配置密钥环，暂时不能保存${provider.kind==='factory'?'认证密钥':' API key'}。`:'请检查连接设置后重试。');
  }finally{connectionSaving.current=false;setConnectionConfirm(null);setBusy('');}
 }
 async function connection(e:FormEvent){
  e.preventDefault();if(busy||connectionSaving.current)return;setConnectionError('');
 const draft=connectionDraft();
  if(!draft)return;
  if(draft.error){setConnectionError(draft.error);return;}
  if(!draft.body)return;
  if(draft.confirm){setConnectionConfirm(draft.confirm);return;}
  await saveConnection(draft.body);
 }
 async function changeClone(model:Model,value:string){
  if(busy)return;
  setBusy(model.id);setError('');setNotice('');
  try{
   await api.request('/admin/tts/models/{id}',{method:'PATCH',pathParams:{id:model.id},headers:{'Content-Type':'application/json'},body:JSON.stringify({clone_enabled:value==='auto'?null:value==='on'})});
   await load();
   setNotice('已更新个人参考声音权限。');
  }catch{setError('未能确认模型权限，请刷新后重试。');}
  finally{setBusy('');}
 }
 async function action(kind:'test'|'refresh'|'toggle'){
  if(busy)return;setBusy(kind);setError('');setNotice('');
  try{
   if(kind==='toggle')await patchProvider({enabled:!provider?.enabled});
   else if(kind==='test'){await api.request('/admin/tts/providers/{id}/test',{method:'POST',pathParams:{id}});await load();if(provider?.kind==='factory')setNotice('连接测试已完成，请查看来源状态。');}
   else{const r=await api.request('/admin/tts/providers/{id}/refresh',{method:'POST',pathParams:{id}});if(!record(r)||!['models_total','models_new','models_missing','voices_total'].every(k=>Number.isSafeInteger(r[k])))throw Error();setNotice(`目录已刷新：共 ${r.models_total} 个模型，新增 ${r.models_new} 个，${r.models_missing} 个不再提供；声音 ${r.voices_total} 个。`);setVoiceReload(v=>v+1);await load();}
  }catch(e){setError(kind==='test'&&e instanceof ApiError&&e.status===409?'来源还有未完成或待清理的任务，请稍后在生成队列处理后再试。':'操作没有完成，请刷新页面重试。');}finally{setBusy('');}
 }
 async function remove(){if(!confirm||busy||!provider||(confirm==='provider'&&inventory.rows===null))return;setBusy('delete');setDialogError('');try{if(confirm==='provider'){const result=await api.request('/admin/tts/providers/{id}',{method:'DELETE',pathParams:{id},headers:{'If-Match':`"${provider.version}"`},query:providerImpact===null?undefined:{confirm:'true',affected_books:String(providerImpact)}});if(record(result)&&result.deleted===false&&Number.isSafeInteger(result.affected_books)){setProviderImpact(Number(result.affected_books));return;}window.location.assign('/admin/providers');}else{await api.request('/admin/tts/voices/{id}',{method:'DELETE',pathParams:{id:confirm.id}});setConfirm(null);setVoiceReload(v=>v+1);await load();}}catch(e){setDialogError(e instanceof ApiError&&e.status===409?'还有排队或生成中的任务在使用这个来源，请先在「生成队列」里处理。':'删除没有完成，请刷新页面重试。');}finally{setBusy('');}}
 const voiceCount=voiceChoices.length;
 usePageTrail({providerName:provider?.label});
 if(!provider)return <section>{error?<Banner kind="warn">{error}</Banner>:<p role="status">正在读取语音来源…</p>}</section>;
 const isFactory=provider.kind==='factory';
 const maxChunk=kindInfo?.max_chunk_chars;
 const connectionFormChanged=isFactory
  ?label.trim()!==provider.label||url.trim()!==provider.base_url||useCustomCa!==(provider.settings.use_custom_ca===true)||secret.trim()!==''
  :label.trim()!==provider.label||(!provider.base_url.startsWith('internal:')&&url.trim()!==provider.base_url)||(provider.kind==='voicestudio'&&authMode!==(provider.settings.auth_header==='pin'?'pin':'bearer'))||Number(concurrency)!==provider.max_concurrency||Number(chunk)!==provider.chunk_chars||Number(timeout)!==provider.request_timeout_s||secret!=='';
 return <section className="provider-detail" ref={pageFocus} tabIndex={-1} aria-label="来源详情">{headerActions&&createPortal(<><span className="provider-header-status"><ProviderStatus provider={provider}/></span><Button className="provider-header-test" aria-label={busy==='test'?'正在测试…':'测试连接'} disabled={!!busy} onClick={()=>void action('test')}><Icon name="refresh"/><span>{busy==='test'?'正在测试…':'测试连接'}</span></Button><ActionMenu label="来源操作：停用、删除" disabled={!!busy} disabledReason={busy?'正在处理，请稍候':undefined}><Button onClick={()=>{if(isFactory&&provider.enabled){setToggleConfirm(true);return;}void action('toggle');}}>{provider.enabled?'停用':'启用'}</Button><Button disabled={inventory.rows===null} title={inventory.rows===null?inventory.error||'正在读取声音数量，请稍候':undefined} onClick={()=>{setConfirm('provider');setProviderImpact(null);setDialogError('');}}>删除来源</Button></ActionMenu></>,headerActions)}{error&&<Banner kind="warn">{error}</Banner>}<SectionLinks page="provider" factory={isFactory}/><section id="connection" tabIndex={-1} className="p0-card provider-connection"><div><h2>连接</h2><p><ProviderStatus connection provider={provider}/> {relativeCheck(provider.health_checked_at_ms)} 检查 · {provider.base_url} · {isFactory?`同时生成 1 · ${provider.settings.use_custom_ca===true?'使用专属根证书':'使用系统信任证书'}`:`同时生成 ${provider.max_concurrency} · 每块 ${provider.chunk_chars.toLocaleString('zh-CN')} 字`}</p>{isFactory&&provider.health_message&&<p className="p0-help" role="status">{provider.health_message}</p>}</div><Button onClick={()=>{apply(provider,true);setConnectionError('');setConnectionConfirm(null);setConnectionOpen(true);}}><Icon name="edit"/>&nbsp;编辑连接</Button></section>{provider.catalog_error&&<Banner kind="warn">刷新目录失败：{provider.catalog_error}</Banner>}{notice&&<Banner icon="refresh">{notice}</Banner>}{isFactory?<FactoryModels api={api} models={models} onChanged={load} sourceEnabled={provider.enabled}/>:<>
{models.some(m=>m.clone_supported)&&<section className="p0-card clone-access"><h2>个人参考声音</h2>
 <p className="p0-help">跟随预设时，至少要有一个可用的公开预设。独立开放后，用户可直接选择模型和自己的录音。停用来源会同时停用所有模型。</p>
 {models.filter(m=>m.clone_supported).map(m=><label key={m.id}>{m.display_name}{!m.present?'（目录已移除）':''}
 <select className="p0-select" disabled={!!busy} value={m.clone_enabled==null?'auto':m.clone_enabled?'on':'off'} onChange={e=>void changeClone(m,e.target.value)}>
 <option value="auto">跟随公开预设</option><option value="on" disabled={!m.present}>独立开放</option><option value="off">关闭</option>
 </select></label>)}</section>}<PresetList api={api} provider={provider} models={models} voices={voiceChoices} generation={voiceReload} request={presetRequest} busy={!!busy} onRefresh={()=>void action('refresh')}/></>}
{connectionOpen&&<Sheet open title="编辑连接" subtitle={provider.label} closeDisabled={busy==='connection'} onClose={()=>setConnectionOpen(false)}><form onSubmit={e=>void connection(e)}><fieldset disabled={!!busy} title={busy?'正在处理，请稍候':undefined}>{isFactory?<div className="p0-grid2">
  <div><label className="p0-label" htmlFor="connection-name">名称</label><input id="connection-name" className="p0-input" required maxLength={80} value={label} onChange={e=>setLabel(e.target.value)}/></div>{!provider.base_url.startsWith('internal:')&&<div><label className="p0-label" htmlFor="connection-url">{isFactory?'后端可达地址':'地址'}</label><input id="connection-url" className="p0-input" value={url} onChange={e=>setUrl(e.target.value)} placeholder={isFactory?'https://factory.example.com 或 …/v1':undefined}/>{isFactory&&<p className="p0-help">修改地址或专属 CA 设置后需重新填写认证密钥。原文和 JSON 配置分别按 16 MiB 文件字节计算（含起始 BOM）。</p>}</div>}
  <div><label className="p0-check"><input type="checkbox" checked={useCustomCa} onChange={e=>setUseCustomCa(e.target.checked)}/><span>使用专属根证书（后端需已挂载 Factory CA 证书）</span></label><p className="p0-help">切换地址或 CA 开关时必须重新输入认证密钥。</p></div>
  <div><label className="p0-label" htmlFor="connection-key">认证密钥（Bearer）</label><input id="connection-key" className="p0-input" type="password" autoComplete="new-password" placeholder={provider.has_secret?'已设置，留空表示不修改；改址或改 CA 时必填':'粘贴 Factory 服务密钥'} value={secret} onChange={e=>setSecret(e.target.value)}/><p className="p0-help">不回填原密钥；留空且地址和 CA 未变更时保持现有密钥。</p></div>
 </div>:<div className="p0-grid2"><div><label className="p0-label" htmlFor="connection-name">名称</label><input id="connection-name" className="p0-input" required maxLength={80} value={label} onChange={e=>setLabel(e.target.value)}/></div>{!provider.base_url.startsWith('internal:')&&<div><label className="p0-label" htmlFor="connection-url">地址</label><input id="connection-url" className="p0-input" value={url} onChange={e=>setUrl(e.target.value)}/></div>}{provider.kind==='voicestudio'&&<div><label className="p0-label" htmlFor="connection-auth">鉴权方式</label><select id="connection-auth" className="p0-select" value={authMode} onChange={e=>setAuthMode(e.target.value)}><option value="bearer">Bearer (API key)</option><option value="pin">PIN</option></select></div>}{kindInfo?.needs_secret&&<div><label className="p0-label" htmlFor="connection-key">{provider.kind==='voicestudio'&&authMode==='pin'?'PIN':'API key'}</label><input id="connection-key" className="p0-input" type="password" autoComplete="new-password" placeholder={provider.has_secret?'已设置，留空表示不修改':(provider.kind==='voicestudio'&&authMode==='pin'?'粘贴 PIN':'粘贴 API key')} value={secret} onChange={e=>setSecret(e.target.value)}/></div>}<div><label className="p0-label" htmlFor="connection-concurrency">同时生成数</label><input id="connection-concurrency" className="p0-input num" type="number" required min={1} max={16} value={concurrency} onChange={e=>setConcurrency(e.target.value)}/>{provider.kind==='voicestudio'&&<p className="p0-help">VoiceStudio 建议 1，切换模型时它会重新加载引擎。</p>}</div><div><label className="p0-label" htmlFor="connection-chunk">每块字数</label><input id="connection-chunk" className="p0-input num" type="number" required min={100} max={maxChunk} value={chunk} onChange={e=>setChunk(e.target.value)}/><p className="p0-help">{maxChunk?`上限 ${maxChunk}。`:'正在读取分块上限…'}</p></div><div><label className="p0-label" htmlFor="connection-timeout">单次请求超时（秒）</label><input id="connection-timeout" className="p0-input num" type="number" required min={10} max={1800} value={timeout} onChange={e=>setTimeoutValue(e.target.value)}/></div></div>}{connectionError&&<p role="alert" className="p0-help tts-field-error">{connectionError}</p>}<div className="provider-actions"><Button type="submit" variant="primary" disabled={!!busy||!connectionFormChanged} title={!connectionFormChanged?'没有修改':busy?'正在处理，请稍候':undefined}>{busy==='connection'?'正在保存…':'保存'}</Button></div></fieldset></form></Sheet>}{!isFactory&&<><VoiceBrowser key={id} api={api} provider={provider} models={models} generation={voiceReload} busy={!!busy} catalogCount={inventory.rows===null?null:voiceCount} catalogError={inventory.error} onUse={v=>{const model=models.find(m=>m.present&&compatibleVoice(m,v.voice_key)&&(v.model_key===''||m.model_key===v.model_key));setPresetRequest({model,voice:v,serial:Date.now()});}} showKinds={voiceChoices.some(v=>v.kind!=='builtin')} onAdd={()=>setManualSheet(true)} onRemove={v=>{setConfirm(v);setDialogError('');}} onSaved={async()=>{setVoiceReload(v=>v+1);await load();}}/> {manualSheet&&<ManualVoiceSheet api={api} providerId={id} models={models} onClose={()=>setManualSheet(false)} onSaved={()=>setVoiceReload(v=>v+1)}/>} </>}{confirm&&<ConfirmDialog open onClose={()=>setConfirm(null)} onConfirm={()=>void remove()} busy={busy==='delete'} confirmDisabled={confirm==='provider'&&inventory.rows===null} disabledReason={inventory.error||'正在读取声音数量，请稍候'} title={confirm==='provider'?'删除这个语音来源？':'删除这个手动添加的声音？'} subtitle={confirm==='provider'?provider.label:confirm.display_name} label={confirm==='provider'?'永久删除':'删除'}><p>{confirm==='provider'?inventory.rows===null?'正在读取声音数量，请稍候。':isFactory?`将删除它的 ${provider.model_count} 个静态模型和全部权限设置，无法恢复。个人参考声音不会被删除。`:`将删除它的 ${provider.model_count} 个模型和 ${voiceCount} 个声音设置，无法恢复。`:'删除后不能再选择这个声音，已经生成的音频不受影响。'}</p>{confirm==='provider'&&providerImpact!==null&&<p role="status">当前有 {providerImpact} 本书引用这个来源的预设，删除后将跟随全站默认。请再次确认。</p>}{dialogError&&<Banner kind="warn">{dialogError}</Banner>}</ConfirmDialog>}{connectionConfirm&&<ConfirmDialog open onClose={()=>setConnectionConfirm(null)} onConfirm={()=>void saveConnection(connectionConfirm.body)} busy={busy==='connection'} title={connectionConfirm.title} subtitle={provider.label} label="保存并继续"><p>保存后会更新来源版本，影响该来源下的所有用户和模型。未完成、可重试以及已生成待入库的任务会被取消，并安排清理来源副本。已入库音频和个人参考声音不受影响。</p></ConfirmDialog>}{toggleConfirm&&<ConfirmDialog open onClose={()=>setToggleConfirm(false)} onConfirm={()=>{setToggleConfirm(false);void action('toggle');}} busy={!!busy} title="停用这个来源？" subtitle={provider.label} label="停用"><p>停用会影响该来源下的所有用户和模型。未完成、可重试以及已生成待入库的任务会被取消，并安排清理来源副本。已入库音频不受影响。</p></ConfirmDialog>}</section>;
}

function relativeCheck(value:number|null){return relative(value);}
