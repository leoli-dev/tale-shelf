import {useEffect,useId,useState,type FormEvent} from 'react';
import {ApiError} from '../../api/client';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {ChoiceList} from '../../ui/ChoiceList';
import {parseKinds,parseProvider,type Kind,type Api} from '../../features/tts/types';
import {factoryOrigin} from '../../features/tts/factory';
import './AddProviderSheet.css';
export function AddProviderSheet({api,onClose}:{api:Api;onClose:()=>void}){
 const [kinds,setKinds]=useState<Kind[]|null>(null),[selected,setSelected]=useState(''),[label,setLabel]=useState(''),[url,setUrl]=useState(''),[secret,setSecret]=useState(''),[ca,setCa]=useState(false),[busy,setBusy]=useState(false),[error,setError]=useState(''),[field,setField]=useState('');const id=useId();
 const kind=kinds?.find(k=>k.kind===selected);
 const factory=kind?.kind==='factory';
 useEffect(()=>{let current=true;void api.request('/admin/tts/kinds').then(v=>{if(!current)return;const kinds=parseKinds(v);setKinds(kinds);if(kinds[0]){setSelected(kinds[0].kind);setLabel(kinds[0].display_name);setUrl(kinds[0].default_base_url);}}).catch(()=>{if(current)setError('语音来源没有加载出来，请刷新页面重试。');});return()=>{current=false;};},[api]);
 async function save(e:FormEvent){e.preventDefault();if(busy||!kind)return;setError('');setField('');
  if(factory){
   if(!factoryOrigin(url)){setField('url');setError('请填写来源根地址或 /v1 地址，例如 https://factory.example.com。');return;}
   if(!secret.trim()){setField('secret');setError('请填写 Factory 认证密钥（Bearer）。');return;}
  }
  if(!label.trim()||Array.from(label).length>80){setField('label');setError('名称须为 1–80 个字符。');return;}
  setBusy(true);
  try{
   const body:Record<string,unknown>={kind:kind.kind,label:label.trim(),...(!kind.default_base_url.startsWith('internal:')?{base_url:url.trim()}:{}),...(kind.needs_secret?{secret:factory?secret.trim():secret}:{}),...(factory?{settings:{use_custom_ca:ca}}:{})};
   const p=parseProvider(await api.request('/admin/tts/providers',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(body)}));
   window.location.assign(`/admin/providers/${p.id}`);
  }catch(error){
   if(error instanceof ApiError&&error.status===503){setField('secret');setError('服务器没有配置密钥环，暂时不能保存 API key。');}
   else if(factory){setError(error instanceof ApiError&&error.status===422?'请检查地址、认证密钥和专属 CA 设置；地址只填来源根地址或 /v1。':'保存没有完成，请重试。');}
   else{setField(error instanceof ApiError&&error.status===422?'label':'');setError(error instanceof ApiError&&error.status===422?'请检查输入内容。':'保存没有完成，请重试。');}
  }finally{setBusy(false);}
 }
 return <Sheet open title="添加语音来源" subtitle="先选类型，再填写连接信息。" onClose={onClose} closeDisabled={busy}><form className="add-provider-form" onSubmit={e=>void save(e)} noValidate><fieldset disabled={busy} title={busy?'正在提交，请稍候':undefined}>
  <span id={id} className="add-provider-kind-label">来源类型</span>
  {kinds===null?<p role="status">正在读取来源类型…</p>:kinds.length===0?<p>没有可用的来源类型。</p>:<ChoiceList labelId={id} value={selected} onChange={v=>{const k=kinds.find(k=>k.kind===v)!;setSelected(v);setLabel(k.display_name);setUrl(k.default_base_url);setSecret('');setCa(false);setError('');setField('');}} choices={kinds.map(k=>({value:k.kind,label:k.display_name,help:k.kind==='fake'?'内置　不需要地址和 API key':k.kind==='voicestudio'?'内网电脑　通常需要 VoiceStudio 的 API key':k.kind==='factory'?'整节生成　TaleShelf 后端可达的地址和 Bearer 密钥':k.needs_secret?'云端　需要 API key':'内网电脑'}))} disabled={busy}/>}
  <label className="p0-label" htmlFor="provider-add-label">名称</label>
  <input id="provider-add-label" className="p0-input" disabled={!kind} title={!kind?'正在读取来源类型':undefined} required maxLength={80} value={label} onChange={e=>setLabel(e.target.value)} aria-invalid={field==='label'||undefined}/>
  {field==='label'&&<p className="p0-help tts-field-error">{error}</p>}
  {kind&&!kind.default_base_url.startsWith('internal:')&&<>
   <label className="p0-label" htmlFor="provider-add-url">{factory?'后端可达地址':'地址'}</label>
   <input id="provider-add-url" className="p0-input" value={url} aria-invalid={field==='url'||undefined} placeholder={factory?'https://factory.example.com 或 …/v1':undefined} onChange={e=>setUrl(e.target.value)}/>
   {factory&&<p className="p0-help">从 TaleShelf 后端访问此地址；填写来源根地址或 /v1 地址。原文和 JSON 配置分别按 16 MiB 文件字节计算（含起始 BOM）。</p>}
   {field==='url'&&<p className="p0-help tts-field-error">{error}</p>}
   {kind.kind==='minimax'&&<p className="p0-help">中国大陆账号改为 https://api.minimaxi.com</p>}
   {factory&&<label className="p0-check"><input type="checkbox" checked={ca} onChange={e=>setCa(e.target.checked)}/><span>使用专属根证书（后端需已挂载 Factory CA 证书）</span></label>}
  </>}
  {kind?.needs_secret&&<>
   <label className="p0-label" htmlFor="provider-add-key">{factory?'认证密钥（Bearer）':'API key'}</label>
   <input id="provider-add-key" className="p0-input" type="password" placeholder={factory?'粘贴 Factory 服务密钥':'粘贴 API key'} autoComplete="new-password" value={secret} aria-invalid={field==='secret'||undefined} onChange={e=>setSecret(e.target.value)}/>
   {factory&&<p className="p0-help">密钥只在这里填写，保存后不会回显，也不会出现在地址、错误或浏览器存储中。</p>}
   {field==='secret'&&<p className="p0-help tts-field-error">{error}</p>}
  </>}
  {error&&!field&&<p className="p0-help tts-field-error" role="alert">{error}</p>}
  <div className="row-end"><Button disabled={busy} title={busy?'正在提交，请稍候':undefined} onClick={onClose}>取消</Button><Button variant="primary" type="submit" disabled={busy||!kind} title={busy?'正在测试连接':!kind?'没有可用的来源类型':undefined}>{busy?'正在测试连接…':'保存并测试连接'}</Button></div>
 </fieldset></form></Sheet>;
}
