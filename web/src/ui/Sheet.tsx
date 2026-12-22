import { useSiteStyle } from '../theme/siteAppearance';
import './Sheet.css';
import {allowSheetDismiss} from './sheetPull';
import { useId, useLayoutEffect, useRef, type ReactNode } from 'react';
import { Button } from './Button';
import { Icon } from './Icon';
import {navigationVisit} from '../features/navigation/navigation';

export function Sheet({ open, onClose, title, subtitle, subtitleKind='account', children, closeDisabled, dismissible=false, lightDismiss=false, closable=true, trapFocus=true, wide=false, sheet=false, side=false, className='', headerStart, headerEnd, fallbackFocus, returnFocus, shouldRestoreFocus }: {
  open: boolean; onClose: () => void; title: string; subtitle?:string; subtitleKind?:'account'|'book'; children: ReactNode; closeDisabled?: boolean; dismissible?:boolean;lightDismiss?:boolean; closable?:boolean; trapFocus?:boolean; wide?:boolean; sheet?:boolean;side?:boolean;className?:string;headerStart?:ReactNode;headerEnd?:ReactNode;fallbackFocus?:()=>HTMLElement|null;returnFocus?:()=>HTMLElement|null;shouldRestoreFocus?:()=>boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  const orbit = useSiteStyle() === 'orbit-glass';
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!open || !dismissible || closeDisabled || !dialog) return;
    if (orbit) return allowSheetDismiss(dialog);
    if (lightDismiss) {
      dialog.setAttribute('closedby', 'any');
      return () => dialog.removeAttribute('closedby');
    }
  }, [orbit, open, dismissible, closeDisabled, lightDismiss]);
  useLayoutEffect(() => {
    if (!open || !ref.current) return;
    const dialog = ref.current;
    const trigger = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const visit=navigationVisit().id;
    dialog.showModal();
    dialog.querySelector<HTMLElement>('[data-initial-focus]')?.focus();
    return () => {
      dialog.close();
      const restored=document.activeElement;
      // A removed trigger can leave focus inside the closing dialog until React detaches it.
      const stillInside=dialog.contains(restored);
      // Layout cleanup can run before React removes the trigger or moves its
      // card. Resolve the connected target after that DOM commit, so an
      // immediate terminal cancellation cannot restore a soon-removed button.
      queueMicrotask(() => {
        // A successful action can replace its button in this same commit.
        const triggerRemoved=restored===trigger&&trigger?.isConnected===false;
        const lostFocus=document.activeElement===document.body&&(stillInside||triggerRemoved);
        if(navigationVisit().id!==visit||(document.activeElement!==restored&&!lostFocus)||shouldRestoreFocus?.()===false)return;
        const visible=(node:HTMLElement|null|undefined)=>node?.isConnected&&node.getClientRects().length&&!node.matches(':disabled');
        const requested=returnFocus?.()??trigger;
        const target=visible(requested)?requested:fallbackFocus?.();
        const parent=document.querySelector('dialog[open]');
        if(parent&&(!target||!parent.contains(target)))return;
        target?.focus({preventScroll: true});
      });
    };
  }, [open]);
  useLayoutEffect(()=>{
    const dialog=ref.current,active=document.activeElement;
    // Disabling every control can make the browser drop focus onto body.
    // Keep the busy modal itself as a reachable keyboard trap in that case.
    if(open&&closeDisabled&&dialog?.open&&(!active||active===document.body||dialog.contains(active)&&active.matches(':disabled')))dialog.focus({preventScroll:true});
  },[open,closeDisabled]);
  return <dialog ref={ref} tabIndex={-1} className={`ts-sheet ${wide ? 'wide' : ''} ${sheet ? 'sheet' : ''} ${side?'side':''} ${className}`} aria-labelledby={heading}
    onKeyDown={event=>{
      if(!trapFocus||event.key!=='Tab')return;
      const controls=Array.from(ref.current?.querySelectorAll<HTMLElement>('a[href],button,input,select,textarea,[tabindex]')??[]).filter(node=>node.tabIndex>=0&&!node.matches(':disabled')&&!node.closest('[hidden],[inert]')&&node.getClientRects().length>0);
      // Only the selected radio is a Tab stop in a group with a selection.
      const stops=controls.filter(node=>!node.matches('input[type="radio"]:not(:checked):not(:indeterminate)'));
      const first=stops[0],last=stops.at(-1);
      if(!first){event.preventDefault();ref.current?.focus();return;}
      if(event.shiftKey&&document.activeElement===first){event.preventDefault();last?.focus();}
      else if(!event.shiftKey&&document.activeElement===last){event.preventDefault();first?.focus();}
    }}
    onCancel={event => { event.preventDefault(); if (!closeDisabled) onClose(); }}
    onClose={() => { if (open && !ref.current?.open) onClose(); }}>
    <header>{headerStart}<div className="sheet-heading"><h2 id={heading}>{title}</h2>{subtitle&&<p className={`sheet-sub ${subtitleKind}`}>{subtitle}</p>}</div>{headerEnd}
      {closable&&<Button variant="icon" aria-label="关闭" disabled={closeDisabled} title={closeDisabled?'正在提交，请稍候':undefined} onClick={onClose}><Icon name="close" /></Button>}
    </header>
    {children}
  </dialog>;
}
