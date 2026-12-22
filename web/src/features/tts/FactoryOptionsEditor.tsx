import {useEffect,useState} from 'react';
import {Icon} from '../../ui/Icon';
import {OptionsForm} from './OptionsForm';
import {factoryOptionsSummary,formatPercentNumber} from './factory';
import type {OptionSchema, Options} from './types';
import './FactoryUI.css';

export function FactoryOptionsEditor({schema,value,onChange,errors={},disabled=false,inherited}:{schema:OptionSchema;value:Options;onChange:(value:Options)=>void;errors?:Record<string,string>;disabled?:boolean;inherited?:Options}){
 const invalid=Object.keys(errors).length>0;
 const [open,setOpen]=useState(invalid);
 const inheritedPercent=typeof inherited?.max_failed_char_percent==='number'?inherited.max_failed_char_percent:null;
 const placeholders:Record<string,string>={};
 const labels:Record<string,string>={};
 if(inheritedPercent!==null){
  const field=schema.fields.find(f=>f.key==='max_failed_char_percent');
  placeholders.max_failed_char_percent=`${field?.min??0}–${field?.max??100}，留空沿用模型默认 ${formatPercentNumber(inheritedPercent)}%`;
  labels.max_failed_char_percent='未通过质检字数上限（%）';
 }
 const displaySchema=inheritedPercent===null?schema:{...schema,fields:schema.fields.map(field=>labels[field.key]?{...field,label:labels[field.key]}:field)};
 useEffect(()=>{if(invalid)setOpen(true);},[invalid]);
 return <details className="p0-params factory-options" open={open} onToggle={event=>{if(event.currentTarget.open!==open)setOpen(event.currentTarget.open);}}>
  <summary><b>模型参数</b><span>{factoryOptionsSummary(schema,value,inherited)}</span><Icon name="chevron"/></summary>
  <fieldset className="factory-options-body" disabled={disabled}>
   <OptionsForm schema={displaySchema} value={value} onChange={onChange} errors={errors} placeholders={placeholders}/>
   <p className="p0-help">语速 0.8–1.3，默认显示管理员为这款模型设置的语速。{inheritedPercent===null?'未通过质检字数上限留空时采用服务设置；':'未通过质检字数上限留空时沿用管理员为这款模型设置的默认 '+formatPercentNumber(inheritedPercent)+'%；'}填 0 表示要求全部通过，填 100 可接收所有有完整录音的结果。</p>
  </fieldset>
 </details>;
}
