import {useRef,useState} from 'react';
import type {Api, Model, Options} from '../../features/tts/types';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {FactoryOptionsEditor} from '../../features/tts/FactoryOptionsEditor';
import {factoryOptionDraft,factoryOptionEquals,factoryParameters} from '../../features/tts/factory';
import './FactoryModels.css';

function FactoryModelCard({api,model,sourceEnabled,onChanged,onNotice}:{api:Api;model:Model;sourceEnabled:boolean;onChanged:()=>Promise<void>|void;onNotice:(message:string)=>void}){
 const [cloneEnabled,setCloneEnabled]=useState(model.clone_enabled===true);
 const [draft,setDraft]=useState<Options>(()=>factoryOptionDraft(model));
 const [error,setError]=useState(''),[notice,setNotice]=useState(''),[busy,setBusy]=useState(false),[confirm,setConfirm]=useState(false);
 const saving=useRef(false);
 const parsed=factoryParameters(model.option_schema,draft);
 const baseline=factoryParameters(model.option_schema,factoryOptionDraft(model));
 const optionsValid=Object.keys(parsed.errors).length===0;
 const cloneChanged=cloneEnabled!==(model.clone_enabled===true);
 const optionsChanged=!factoryOptionEquals(parsed.options,baseline.options);
 const dirty=cloneChanged||optionsChanged;
 const status=!model.present?'目录已移除':!cloneEnabled?'未开放个人参考声音（用户不可选）':!sourceEnabled?'已开放权限，但来源已停用后用户不可选':'已开放个人参考声音（用户可选）';
 function requestSave(){
  if(saving.current||!optionsValid||!dirty||!model.present)return;
  setError('');setNotice('');setConfirm(true);
 }
 async function save(){
  if(saving.current||!optionsValid||!dirty||!model.present)return;
  saving.current=true;setBusy(true);setError('');setNotice('');setConfirm(false);
  try{
   const body:Record<string,unknown>={};
   if(cloneChanged)body.clone_enabled=cloneEnabled;
   if(optionsChanged)body.default_options=parsed.options;
   await api.request('/admin/tts/models/{id}',{method:'PATCH',pathParams:{id:model.id},headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
   await onChanged();
   onNotice(`已保存 ${model.display_name} 的设置，后续生成会使用这些配置。`);
  }catch(e){
   const status=(e as {status?:number})?.status;
   setError(status===412?'来源已在别处修改，请刷新页面后重新保存。':status===422?'请检查模型参数和权限设置后重试。':'模型设置没有保存，请重试。');
  }finally{saving.current=false;setBusy(false);}
 }
 return <section className="factory-model-card" aria-label={`${model.display_name} 设置`}>
  <header>
   <div className="factory-model-title">
    <b>{model.display_name}</b>
    <small>{model.model_key}{!model.present?' · 目录已移除':''}</small>
   </div>
   <span className="factory-model-status">{status}{dirty&&model.present?' · 修改尚未保存':''}</span>
  </header>
  <fieldset disabled={busy||!model.present} className="factory-model-fields">
   <label className="p0-check"><input type="checkbox" checked={cloneEnabled} disabled={!model.present||!model.clone_supported} onChange={e=>{setCloneEnabled(e.target.checked);setError('');setNotice('');}}/><span>允许用户用私有参考声音调用这款模型</span></label>
   <p className="p0-help">个人参考声音授权以这个开关为准；关闭或停用整个来源后，用户都不能选择这款模型。Factory 不能保存为书籍默认，也不能作为公开预设或试听音色。用户需使用中文、3–30 秒录音和逐字稿。</p>
   <FactoryOptionsEditor schema={model.option_schema} value={draft} onChange={value=>{setDraft(value);setError('');setNotice('');}} errors={parsed.errors} disabled={busy||!model.present}/>
   {error&&<Banner kind="warn">{error}</Banner>}
   {notice&&<p className="p0-help" role="status">{notice}</p>}
   <div className="provider-actions"><Button variant="primary" disabled={busy||!optionsValid||!model.present||!dirty} title={!optionsValid?'请先修正模型参数':!dirty?'没有修改':undefined} onClick={requestSave}>{busy?'正在保存…':'保存模型设置'}</Button></div>
  </fieldset>
  <ConfirmDialog open={confirm} onClose={()=>setConfirm(false)} onConfirm={()=>void save()} busy={busy} title={`保存 ${model.display_name} 的设置？`} subtitle={model.display_name} label="保存并继续">
   <p>保存模型配置会更新来源版本：该来源下所有用户、两款模型的未完成、可重试以及已生成待入库的任务会被取消，并安排清理来源副本；已入库音频不受影响。</p>
  </ConfirmDialog>
 </section>;
}

export function FactoryModels({api,models,onChanged,sourceEnabled=true}:{api:Api;models:Model[];onChanged:()=>Promise<void>|void;sourceEnabled?:boolean}){
 const [notice,setNotice]=useState('');
 return <section id="factory-models" className="p0-card factory-models" aria-label="Speech Factory 模型">
  <div className="provider-card-heading"><div><h2>模型与个人声音权限</h2><p>管理两款静态模型的个人参考声音权限和默认参数。用户能否选择以「允许用户用私有参考声音调用这款模型」和来源是否启用为准；停用来源会让所有模型都不可选。目录为内置静态模型；这里不探测模型是否已安装，实际安装情况请在 Factory 端确认。</p></div></div>
  {notice&&<p className="p0-help" role="status">{notice}</p>}
  {models.length===0?<p role="status">正在读取模型设置…</p>:<div className="factory-model-list">{models.map(m=><FactoryModelCard key={`${m.id}:${String(m.clone_enabled)}:${m.present}:${JSON.stringify(m.default_options)}`} api={api} model={m} sourceEnabled={sourceEnabled} onChanged={onChanged} onNotice={setNotice}/>)}</div>}
 </section>;
}
