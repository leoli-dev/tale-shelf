import {useEffect,useState} from 'react';
import type {components} from '../../api/schema';
import {Segmented} from '../../ui/Segmented';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {message,type Api} from '../library/data';
import {isCloneModel} from './audio-data';
import {defaultReferenceSelection,referenceVoicesView} from '../voices/data';
import {useReferenceVoices} from '../voices/useReferenceVoices';
import {ReferenceVoicePicker,blockedReason} from '../voices/ReferenceVoicePicker';
import {PresetPicker} from './PresetPicker';
import {usePresetSelection} from './usePresetSelection';
import {presetConfiguration,presetsView} from './preset-selection';

type Model=components['schemas']['CloneModel'];
export type Selection={preset_id:string}|{model_id:string;reference_voice_id:string};
export function versionHeader(payload:Selection,version:number){
 return {['preset_id' in payload?'X-Preset-Version':'X-Reference-Version']:String(version)};
}
function modelsView(value:unknown){
 const items=(value as {items:Model[]})?.items;
 if(!Array.isArray(items)||!items.every(isCloneModel))throw Error('模型列表没有加载出来。');
 return items;
}

export function useVoiceSource(api:Api,bookId:string,locked:boolean,recovery?:{model_key:string;reference_voice_id:string|null}){
 const catalog=usePresetSelection(api,bookId,locked,!!recovery),voices=useReferenceVoices(api);
 const items=recovery?catalog.items?.filter(p=>p.model_key&&p.model_key!==recovery.model_key&&p.available&&p.provider_health==='ok')??null:catalog.items;
 const preset=items?.find(p=>p.id===catalog.selected);
 const presets={...catalog,items,preset,usable:!!preset&&catalog.usable};
 const [allModels,setModels]=useState<Model[]|null>(null),[modelError,setModelError]=useState(''),[retry,setRetry]=useState(0);
 const [choice,setChoice]=useState<{personal:boolean;model:string;reference:string}|null>(()=>recovery?{personal:!!recovery.reference_voice_id,model:'',reference:recovery.reference_voice_id??''}:null);
 const d=presets.defaults,personal=choice?.personal??!!d?.reference_voice_id;
 const modelId=choice?choice.model:d?.model_id,referenceId=choice?choice.reference:defaultReferenceSelection(d?.reference_voice_id,voices.items);
 useEffect(()=>{
  if(!personal||locked)return;
  const abort=new AbortController();
  void api.request('/tts/clone-models',{signal:abort.signal}).then(modelsView)
   .then(items=>{if(!abort.signal.aborted){setModels(items);setModelError('');}})
   .catch(e=>{if(!abort.signal.aborted)setModelError(message(e));});
  return()=>abort.abort();
 },[api,personal,retry,locked]);
 const recording=voices.items?.find(v=>v.id===referenceId);
 const models=recovery?allModels?.filter(m=>recording&&m.provider_kind!=='factory'&&m.model_key&&m.model_key!==recovery.model_key&&m.online&&
  Array.isArray(m.languages)&&m.languages.includes(recording.language==='yue'&&m.provider_kind==='voicestudio'?'zh':recording.language)&&!blockedReason(recording,m))??null:allModels;
 const model=models?.find(m=>m.model_id===modelId&&m.online);
 const voice=voices.items?.find(v=>v.id===referenceId&&model&&!blockedReason(v,model));
 const error=personal?modelError||voices.error:presets.error;
 const payload:Selection|null=personal
  ?model&&voice&&!error?{model_id:model.model_id,reference_voice_id:voice.id}:null
  :presets.usable?{preset_id:presets.selected}:null;
 const version=personal?voice?.version:presets.preset?.version;
 function select(isPersonal:boolean,id='',reference=''){
  setChoice({personal:isPersonal,model:id,reference});
  if(isPersonal)presets.choose('');
  else {setModels(null);setModelError('');}
 }
 function reload(){
  if(personal){setRetry(n=>n+1);voices.reload();}
  else presets.reload();
 }
 async function confirm(signal:AbortSignal){
  if(!payload||!version)throw Error('请选择可用的声音。');
  if(personal){
   const [catalog,library]=await Promise.all([
    api.request('/tts/clone-models',{signal}).then(modelsView),
    api.request('/reference-voices',{signal}).then(referenceVoicesView)
   ]);
   const current=catalog.find(m=>m.model_id===modelId);
   const recording=library.items.find(v=>v.id===referenceId);
   if(!current?.online||!recording||recording.version!==version||blockedReason(recording,current)
    ||current.model_key!==model?.model_key||current.provider_kind!==model?.provider_kind||current.provider_label!==model.provider_label
    ||current.model_display_name!==model.model_display_name||current.requires_transcript!==model.requires_transcript
    ||JSON.stringify(current.option_schema)!==JSON.stringify(model.option_schema)
    ||JSON.stringify(current.default_options??{})!==JSON.stringify(model.default_options??{})){
    if(!signal.aborted){setModels(catalog);voices.reload();}
    throw Error('个人声音或模型已更新或不可用，请确认当前设置后重试。');
   }
   return version;
  }
  setChoice({personal:false,model:'',reference:''});
  const current=presetsView(await api.request('/tts/presets',{signal})).find(p=>p.id===presets.selected);
  if(!current?.available||current.provider_health!=='ok'||presetConfiguration(current)!==presetConfiguration(presets.preset)||current.version!==version){
   reload();throw Error('所选预设已更新或不可用，请确认当前设置后重试。');
  }
  return version;
 }
 const stale=personal&&!error&&models&&voices.items&&((modelId&&!model)||
  ((choice?referenceId:d?.reference_voice_id)&&!(recovery?recording:voice)));
 const label=personal?voice&&model?[voice.name,model.provider_label,model.model_display_name].join(' · '):'':presets.preset?.name;
 const factory=personal&&model?.provider_kind==='factory';
 return {api,locked,recovery,recording,stale,presets,personal,voices,model,models,voice,select,payload,version,label,error,reload,confirm,factory,
  reading:!error&&(personal?!models||!voices.items:!presets.items),
  configuration:personal?JSON.stringify(choice):presetConfiguration(presets.preset)};
}

