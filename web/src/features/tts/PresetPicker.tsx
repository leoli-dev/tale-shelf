import {createContext,Fragment,useContext,useLayoutEffect,useRef} from 'react';
import type {Api} from '../library/data';
import type {Preset} from './presets';
import {useDemo} from './DemoProvider';
import {DemoButton} from './DemoButton';
import {Tag} from '../../ui/Tag';
import {StatusChip} from '../../ui/StatusChip';
import {healthText} from './types';
import './PresetPicker.css';
export const GenerationAdminContext=createContext(false);
export function PresetPicker({api,items,value,onChange,disabled=false,defaultId,catalogRead}:{api:Api;items:Preset[];value:string;onChange:(id:string)=>void;disabled?:boolean;defaultId?:string|null;catalogRead:number}){
 const preview=useDemo(),admin=useContext(GenerationAdminContext),root=useRef<HTMLDivElement>(null),revealed=useRef(false),lastFocus=useRef<HTMLElement|null>(null);
 const enabled=items.filter(p=>p.provider_health==='ok'&&p.available),tabId=(enabled.find(p=>p.id===value)??enabled[0])?.id;
 function row(id:string){return Array.from(root.current?.querySelectorAll<HTMLElement>('[role="radio"]')??[]).find(n=>n.dataset.preset===id);}
 function focus(id:string){const target=row(id);target?.focus();target?.scrollIntoView({block:'nearest'});}
 useLayoutEffect(()=>{
  if(!value||revealed.current)return;
  const selected=row(value);if(selected){selected.scrollIntoView({block:'nearest'});revealed.current=true;}
 },[value,items]);
 function recoverFocus(){
  const lost=lastFocus.current,active=document.activeElement;
  if(lost&&(!lost.isConnected||lost.matches(':disabled,[role=radio][aria-disabled=true]'))&&(active===document.body||active===lost)&&root.current?.closest('dialog[open]')){
   const target=enabled.find(p=>p.id===value)??enabled[0];
   if(target)focus(target.id);else root.current.closest('dialog')?.querySelector<HTMLButtonElement>('button[aria-label="关闭"]')?.focus();
  }
 }
 useLayoutEffect(recoverFocus,[items]);
 function move(p:Preset,key:string){
  if(!enabled.length)return;
  if(key==='Home'||key==='End'){const next=key==='Home'?enabled[0]:enabled.at(-1)!;onChange(next.id);focus(next.id);return;}
  const direction=['ArrowDown','ArrowRight'].includes(key)?1:-1,at=items.indexOf(p);
  for(let step=1;step<=items.length;step++){const next=items[(at+direction*step+items.length)%items.length];if(enabled.includes(next)){onChange(next.id);focus(next.id);return;}}
 }
 return <div ref={root} onFocusCapture={e=>{lastFocus.current=e.target as HTMLElement;}}>
  {!items.length?<div className="preset-empty"><b>还没有可用的预设</b><p>可以切换到「我的参考声音」，或请管理员启用预设。</p>{admin&&<a href="/admin/providers#synthesis">去语音来源 ›</a>}</div>:<>
   <div className="preset-picker" role="radiogroup" aria-label="选择声音">{[...new Set(items.map(p=>p.provider_id))].map(id=>{
    const group=items.filter(p=>p.provider_id===id),health=group[0].provider_health;
    return <Fragment key={id}><p className="preset-pick-group">{group[0].provider_label}<StatusChip kind={health==='ok'?'ok':health==='auth_failed'?'auth':'offline'}>{healthText[health]}</StatusChip></p><ul className="p0-choices">{group.map(p=><li key={p.id} className="p0-choice" data-selected={p.id===value} data-disabled={disabled||!enabled.includes(p)}>
     <div data-preset={p.id} className="preset-radio-control" role="radio" aria-checked={p.id===value} aria-disabled={disabled||!enabled.includes(p)} tabIndex={p.id===tabId?0:-1}
      onClick={()=>{if(!disabled&&enabled.includes(p))onChange(p.id);}}
      onKeyDown={e=>{if(disabled)return;if(['ArrowDown','ArrowRight','ArrowUp','ArrowLeft','Home','End'].includes(e.key)){e.preventDefault();move(p,e.key);}else if(e.key===' '||e.key==='Enter'){e.preventDefault();if(enabled.includes(p))onChange(p.id);}}}>
      <span className="p0-radio"/><span className="grow"><b>{p.name}{p.id===defaultId&&<Tag>本书默认</Tag>}</b><small><span>{p.model_display_name}</span><span>{health==='ok'?[p.summary,p.note].filter(Boolean).join(' · '):health==='auth_failed'?'来源密钥无效，请联系管理员':p.capabilities.engine_switch_cost_ms?'切换引擎约需 1 分钟':'来源离线，恢复后可以选择'}</span></small>{health==='ok'&&p.capabilities.engine_switch_cost_ms!==undefined&&p.capabilities.engine_switch_cost_ms>0&&<small>切换引擎约需 1 分钟</small>}</span>
     </div>
     {(health==='ok'||p.demo?.status==='ready'||p.demo?.status==='pending'||!!p.demo&&p.demo.id===preview.playing)&&<DemoButton onPendingChange={pending=>{if(pending)recoverFocus();}} presetId={p.id} requireOptionsIdentity api={api} modelId={p.model_id} voiceKey={p.voice_key} options={p.options} initial={p.demo} label={p.name} catalogRead={catalogRead} disabled={disabled||health!=='ok'} unavailable={health!=='ok'}/>}
    </li>)}</ul></Fragment>;
   })}</div>
   {value&&!items.some(p=>p.id===value)&&<p role="status">所选预设已不可用，请重新选择。</p>}
   {admin&&<a className="preset-manage" href={`/admin/providers/${encodeURIComponent(items[0].provider_id)}#presets`}>管理预设 ›</a>}
  </>}
 </div>;
}
