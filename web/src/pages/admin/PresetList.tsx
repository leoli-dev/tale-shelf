import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {Switch} from '../../ui/Switch';
import {ActionMenu} from '../../ui/ActionMenu';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {Banner} from '../../ui/Banner';
import {DemoButton} from '../../features/tts/DemoButton';
import {voiceLanguageNames} from '../../features/tts/VoiceBrowser';
import {DemoNotice} from '../../features/tts/DemoProvider';
import {presetGroups,type Preset,type PresetGroup} from '../../features/tts/presets';
import {relative,record,type Api,type Provider,type Model,type Voice} from '../../features/tts/types';
import {ApiError} from '../../api/client';
import {focusIntent} from '../../features/reading/focus-intent';
import {PresetSheet} from './PresetSheet';
import './PresetList.css';
export type PresetRequest={model?:Model;voice?:Voice;serial:number};
export function PresetList({api,provider,models,voices,generation,request,busy:externalBusy,onRefresh}:{api:Api;provider:Provider;models:Model[];voices:Voice[];generation:number;request:PresetRequest|null;busy:boolean;onRefresh:()=>void}){
 const [groups,setGroups]=useState<PresetGroup[]|null>(null),[error,setError]=useState(''),[needsReload,setNeedsReload]=useState(false),[retry,setRetry]=useState(0),[busy,setBusy]=useState(''),[expanded,setExpanded]=useState(false),[sheet,setSheet]=useState<{preset?:Preset;model?:Model;voice?:Voice}|null>(null),[deleting,setDeleting]=useState<{preset:Preset;count:number}|null>(null),[dialogError,setDialogError]=useState('');
 const returnTarget=useRef<HTMLElement|null>(null),rowTriggers=useRef(new Map<string,HTMLButtonElement>());
 const reads=useRef(0),alive=useRef(true),heading=useRef<HTMLHeadingElement>(null);
 const transfers=useRef(new Set<ReturnType<typeof focusIntent>>());
 const expansionFocus=useRef<{key:string;anchor:HTMLElement|null;anchored:boolean;intent:ReturnType<typeof focusIntent>}|null>(null);
 useLayoutEffect(()=>{alive.current=true;return()=>{alive.current=false;transfers.current.forEach(intent=>intent.release());transfers.current.clear();expansionFocus.current=null;};},[]);
 function ownFocus(source:HTMLElement|null){const intent=focusIntent(source,false);transfers.current.add(intent);return intent;}
 function releaseFocus(intent:ReturnType<typeof focusIntent>){intent.release();transfers.current.delete(intent);}
 function clearExpansion(){const pending=expansionFocus.current;expansionFocus.current=null;if(pending)releaseFocus(pending.intent);}
 async function load(){const token=++reads.current;try{const value=presetGroups(await api.request('/admin/tts/providers/{id}/presets',{pathParams:{id:provider.id}}));if(alive.current&&reads.current===token){setGroups(value);setNeedsReload(false);setError('');}}catch(e){if(alive.current&&reads.current===token)throw e;}}
 useEffect(()=>{const token=++reads.current;setError('');void api.request('/admin/tts/providers/{id}/presets',{pathParams:{id:provider.id}}).then(presetGroups).then(v=>{if(alive.current&&reads.current===token){setGroups(v);setNeedsReload(false);}}).catch(()=>{if(alive.current&&reads.current===token)setError('预设没有加载出来，请重试。');});return()=>{if(reads.current===token)reads.current++;};},[api,provider.id,generation,retry]);
 useEffect(()=>{if(request){returnTarget.current=document.activeElement instanceof HTMLElement?document.activeElement:null;setSheet({model:request.model,voice:request.voice});}},[request]);
 function restoreFocus(target:HTMLElement|null,id:string,intent:ReturnType<typeof focusIntent>){requestAnimationFrame(()=>{try{if(!alive.current||!intent.eligible()||document.querySelector('dialog[open]')||document.activeElement!==document.body&&document.activeElement!==target)return;const node=target?.isConnected&&target.getClientRects().length&&!target.matches(':disabled')?target:rowTriggers.current.get(id)??heading.current;const visible=node?.isConnected&&node.getClientRects().length&&!node.matches(':disabled')?node:heading.current;visible?.focus({preventScroll:true});}finally{releaseFocus(intent);}});}
 const disabled=!!busy||externalBusy||needsReload,all=groups?.flatMap(g=>g.presets)??[];
 useLayoutEffect(()=>{
  const intent=expansionFocus.current;if(!expanded||!intent)return;if(!intent.intent.eligible()){clearExpansion();return;}
  const root=heading.current?.closest('.preset-list'),group=Array.from(root?.querySelectorAll<HTMLElement>('[data-model-key]')??[]).find(n=>n.dataset.modelKey===intent.key);
  if(!group)return;
  const active=document.activeElement;if(intent.anchored&&active!==intent.anchor||active!==document.body&&active!==intent.anchor&&active!==group){clearExpansion();return;}
  const control=group.querySelector<HTMLButtonElement>(':scope > header > button');
  if(control&&!control.disabled){clearExpansion();control.focus();return;}
  // A committed reorder may still be rereading while expansion mounts. Keep a
  // visible anchor until controls re-enable, without stealing a later user move.
  group.focus();intent.anchor=group;intent.anchored=true;
  if(!groups?.find(g=>g.model_key===intent.key)?.present)clearExpansion();
 },[expanded,disabled,groups]);
 async function mutate(p:Preset,kind:'toggle'|'duplicate'|'default'|'delete'|'confirmed'){if(disabled)return;const focus=document.activeElement instanceof HTMLElement?document.activeElement:null,intent=ownFocus(focus);reads.current++;let committed=false;setBusy(p.id);setError('');setDialogError('');try{
 const headers={'content-type':'application/json','If-Match':`"${p.version}"`};
 if(kind==='toggle')await api.request('/admin/tts/presets/{id}',{method:'PATCH',pathParams:{id:p.id},headers,body:JSON.stringify({enabled:!p.enabled})});
 else if(kind==='duplicate')await api.request('/admin/tts/presets/{id}/duplicate',{method:'POST',pathParams:{id:p.id},headers});
 else if(kind==='default')await api.request('/admin/tts/presets/{id}/site-default',{method:'PUT',pathParams:{id:p.id},headers});
 else{const v=await api.request('/admin/tts/presets/{id}',{method:'DELETE',pathParams:{id:p.id},headers,query:kind==='confirmed'?{confirm:'true',affected_books:String(deleting?.count??0)}:undefined});if(!record(v)||typeof v.deleted!=='boolean'||!Number.isSafeInteger(v.affected_books))throw Error();if(!v.deleted){setDeleting({preset:p,count:Number(v.affected_books)});return;}setDeleting(null);}
 committed=true;await load();}catch(e){if(committed)setNeedsReload(true);const message=committed?'操作已完成，但列表没有重新加载，请重试读取。':e instanceof ApiError&&e.status===412?'预设已在别处修改，请刷新后重试。':'操作没有完成，请重试。';if(kind==='confirmed'&&!committed)setDialogError(message);else setError(message);}finally{if(alive.current){setBusy('');restoreFocus(focus,p.id,intent);}else releaseFocus(intent);}}
 async function move(p:Preset,offset:number){
  if(disabled)return;const group=groups?.find(g=>g.model_key===p.model_key)?.presets??[],at=group.findIndex(x=>x.id===p.id),neighbor=group[at+offset];if(!neighbor)return;
  const focus=rowTriggers.current.get(p.id)??null,intent=ownFocus(focus),ids=[...all].sort((a,b)=>a.sort_order-b.sort_order||a.id.localeCompare(b.id)).map(x=>x.id),index=ids.indexOf(p.id),target=ids.indexOf(neighbor.id);[ids[index],ids[target]]=[ids[target],ids[index]];
  reads.current++;let committed=false;setBusy(p.id);setError('');try{await api.request('/admin/tts/presets/order',{method:'PUT',headers:{'content-type':'application/json'},body:JSON.stringify({provider_id:provider.id,preset_ids:ids,versions:Object.fromEntries(all.map(x=>[x.id,x.version]))})});committed=true;await load();}catch{if(committed)setNeedsReload(true);setError(committed?'排序已保存，但列表没有重新加载，请重试读取。':'排序没有保存，预设可能已更新，请刷新后重试。');}finally{if(alive.current){setBusy('');restoreFocus(focus,p.id,intent);}else releaseFocus(intent);}
 }
 const empty=groups?.filter(g=>!g.presets.length)??[],shown=groups?.filter(g=>g.presets.length||expanded||empty.length<=2||g===empty[0])??[],collapsed=empty.filter(g=>!shown.includes(g));
 return <section id="presets" tabIndex={-1} className="p0-card preset-list" aria-label="生成预设"><div className="provider-card-heading"><div><h2 ref={heading} tabIndex={-1}>生成预设</h2><p>预设 = 模型 + 声音 + 参数，名字由你决定。用户生成音频时只看到<b>已启用的预设</b>，看不到模型和声音目录。</p></div><Button variant="primary" disabled={disabled||!models.some(m=>m.present)} title={!models.some(m=>m.present)?'这个来源还没有可用模型':disabled?'正在处理，请稍候':undefined} onClick={e=>{returnTarget.current=e.currentTarget;setSheet({});}}><Icon name="plus"/>&nbsp;新建预设</Button></div>
 {error&&<Banner kind="warn">{error}<Button disabled={!!busy||externalBusy} onClick={()=>setRetry(n=>n+1)}>重试</Button></Banner>}{!groups&&!error?<p role="status">正在读取预设…</p>:groups?.length===0?<p role="status" className="p0-help">这个来源还没有模型，请刷新目录。</p>:<ul className="preset-list-models">{shown.map(g=><li className={`preset-list-model ${g.presets.length?'':'off'}`} key={g.model_key} data-model-key={g.model_key} tabIndex={-1}><header><span className="name"><b>{g.display_name}</b><small>{!g.present?'模型已下线':g.presets.length?`${g.presets.length} 个预设 · ${g.presets.filter(p=>p.enabled).length} 个启用`:'还没有预设，生成时不可见'}</small></span><Button className="p0-small" disabled={disabled||!g.present} title={!g.present?'模型已下线':disabled?'正在处理，请稍候':undefined} onClick={e=>{returnTarget.current=e.currentTarget;setSheet({model:models.find(m=>m.model_key===g.model_key)});}}><Icon name="plus"/>&nbsp;用这个模型新建</Button></header>{g.presets.length>0&&<ul className="preset-list-presets">{g.presets.map(p=><li className={`preset-list-row ${p.enabled?'':'disabled'}`} key={p.id} data-preset-id={p.id}><span title={disabled?'正在处理，请稍候':undefined}><Switch hideLabel label={`启用 ${p.name}`} checked={p.enabled} disabled={disabled||p.book_only} onChange={()=>void mutate(p,'toggle')}/></span><span className="n"><b>{p.name}</b><small>{p.book_only?'仅供原书默认使用':p.is_site_default?'全站默认':!p.enabled?'已停用':p.note}</small></span><span className="cfg"><b>{p.voice_display_name}</b>{p.voice_language&&`（${voiceLanguageNames[p.voice_language]??p.voice_language} · ${p.voice_gender==='female'?'女':p.voice_gender==='male'?'男':'未识别'}）`} · {p.summary}{!p.available&&' · 当前不可用'}</span><DemoButton api={api} modelId={p.model_id} voiceKey={p.voice_key} options={p.options} previewBody={{provider_id:provider.id,model_key:p.model_key,voice_key:p.voice_key,options:p.options,name:p.name}} label={p.name} disabled={disabled||!p.available}/><div className="more"><ActionMenu triggerRef={n=>{if(n)rowTriggers.current.set(p.id,n);else rowTriggers.current.delete(p.id);}} label={`${p.name} 的操作：编辑、复制、设为全站默认、上移、下移、删除`} disabled={disabled} disabledReason="正在处理，请稍候"><Button disabled={p.book_only} title={undefined} onClick={()=>{returnTarget.current=rowTriggers.current.get(p.id)??null;setSheet({preset:p});}}>编辑</Button><Button disabled={!p.available} title={!p.available?'来源、模型或声音当前不可用':undefined} onClick={()=>void mutate(p,'duplicate')}>复制</Button><Button disabled={p.is_site_default||!p.enabled||!p.available||p.book_only} title="请选择已启用且可用的独立预设" onClick={()=>void mutate(p,'default')}>设为全站默认</Button><Button disabled={g.presets[0]?.id===p.id} title="已经是这个模型的第一个预设" onClick={()=>void move(p,-1)}>上移</Button><Button disabled={g.presets.at(-1)?.id===p.id} title="已经是这个模型的最后一个预设" onClick={()=>void move(p,1)}>下移</Button><Button onClick={()=>void mutate(p,'delete')}>删除</Button></ActionMenu></div></li>)}</ul>}</li>)}{collapsed.length>0&&<li className="preset-list-model off"><header><span className="name"><b>{collapsed.map(g=>g.display_name).join(' · ')}</b><small>{collapsed.length} 个模型没有预设</small></span><Button className="p0-small" aria-expanded={false} onClick={e=>{const key=collapsed[0]?.model_key;clearExpansion();if(key)expansionFocus.current={key,anchor:e.currentTarget,anchored:false,intent:ownFocus(e.currentTarget)};setExpanded(true);}}>展开</Button></header></li>}</ul>}
 <div className="preset-list-legend"><span>目录 {relative(provider.catalog_refreshed_at_ms)}刷新 · <button className="provider-edit" disabled={disabled} title={disabled?'正在处理，请稍候':undefined} onClick={onRefresh}>刷新目录</button></span><span>来源不再提供某个模型时，它下面的预设自动停用并标注「模型已下线」。</span></div><DemoNotice/>
 {sheet&&<PresetSheet returnFocus={()=>returnTarget.current} fallbackFocus={()=>heading.current} api={api} provider={provider} models={models} voices={voices} preset={sheet.preset} initialModel={sheet.model} initialVoice={sheet.voice} onClose={()=>setSheet(null)} onSaved={load}/>}
 {deleting&&<ConfirmDialog open title="删除这个生成预设？" subtitle={deleting.preset.name} onClose={()=>setDeleting(null)} onConfirm={()=>void mutate(deleting.preset,'confirmed')} busy={!!busy} label="确认删除" fallbackFocus={()=>heading.current}><p>{deleting.count} 本书以它为默认，删除后回落到全站默认。已经生成的音频和任务保留原来的预设名称。</p>{dialogError&&<Banner kind="warn">{dialogError}</Banner>}</ConfirmDialog>}
 </section>;
}
