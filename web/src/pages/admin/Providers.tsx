import {ApiError} from '../../api/client';
import {WorkflowEditor} from './WorkflowEditor';
import {createPortal} from 'react-dom';
import {useEffect,useState} from 'react';
import type {RouteProps} from '../../routes';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {StatusChip} from '../../ui/StatusChip';
import {Banner} from '../../ui/Banner';
import {AddProviderSheet} from './AddProviderSheet';
import {ReadingModelsCard} from './ReadingModelsCard';

import {parseItems,parseProvider,relative,healthText,type Provider} from '../../features/tts/types';
import '../../ui/Form.css';
import './Users.css';
import './Providers.css';
export function ProviderStatus({provider:p,connection=false}:{provider:Provider;connection?:boolean}){return <StatusChip kind={!p.enabled||p.health_status==='unknown'?'':p.health_status==='auth_failed'?'auth':p.health_status==='ok'?'ok':p.health_status==='offline'?'offline':'error'}>{p.enabled?connection&&p.health_status==='ok'?'连接正常':healthText[p.health_status]:'已停用'}</StatusChip>;}
const tabs={workflow:'智能工作流',speech:'AI 服务商',synthesis:'语音合成 TTS',recognition:'语音识别 STT'};
type Tab=keyof typeof tabs;
function currentTab():Tab{
  const key=typeof location==='undefined'?'':location.hash.slice(1);
  return key==='pronunciation'?'speech':key==='captions'?'recognition':Object.hasOwn(tabs,key)?key as Tab:'workflow';
}
export function Providers({api,headerActions}:RouteProps){
 const [tab,setTab]=useState(currentTab),[dirty,setDirty]=useState(false);
 function go(next:Tab){
   if(next===tab)return;
   if(dirty&&!window.confirm('切换页面会丢弃未保存的更改。继续吗？'))return;
   setDirty(false);setTab(next);
   if(typeof location!=='undefined')history.replaceState(history.state,'','#'+next);
 }
 useEffect(()=>{
   if(typeof window==='undefined')return;
   const update=()=>{const next=currentTab();if(!dirty)setTab(next);};
   window.addEventListener('hashchange',update);
   return ()=>window.removeEventListener('hashchange',update);
 },[dirty]);
 const [denied,setDenied]=useState(false);
 function revoke(){setDenied(true);setItems(null);setOpen(false);}
 const [items,setItems]=useState<Provider[]|null>(null),[error,setError]=useState(''),[open,setOpen]=useState(false);
 useEffect(()=>{setDenied(false);let current=true;void api.request('/admin/tts/providers').then(v=>{if(current)setItems(parseItems(v,parseProvider));}).catch(e=>{if(current&&e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session'))revoke();else if(current)setError('语音来源没有加载出来，请刷新页面重试。');});return()=>{current=false;};},[api]);
 if(denied)return <Banner kind="warn">没有操作权限，请使用管理员账号打开此页面。</Banner>;
 return <section className="providers" aria-label="语音与 AI">
   {tab==='synthesis'&&headerActions&&createPortal(<Button variant="primary" onClick={()=>setOpen(true)}><Icon name="plus"/>&nbsp;添加来源</Button>,headerActions)}
   <nav className="flow-tabs" aria-label="语音与 AI 设置">
     {Object.entries(tabs).map(([key,name])=><button type="button" key={key} aria-current={key===tab?'page':undefined} onClick={()=>go(key as Tab)}>{name}</button>)}
   </nav>
   {tab==='workflow'&&<WorkflowEditor api={api} go={go} onRevoke={revoke} onDirty={setDirty}/>}
   {tab==='speech'&&<ReadingModelsCard api={api} onRevoke={revoke} onDirty={setDirty}/>}
   {tab==='synthesis'&&<section id="synthesis" tabIndex={-1} className="p0-card providers-tts" aria-label="语音合成来源"><h2>语音合成来源（TTS）</h2><p>配置云端、局域网或 Speech Factory 整节生成来源；普通用户只能看到已启用的生成预设和有权限的个人声音模型。</p>{error?<Banner kind="warn">{error}</Banner>:items===null?<p role="status">正在读取语音来源…</p>:items.length===0?<p className="providers-empty">还没有语音来源。添加后，普通用户就能在生成面板里选择已启用的预设或模型。</p>:<div className="providers-list">{items.map(p=>{const count=p.kind==='factory'?`${p.enabled_model_count}/${p.model_count} 个模型可选`:`${p.enabled_preset_count??0} 个预设启用`;return <a className="p0-prow" href={`/admin/providers/${p.id}`} key={p.id}><span className="kind"><Icon name={p.kind==='fake'||p.kind==='voicestudio'?'server':'cloud'}/></span><span className="grow"><b>{p.label}</b><small>{p.kind_display_name}　{p.kind==='fake'?'内置':p.base_url}</small><small className="providers-mobile-count">{count}</small></span><ProviderStatus provider={p}/><span className="side">{count}<br/>{p.kind==='factory'?'目录为内置静态模型':'目录 '+relative(p.catalog_refreshed_at_ms)+'刷新'}</span><Icon name="arrow"/></a>;})}</div>}</section>}
   {tab==='recognition'&&<WorkflowEditor api={api} go={go} onRevoke={revoke} routing onDirty={setDirty}/>}
   {open&&<AddProviderSheet api={api} onClose={()=>setOpen(false)}/>}
 </section>;
}
