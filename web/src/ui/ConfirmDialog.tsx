import { useLayoutEffect, useRef, type ReactNode } from 'react';
import { Sheet } from './Sheet';
import { Button } from './Button';
import './ConfirmDialog.css';
export function ConfirmDialog({open,onClose,onConfirm,title,subtitle,children,label='永久删除',danger=true,busy=false,confirmDisabled=false,disabledReason,className='',cancelLabel='取消',fallbackFocus,returnFocus,shouldRestoreFocus}:{open:boolean;onClose:()=>void;onConfirm:()=>void;title:string;subtitle?:string;children:ReactNode;label?:string;danger?:boolean;busy?:boolean;confirmDisabled?:boolean;disabledReason?:string;className?:string;cancelLabel?:string;fallbackFocus?:()=>HTMLElement|null;returnFocus?:()=>HTMLElement|null;shouldRestoreFocus?:()=>boolean}) { const cancel=useRef<HTMLButtonElement>(null);useLayoutEffect(()=>{
 // A pending preflight opens with disabled buttons. Recover Cancel only while
 // focus is still unclaimed; a retry or another deliberate target keeps focus.
 const dialog=cancel.current?.closest('dialog');
 if(open&&!busy&&(document.activeElement===dialog||document.activeElement===document.body))cancel.current?.focus();
},[open,busy]);return <Sheet shouldRestoreFocus={shouldRestoreFocus} returnFocus={returnFocus} fallbackFocus={fallbackFocus} className={className} closable={false} open={open} onClose={onClose} closeDisabled={busy} title={title} subtitle={subtitle} subtitleKind="book"><div className="confirm-dialog-body">{children}</div><div className="confirm-dialog-actions"><Button ref={cancel} data-initial-focus onClick={onClose} disabled={busy} title={busy?'正在处理，请稍候':undefined}>{cancelLabel}</Button><Button variant={danger?'danger':'primary'} onClick={onConfirm} disabled={busy||confirmDisabled} title={busy?'正在处理，请稍候':confirmDisabled?disabledReason:undefined}>{busy?'正在处理…':label}</Button></div></Sheet>; }
