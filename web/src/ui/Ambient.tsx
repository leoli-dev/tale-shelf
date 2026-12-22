import './Ambient.css';
import type { CSSProperties } from 'react';
export function Ambient({src}:{src?:string}){return src?<div className="p0-ambient" style={{'--cover-image':`url(${JSON.stringify(src)})`} as CSSProperties} aria-hidden="true"/>:null;}
