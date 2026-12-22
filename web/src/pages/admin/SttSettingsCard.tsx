import {useEffect,useRef,useState} from 'react';
import type {components} from '../../api/schema';
import type {Api} from '../../features/library/data';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {Switch} from '../../ui/Switch';
import {StatusChip} from '../../ui/StatusChip';
import {Tag} from '../../ui/Tag';
import {Icon} from '../../ui/Icon';
import './SttSettingsCard.css';
export type SttSettings=components['schemas']['SttSettingsView'];
type Draft=components['schemas']['SttSettingsEdit'];
type Test=components['schemas']['SttTestResult'];
export function validProbe(time:unknown,result:unknown){
 return time===null&&result===null||typeof time==='number'&&Number.isSafeInteger(time)&&time>=0&&time<=8640000000000000&&typeof result==='string'&&Object.hasOwn(probeLabels,result);
}
export function sttSettings(v:unknown):SttSettings {
 const r=v as SttSettings;
 if(!r||!validProbe(r.last_test_at_ms,r.last_test_result)||r.generation_quality!==undefined&&typeof r.generation_quality!=='boolean'||typeof r.enabled!=='boolean'||typeof r.has_api_key!=='boolean'||typeof r.endpoint_url!=='string'||typeof r.model!=='string'||!['unknown','ok','offline','auth_failed','error'].includes(r.health_status)||!Number.isSafeInteger(r.version)||r.version<1||!Number.isSafeInteger(r.segment_max_seconds)||r.segment_max_seconds<10||r.segment_max_seconds>300||!Number.isSafeInteger(r.timeout_seconds)||r.timeout_seconds<15||r.timeout_seconds>1800||![r.last_checked_at_ms,r.last_latency_ms].every(n=>n===null||Number.isSafeInteger(n)&&n>=0))throw Error('invalid STT settings');
 return r;
}
function draft(v:SttSettings):Draft{return {enabled:v.enabled,generation_quality:v.generation_quality??false,endpoint_url:v.endpoint_url,model:v.model,api_key_action:'keep',segment_max_seconds:v.segment_max_seconds,timeout_seconds:v.timeout_seconds};}
export function sttBlocked(v:SttSettings|null):string {
 return !v?'正在读取外部语音识别配置':!v.enabled||!v.endpoint_url?'请先配置并启用外部语音识别':v.health_status==='offline'?'外部语音识别节点离线，恢复连接后可发起补算':v.health_status==='auth_failed'?'请先更新外部语音识别 API 密钥':v.health_status==='error'||v.last_test_result&&v.last_test_result!=='ok'?'识别服务异常，请检查配置并测试':'';
}
const probeLabels={ok:'通过',offline:'离线',auth_failed:'认证失败',error:'测试异常',timeout:'服务超时'};
type ManualResult=Test&{version:number;draft:Draft|null;checkedAt:number;observationId?:string|null};
export function SttSettingsCard({api,onChange,onRevoke,onDirty,locked=false}:{api:Api;onDirty?:(v:boolean)=>void;locked?:boolean;onRevoke?:()=>void;onChange:(v:SttSettings|null)=>void}){
 const [saved,setSaved]=useState<SttSettings|null>(null),[form,setForm]=useState<Draft|null>(null),[editing,setEditing]=useState(false),[busy,setBusy]=useState<'save'|'test'|'read'|null>(null),[error,setError]=useState(''),[result,setResult]=useState<ManualResult|null>(null),[conflict,setConflict]=useState(false);
 const url=useRef<HTMLInputElement>(null),edit=useRef<HTMLButtonElement>(null),lock=useRef(false),epoch=useRef(0);
 const publish=useRef(onChange),currentSaved=useRef(saved),currentEditing=useRef(editing);publish.current=onChange;currentSaved.current=saved;currentEditing.current=editing;
 const dirty=!!(editing&&saved&&form&&JSON.stringify(form)!==JSON.stringify(draft(saved)));
 useEffect(()=>{onDirty?.(dirty||!!busy);return()=>onDirty?.(false);},[onDirty,dirty,busy]);
 function revoked(e:unknown){
  if(!(e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session')))return false;
  epoch.current++;lock.current=false;setBusy(null);setSaved(null);setForm(null);setResult(null);setEditing(false);setConflict(false);
  setError('没有操作权限，请使用管理员账号打开此页面。');publish.current(null);onRevoke?.();return true;
 }
 useEffect(()=>{setSaved(null);setForm(null);setEditing(false);setBusy(null);setError('');setResult(null);setConflict(false);lock.current=false;publish.current(null);const generation=++epoch.current;void api.request('/admin/stt').then(v=>{if(generation!==epoch.current)return;const s=sttSettings(v);setSaved(s);setForm(draft(s));setEditing(!s.endpoint_url);publish.current(s);}).catch(e=>{if(generation===epoch.current&&!revoked(e)){setError('语音识别配置没有读取出来，请重试。');publish.current(null);}});return()=>{epoch.current++;};},[api]);

 // One outstanding poll, with no invalidation merely because the timer ticks.
 // Live health continues while editing; the form remains owned by the editor.
 useEffect(()=>{
  if(!saved)return;
  const scope={active:true,pending:false};
  const timer=setInterval(()=>{
   if(lock.current||scope.pending)return;scope.pending=true;const generation=epoch.current;
   void api.request('/admin/stt').then(v=>{
    if(!scope.active||generation!==epoch.current)return;
    const s=sttSettings(v),previous=currentSaved.current;
    setSaved(s);publish.current(s);
    if(!currentEditing.current)setForm(draft(s));
    else if(previous&&s.version!==previous.version){setConflict(true);setError('配置已由其他管理员更新，请重新读取后再编辑。');}
    setResult(r=>r?.version===s.version&&(r.draft!==null||r.observationId===s.last_observation_id)?r:null);
   }).catch(e=>{
    if(scope.active&&generation===epoch.current&&!revoked(e))publish.current(null);
   }).finally(()=>{scope.pending=false;});
  },5000);
  return()=>{scope.active=false;clearInterval(timer);};
 },[api,!!saved]);
 function change(next:Partial<Draft>){if(form){setForm({...form,...next});setResult(null);if(!conflict)setError('');}}
 function close(s:SttSettings){epoch.current++;setForm(draft(s));setEditing(false);setResult(null);setError('');setConflict(false);requestAnimationFrame(()=>edit.current?.focus());}
 async function action(kind:'save'|'test'){
  if(!saved||!form||lock.current)return;lock.current=true;setBusy(kind);setError('');setConflict(false);const generation=++epoch.current,version=saved.version,testedDraft=editing?form:null;
  try {
   const value=await api.request(kind==='save'?'/admin/stt':'/admin/stt/test',{method:kind==='save'?'PUT':'POST',headers:{'Content-Type':'application/json','If-Match':`"${version}"`},body:JSON.stringify(kind==='save'?form:testedDraft?{draft:testedDraft}:{}),authorizationFeedback:'caller'});
   if(generation!==epoch.current)return;
   if(kind==='save'){const s=sttSettings(value);setSaved(s);publish.current(s);setForm(draft(s));setEditing(false);setResult(null);setConflict(false);requestAnimationFrame(()=>edit.current?.focus());}
   else {
    const r=value as Test;
    if(!r||typeof r.ok!=='boolean'||!['ok','offline','auth_failed','error'].includes(r.status)||!Number.isSafeInteger(r.latency_ms)||typeof r.message!=='string')throw Error('invalid test');
    if(testedDraft){setResult({...r,version,draft:testedDraft,checkedAt:Date.now()});}
    else{
     const s=sttSettings(await api.request('/admin/stt'));
     if(generation!==epoch.current)return;
     setSaved(s);setForm(draft(s));publish.current(s);
     setResult(s.version===version&&r.observation_id&&r.observation_id===s.last_observation_id?{...r,version,draft:null,checkedAt:s.last_test_at_ms??Date.now(),observationId:r.observation_id}:null);
    }
   }
  }catch(e){if(generation===epoch.current&&!revoked(e)){
   setResult(null);setError(e instanceof ApiError&&e.status===412?'配置已由其他管理员更新，请重新读取后再编辑。':e instanceof ApiError?e.message:'操作结果尚未确认，请重新读取配置后再试。');
   setConflict(!(e instanceof ApiError&&e.status!==undefined&&e.status>=400&&e.status<500&&e.status!==412));
  }}
  finally{if(generation===epoch.current){lock.current=false;setBusy(null);}}
 }
 async function reload(){if(lock.current)return;lock.current=true;setBusy('read');const generation=++epoch.current;setError('');setResult(null);try{const s=sttSettings(await api.request('/admin/stt'));if(generation!==epoch.current)return;setSaved(s);setForm(draft(s));setConflict(false);if(!s.endpoint_url)setEditing(true);publish.current(s);}catch(e){if(generation===epoch.current&&!revoked(e))setError('语音识别配置没有读取出来，请重试。');}finally{if(generation===epoch.current){lock.current=false;setBusy(null);}}}
 const manual=result&&result.version===saved?.version&&result.draft===(editing?form:null)?result:null;
 const status=saved?.health_status,boxStatus=manual?.status??status,warning=boxStatus==='offline'||boxStatus==='auth_failed'||boxStatus==='error';
 let changedOrigin=false;try{changedOrigin=!!saved?.has_api_key&&new URL(saved.endpoint_url).origin!==new URL(form?.endpoint_url??'').origin;}catch{changedOrigin=!!saved?.has_api_key;}
 return <section id="recognition" tabIndex={-1} className="p0-card stt-card" aria-label="外部语音识别设置" aria-busy={!!busy}>
  <div className="stt-head"><div className="stt-grow"><h2>本地 STT 连接{editing?<Tag>编辑中</Tag>:<StatusChip kind={!saved?.enabled?'':status==='ok'?'ok':status==='offline'?'offline':status==='auth_failed'?'auth':status==='error'?'error':''}>{!saved?.enabled?'未启用':status==='ok'?'连接正常':status==='offline'?'节点离线 · 等待重试':status==='auth_failed'?'密钥无效':status==='error'?'识别异常':'状态未知'}</StatusChip>}</h2><p>{editing?'接入局域网的 OpenAI 兼容语音转写接口（如 Cohere Transcribe 2、WhisperX）。容器将自动切片为 16kHz 单声道 WAV 送检。':<>通过 OpenAI 兼容 <code>/v1/audio/transcriptions</code> 接口生成逐词跟读时间轴；不依赖任何宿主机专属系统服务。</>}</p></div>{saved&&form&&(editing?<Switch label="启用外部语音识别" checked={form.enabled} disabled={!!busy||locked} onChange={enabled=>change({enabled})}/>:<div className="stt-actions"><Button disabled={!!busy} onClick={()=>void action('test')}><Icon name="refresh"/>&nbsp;{busy==='test'?'正在测试…':'测试识别'}</Button><Button ref={edit} disabled={!!busy||locked} onClick={()=>{epoch.current++;setEditing(true);setResult(null);requestAnimationFrame(()=>url.current?.focus());}}><Icon name="edit"/>&nbsp;编辑配置</Button></div>)}</div>
  {(!saved&&!error||busy==='read')&&<p role="status">正在读取语音识别配置…</p>}
  {saved&&form&&(editing?<form onSubmit={e=>{e.preventDefault();void action('save');}}><fieldset disabled={!!busy||locked} className="stt-fields"><div className="stt-form-grid">
   {!onDirty&&<div className="stt-full"><Switch label="允许生成音频质检" checked={form.generation_quality??false} disabled={!!busy} onChange={generation_quality=>change({generation_quality})}/><p className="p0-help">手动质检和智能工作流转写共用此权限，选用官方接口也须启用。用户每次另行同意发送音频。逐词跟读不受此开关影响。</p></div>}
   <div className="stt-full"><label className="p0-label" htmlFor="stt-url">接口完整地址（Endpoint URL）</label><input ref={url} id="stt-url" className="p0-input stt-mono" type="url" maxLength={4096} value={form.endpoint_url} onChange={e=>change({endpoint_url:e.target.value,api_key:undefined,api_key_action:form.api_key_action==='clear'?'clear':'keep'})}/><p className="p0-help">支持局域网 HTTP 或公网 HTTPS；禁止填写指向容器自身的回环地址。</p></div>
   <div className="stt-full"><label className="p0-label" htmlFor="stt-model">模型名称或远端权重路径（model）</label><input id="stt-model" className="p0-input stt-mono" maxLength={4096} value={form.model} onChange={e=>change({model:e.target.value})}/></div>
   <div><label className="p0-label" htmlFor="stt-key">API 密钥（可选，留空保持已保存密钥）</label><input id="stt-key" className="p0-input" type="password" autoComplete="new-password" maxLength={4096} value={form.api_key??''} placeholder={saved.has_api_key?'已加密保存 · 输入新值可替换':'可选 Bearer API 密钥'} onChange={e=>change(e.target.value?{api_key_action:'replace',api_key:e.target.value}:{api_key_action:'keep',api_key:undefined})}/>{changedOrigin&&form.api_key_action==='keep'&&<p className="p0-help">接口来源已更改，请输入新密钥或清除已保存密钥后再测试或保存。</p>}{saved.has_api_key&&<Button disabled={!!busy} onClick={()=>change({api_key_action:form.api_key_action==='clear'?'keep':'clear',api_key:undefined})}>{form.api_key_action==='clear'?'取消清除密钥':'清除已保存密钥'}</Button>}</div>
   <div><label className="p0-label" htmlFor="stt-seg">单次送检最大切片时长</label><select id="stt-seg" className="p0-select" value={form.segment_max_seconds} onChange={e=>change({segment_max_seconds:Number(e.target.value)})}>{[...new Set([10,20,30,60,120,300,form.segment_max_seconds])].sort((a,b)=>a-b).map(n=><option key={n} value={n}>{n===30?'30 秒（推荐 · 规避长音频跨段漂移）':`${n} 秒`}</option>)}</select></div>
   <div><label className="p0-label" htmlFor="stt-timeout">请求超时（秒）</label><input id="stt-timeout" className="p0-input" type="number" min={15} max={1800} value={form.timeout_seconds} onChange={e=>change({timeout_seconds:Number(e.target.value)})}/></div>
  </div></fieldset><div className="stt-foot"><span className="hint">保存前建议先点「测试识别」，确认远端支持 <code>verbose_json</code> 与词级时间戳。</span><div className="stt-actions"><Button disabled={!!busy} onClick={()=>close(saved)}>取消</Button><Button disabled={!!busy||conflict||locked} onClick={()=>void action('test')}><Icon name="refresh"/>&nbsp;{busy==='test'?'正在测试…':'测试识别'}</Button><Button type="submit" variant="primary" disabled={!!busy||conflict||locked}>{busy==='save'?'正在保存…':'保存配置'}</Button></div></div></form>:<div className="stt-kv-grid"><div className="stt-kv"><span>识别接口地址</span><b className="stt-mono">{saved.endpoint_url||'尚未配置'}</b></div><div className="stt-kv"><span>模型标识（model）</span><b className="stt-mono">{saved.model||'尚未配置'}</b></div><div className="stt-kv"><span>鉴权与时间轴格式</span><b>{saved.has_api_key?'Bearer 密钥已保存':'未设置 Bearer 密钥'} · verbose_json + word_timestamps</b></div><div className="stt-kv"><span>送检切片与超时</span><b>按分块 ≤ {saved.segment_max_seconds} 秒 WAV 切片 · 超时 {saved.timeout_seconds} 秒 · 串行并发 1</b></div></div>)}
  {saved&&saved.last_test_at_ms!==null&&saved.last_test_result&&<p>已保存配置 v{saved.version} 最近测试 · {probeLabels[saved.last_test_result]} · {new Date(saved.last_test_at_ms).toLocaleString('zh-CN')}</p>}
  {(manual||!editing&&saved?.last_checked_at_ms)&&<div className={`stt-test-box${warning?' warn':''}`} role="status" aria-live="polite"><b>{boxStatus==='offline'?'暂时无法连接外部识别节点':boxStatus==='auth_failed'?'外部识别服务拒绝了当前密钥，请在编辑配置中更新 API 密钥。':boxStatus==='ok'?`${manual?editing?'草稿测试通过':'最近一次测试通过':'最近一次识别通过'} · ${new Date(manual?.checkedAt??saved?.last_checked_at_ms??0).toLocaleString('zh-CN')}（耗时 ${((manual?.latency_ms??saved?.last_latency_ms??0)/1000).toFixed(2)} 秒）`:manual?'识别测试未通过，请检查接口与模型设置。':'识别异常，请检查接口与模型设置。'}</b><p>{boxStatus==='offline'?(status==='auth_failed'?'此次测试未能连接节点；当前密钥仍被拒绝。请更新配置或等待已保存配置测试成功后再恢复任务。':!saved?.enabled?'此次测试未能连接节点；当前配置未启用，任务不会自动恢复。':'新生成的音频仍可立即收听并提供块级跟读；任务按退避时间重试，连接恢复后自动继续。'):manual?.ok?`内置${manual.sample_duration_ms?` ${(manual.sample_duration_ms/1000).toFixed(2)} 秒中文`:''}样本返回 ${manual.token_count??0} 个词级时间锚点${manual.matched_anchor_count!==undefined?`，匹配 ${manual.matched_anchor_count} 个原文锚点`:''}。`:boxStatus==='ok'?'识别接口已返回匹配原文的有效时间锚点。':''}</p>{editing&&manual&&<p>此结果仅用于当前草稿；保存后请测试已保存配置。</p>}</div>}
  {error&&<div className="stt-test-box warn" role="alert"><p>{error}</p><Button disabled={!!busy} onClick={()=>void reload()}>重新读取</Button></div>}
 </section>;
}