export function VoiceSource({source:s}:{source:ReturnType<typeof useVoiceSource>}){
 const {presets:p,personal,model,voices,locked}=s;
 const policy=(personal?model:p.preset)?.studio_policy;
 return <fieldset disabled={locked} className="voice-source">
  <legend className="p0-label">声音来源</legend>
  <Segmented label="声音来源" value={personal?'personal':'preset'} options={[{value:'preset',label:'管理员预设'},{value:'personal',label:'我的参考声音'}]}
   onChange={value=>s.select(value==='personal','',s.recovery?.reference_voice_id??'')}/>
  {s.error&&<Banner kind="warn">{s.error}<Button onClick={s.reload}>重新读取</Button></Banner>}
  {!personal&&s.recovery&&p.items&&!p.items.length&&<p role="status">没有其他已开放且在线的模型预设。可切换至我的参考声音或稍后再试。</p>}
  {!personal?<>{p.items?<PresetPicker api={s.api} items={p.items} value={p.selected} onChange={id=>{s.select(false);p.choose(id);}} defaultId={p.defaults?.preset_id} disabled={locked} catalogRead={p.catalogRead}/>:!s.error&&<p role="status">正在读取预设…</p>}
   {!!p.items?.length&&!p.items.some(item=>item.available&&item.provider_health==='ok')&&<p role="status">预设暂不可用，可切换至「我的参考声音」。</p>}</>:<>
   {s.recovery&&!voices.error&&<>
    <p className="p0-help">旧质检换模型只支持原有分块来源，不支持 Speech Factory 整节来源。</p>
    <ReferenceVoicePicker items={voices.items} value={s.recording?.id??''} onChange={id=>s.select(true,'',id)} disabled={locked}/>
    {s.recording?.id===s.recovery.reference_voice_id&&<p className="p0-help">沿用原参考声音，可另选录音。</p>}
    {!s.recording&&<p role="status">请先选择本人的参考声音。</p>}
    {s.recording&&s.models&&!s.models.length&&<p role="status">没有其他兼容的在线模型。{s.recovery?'旧质检换模型不支持 Speech Factory 整节来源；':''}请检查语言、时长、逐字稿与模型授权，或改选录音或管理员预设。</p>}
   </>}
   <label className="p0-label">生成模型
    <select className="p0-select" value={model?.model_id??''} disabled={!s.models?.length||locked} onChange={e=>s.select(true,e.target.value,s.recovery?s.recording?.id:undefined)}>
     <option value="">请选择服务商和模型</option>
     {s.models?.map(m=><option key={m.model_id} value={m.model_id} disabled={!m.online}>{m.provider_label} · {m.model_display_name}{m.online?'':'（离线）'}</option>)}
    </select>
   </label>
   {!s.models&&!s.error&&<p role="status">正在读取模型…</p>}
   {!s.recovery&&s.models&&!s.models.some(m=>m.online)&&<p role="status">{s.models.length?'模型暂时离线，恢复后可以继续选择；也可以改用管理员预设。':'当前账号没有可用的个人声音模型。请确认管理员已启用模型并开放个人声音权限；也可以改用管理员预设。'}<Button onClick={s.reload}>重新读取</Button></p>}
   {s.stale&&<p role="status">原来的模型或录音已不可用，请重新选择。</p>}
   {s.recovery&&policy?.language!=='metadata'&&model?.provider_kind==='voicestudio'&&s.recording?.language==='yue'&&<p role="status">参考录音保留粤语，口音取决于录音。生成语言为 中文（普通话）（zh）。</p>}
   {model?.provider_kind==='minimax'&&<p className="p0-help">MiniMax 云端克隆需上传 10 秒至 5 分钟的录音，可能消耗服务商额度。</p>}
   {model?.provider_kind==='factory'?<p className="p0-help">Factory 整节生成需要中文、3–30 秒录音和逐字一致的逐字稿；建议先试一段 3–5 秒的完整短句。</p>:model?.requires_transcript&&<p className="p0-help">请为参考声音补充与录音一致的逐字稿。</p>}
   {!s.recovery&&!voices.error&&<ReferenceVoicePicker model={model} items={voices.items} value={s.voice?.id??''} onChange={id=>s.select(true,model?.model_id,id)} disabled={locked||!model}/>}
  </>}
  {policy&&<p className="p0-help">{policy.notice} 后端是否采用请求参数尚未确认。</p>}
  {s.payload&&<p className="p0-help" role="status">已选声音 · {s.label}</p>}
 </fieldset>;
}
