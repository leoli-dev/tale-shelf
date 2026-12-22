import type { ReactNode } from 'react';
import './StatusChip.css';
export function StatusChip({kind='ok',children}:{kind?:''|'ok'|'offline'|'auth'|'error';children:ReactNode}) { return <span className={`p0-chip ${kind}`}>{children}</span>; }
