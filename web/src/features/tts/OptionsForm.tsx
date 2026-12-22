import {useId} from 'react';
import {Scrubber} from '../../ui/Scrubber';
import {Switch} from '../../ui/Switch';
import type {Options,OptionSchema} from './types';
import './OptionsForm.css';
export function OptionsForm({schema,value,onChange,errors={},placeholders={}}:{schema:OptionSchema;value:Options;onChange:(value:Options)=>void;errors?:Record<string,string>;placeholders?:Record<string,string>}){
 const id=useId();
 return <div className="tts-options">{schema.fields.map(field=>{
  const current=value[field.key]??field.default;
  const key=`${id}-${field.key}`;
  const set=(v:string|boolean|number)=>onChange({...value,[field.key]:v});
  const optionalNumber=(field.type==='number'||field.type==='integer')&&field.default===null;
  return <div key={field.key} className="p0-opt">
   <label htmlFor={key}>{field.label}</label>
   {optionalNumber?<input id={key} data-field={field.key} aria-invalid={!!errors[field.key]||undefined} aria-describedby={errors[field.key]?`${key}-error`:undefined}
     className="p0-input" type="text" inputMode={field.type==='integer'?'numeric':'decimal'} placeholder={placeholders[field.key]??`${field.min ?? 0}–${field.max ?? 100}，留空按来源设置`}
     value={current===null||current===undefined?'':String(current)} onChange={e=>{
      if(e.target.value!=='')return set(e.target.value);
      const next={...value};delete next[field.key];onChange(next);
     }}/>
    :field.type==='number'||field.type==='integer'?<><input id={key} data-field={field.key} aria-invalid={!!errors[field.key]||undefined} className="p0-input tts-option-number" aria-describedby={errors[field.key]?`${key}-error`:undefined} type="number" min={field.min} max={field.max} step={field.step??(field.type==='integer'?1:0.05)} value={typeof current==='number'||typeof current==='string'?current:''} onChange={e=>set(e.target.value)}/><Scrubber label={`${field.label}滑块`} value={current===''?Number(field.default):Number(current)} min={field.min} max={field.max} step={field.step??(field.type==='integer'?1:0.05)} onChange={set}/></>
    :field.type==='enum'?<select id={key} data-field={field.key} aria-invalid={!!errors[field.key]||undefined} aria-describedby={errors[field.key]?`${key}-error`:undefined} className="p0-select" value={String(current)} onChange={e=>set(e.target.value)}>{!field.choices?.some(choice=>choice.value===current)&&<option disabled value={String(current)}>当前选项不受支持，请重新选择（{String(current)}）</option>}{field.choices?.map(choice=><option key={choice.value} value={choice.value}>{choice.label}</option>)}</select>
    :field.type==='boolean'?<Switch id={key} field={field.key} invalid={!!errors[field.key]} describedBy={errors[field.key]?`${key}-error`:undefined} label={field.label} checked={Boolean(current)} onChange={set}/>
    :<input id={key} data-field={field.key} aria-invalid={!!errors[field.key]||undefined} aria-describedby={errors[field.key]?`${key}-error`:undefined} className="p0-input" maxLength={field.max_length} value={String(current??'')} onChange={e=>set(e.target.value)}/>}
   {errors[field.key]&&<p id={`${key}-error`} className="p0-help tts-field-error">{errors[field.key]}</p>}
  </div>;
 })}</div>;
}
