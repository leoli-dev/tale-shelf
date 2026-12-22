import type { CSSProperties } from 'react';
import './Progress.css';
export function Progress({value,label}:{value:number;label:string}) { const current=Math.max(0,Math.min(100,value));return <span className="p0-progress" role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={current} style={{'--progress':`${current}%`} as CSSProperties}><span/></span>; }
