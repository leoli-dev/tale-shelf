import {useLayoutEffect,useRef,useState,type CSSProperties} from 'react';
import './controls.css';

export function Scrubber({ label, value, min = 0, max = 100, step = 1, valueText, onChange }: {
  label: string; value: number; min?: number; max?: number; step?: number;
  valueText?: string; onChange: (value: number) => void;
}) {
  const percent = max > min ? Math.min(100, Math.max(0, (value - min) * 100 / (max - min))) : 0;
  return <input className="ts-scrubber" type="range" aria-label={label} aria-valuetext={valueText}
    min={min} max={max} step={step} value={value} onChange={e => onChange(e.currentTarget.valueAsNumber)}
    style={{ '--scrubber-progress': `${percent}%` } as CSSProperties} />;
}

// Player timelines opt in to deferred seeking. Settings retain the native range above.
export function TimelineScrubber({label,value,max,disabled=false,valueText,format,onChange,onDragging}: {
 label:string;value:number;max:number;disabled?:boolean;valueText:string;format:(n:number)=>string;
 onChange:(n:number,keyboard:boolean)=>void;onDragging:(active:boolean)=>void;
}) {
 const ref=useRef<HTMLDivElement>(null),gesture=useRef<{id:number;value:number;rect:DOMRect}|null>(null);
 const [preview,setPreview]=useState<number|null>(null);
 const callbacks=useRef({onChange,onDragging});callbacks.current={onChange,onDragging};
 const cancel=()=>{
  const g=gesture.current;gesture.current=null;setPreview(null);
  if(g){callbacks.current.onDragging(false);if(ref.current?.hasPointerCapture(g.id))ref.current.releasePointerCapture(g.id);}
 };
 useLayoutEffect(()=>{
  const node=ref.current;if(!node)return;
  const observer=new ResizeObserver(cancel);observer.observe(node);
  const escape=(e:KeyboardEvent)=>{if(e.key==='Escape')cancel();};
  window.addEventListener('keydown',escape);window.addEventListener('resize',cancel);
  return()=>{observer.disconnect();window.removeEventListener('keydown',escape);window.removeEventListener('resize',cancel);cancel();};
 },[]);
 useLayoutEffect(cancel,[disabled,max]);
 const at=(x:number)=>{const r=ref.current!.getBoundingClientRect();return Math.min(max,Math.max(0,(x-r.left)/r.width*max));};
 const current=(id:number)=>{const g=gesture.current;if(g?.id!==id)return false;const r=ref.current!.getBoundingClientRect();if(['left','top','width','height'].some(k=>r[k as keyof DOMRect]!==g.rect[k as keyof DOMRect])){cancel();return false;}return true;};
 const shown=preview??value,percent=max>0?Math.min(100,Math.max(0,shown/max*100)):0;
 return <div ref={ref} className={`ts-scrubber ts-timeline-scrubber${preview===null?'':' dragging'}`} role="slider" tabIndex={disabled?-1:0}
  aria-label={label} aria-disabled={disabled} aria-valuemin={0} aria-valuemax={max} aria-valuenow={shown}
  aria-valuetext={preview===null?valueText:`预览 ${format(preview)} / ${format(max)}`}
  style={{'--scrubber-progress':`${percent}%`} as CSSProperties}
  onPointerDown={e=>{if(disabled||e.button!==0||gesture.current)return;e.preventDefault();e.currentTarget.focus();const n=at(e.clientX);gesture.current={id:e.pointerId,value:n,rect:e.currentTarget.getBoundingClientRect()};e.currentTarget.setPointerCapture(e.pointerId);setPreview(n);callbacks.current.onDragging(true);}}
  onPointerMove={e=>{if(!current(e.pointerId))return;gesture.current!.value=at(e.clientX);setPreview(gesture.current!.value);}}
  onPointerUp={e=>{if(!current(e.pointerId))return;const n=at(e.clientX);cancel();if(!disabled)callbacks.current.onChange(n,false);}}
  onPointerCancel={e=>{if(gesture.current?.id===e.pointerId)cancel();}} onLostPointerCapture={e=>{if(gesture.current?.id===e.pointerId)cancel();}}
  onKeyDown={e=>{if(disabled||gesture.current||e.altKey||e.ctrlKey||e.metaKey)return;const n=e.key==='Home'?0:e.key==='End'?max:['ArrowLeft','ArrowDown'].includes(e.key)?value-5:['ArrowRight','ArrowUp'].includes(e.key)?value+5:null;if(n===null)return;e.preventDefault();callbacks.current.onChange(Math.min(max,Math.max(0,n)),true);}}>
  <span className="ts-timeline-thumb"/>{preview!==null&&<span className="ts-timeline-preview">预览 <b>{format(preview)}</b><small>松开后跳到这里</small></span>}
 </div>;
}
