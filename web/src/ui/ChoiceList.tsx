import { useRef } from 'react';
import './ChoiceList.css';
export type Choice={value:string;label:string;help:string;disabled?:boolean};
export function ChoiceList({labelId,value,onChange,choices,disabled=false}:{labelId:string;value:string;onChange:(value:string)=>void;choices:Choice[];disabled?:boolean}){
 const ref=useRef<HTMLDivElement>(null);
 const available=choices.filter(c=>!c.disabled);
 const tabValue=available.some(c=>c.value===value)?value:available[0]?.value;
 return <div ref={ref} className="p0-choices" role="radiogroup" aria-labelledby={labelId}>{choices.map(choice=><button type="button" role="radio" key={choice.value} className="p0-choice" aria-checked={choice.value===value} aria-disabled={disabled||choice.disabled||undefined} disabled={disabled||choice.disabled} tabIndex={!disabled&&choice.value===tabValue?0:-1} onClick={()=>onChange(choice.value)} onKeyDown={event=>{
  if(!['ArrowDown','ArrowUp','ArrowLeft','ArrowRight','Home','End'].includes(event.key)||disabled)return;
  event.preventDefault();const index=available.findIndex(c=>c.value===choice.value);const next=event.key==='Home'?0:event.key==='End'?available.length-1:(index+(['ArrowDown','ArrowRight'].includes(event.key)?1:-1)+available.length)%available.length;const chosen=available[next];if(chosen){onChange(chosen.value);ref.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[choices.indexOf(chosen)]?.focus();}
 }}><span className="p0-radio" aria-hidden="true"/><span className="grow"><b>{choice.label}</b><small>{choice.help}</small></span></button>)}</div>;
}
