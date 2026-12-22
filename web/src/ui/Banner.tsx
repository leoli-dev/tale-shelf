import type { ReactNode } from 'react';
import { Icon, type IconName } from './Icon';
import './Banner.css';
export function Banner({kind='info',children,id,icon}:{kind?:'info'|'warn';children:ReactNode;id?:string;icon?:IconName}) { const selected=kind==='warn'?'warning':icon;return <div id={id} className={`p0-banner ${kind}`} role={kind==='warn'?'alert':'status'}>{selected&&<Icon name={selected}/>}<div className="grow">{children}</div></div>; }
