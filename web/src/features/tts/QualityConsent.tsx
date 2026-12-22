import {useEffect,useState} from 'react';
import type {Api} from '../library/data';
import {Button} from '../../ui/Button';

type Policy={recipient:string|null;version:number};
export function qualityHeaders(version?:number):Record<string,string>{
 return version===undefined?{}:{'X-Quality-External-STT-And-Charges-Consent':String(version)};
}

export function useQualityPolicy(api?:Api){
 const [policy,setPolicy]=useState<Policy|null>(),[retry,setRetry]=useState(0);
 useEffect(()=>{
  setPolicy(undefined);
  if(!api)return;
  const abort=new AbortController();
  void api.request('/jobs/quality-policy',{signal:abort.signal}).then(value=>{
   const p=value as Policy;
   if(!Number.isSafeInteger(p.version)||p.version<1||p.recipient!==null&&
     (typeof p.recipient!=='string'||!/^https?:\/\//.test(p.recipient)||new URL(p.recipient).origin!==p.recipient))throw Error();
   if(!abort.signal.aborted)setPolicy(p);
  }).catch(()=>{if(!abort.signal.aborted)setPolicy(null);});
  return()=>abort.abort();
 },[api,retry]);
 return {policy,reload:()=>setRetry(n=>n+1)};
}

// A checkbox belongs to this recipient, scope and voice snapshot only.
export function useQualityConsent(api:Api,scope:string,label:string,locked:boolean,enabled=true){
 const {policy,reload}=useQualityPolicy(enabled?api:undefined);
 const [accepted,setAccepted]=useState('');
 const binding=JSON.stringify([scope,policy,enabled]);
 useEffect(()=>setAccepted(''),[binding]);
 function reset(){setAccepted('');reload();}
 const version=enabled&&policy?.recipient&&accepted===binding?policy.version:undefined;
 const control=!enabled?null:policy===undefined?<p role="status">正在读取质检设置…</p>:
  policy&&!policy.recipient?<p className="p0-help">此操作需要管理员在「语音来源」中启用外部语音识别和「允许生成音频质检」。</p>:!policy?<p className="p0-help">无法读取语音识别设置 <Button disabled={locked} onClick={reset}>重新读取</Button></p>:
  <label className="p0-check quality-consent"><input type="checkbox" disabled={locked||!scope} checked={version!==undefined}
   onChange={event=>setAccepted(event.target.checked?binding:'')}/>
   <span>同意将{label}的整节音频分段发送至 {policy.recipient}（配置 v{policy.version}）检查漏读和复读。每段可能单独收费，金额未知。</span></label>;
 return {version,control,reset,available:!!policy?.recipient,disabled:policy?.recipient===null};
}
