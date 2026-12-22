import {navigationVisit} from '../navigation/navigation';

/** 只有发起操作的交互仍拥有焦点时，延迟动作才可移动焦点。 */
export function focusIntent(source:HTMLElement|null,watchFocus=true){
 const visit=navigationVisit().id;let interrupted=false;
 const interrupt=()=>{interrupted=true;};
 const focus=(event:Event)=>{if(event.target!==source&&event.target!==document.body)interrupt();};
 const events=['pointerdown','keydown','wheel','touchstart'] as const;
 events.forEach(name=>document.addEventListener?.(name,interrupt,true));
 if(watchFocus)document.addEventListener?.('focusin',focus,true);
 return {
  eligible:()=>!interrupted&&navigationVisit().id===visit,
  release(){events.forEach(name=>document.removeEventListener?.(name,interrupt,true));document.removeEventListener?.('focusin',focus,true);},
 };
}
export function reachable(node:HTMLElement|null|undefined){return !!node?.isConnected&&node.getClientRects().length>0&&!node.matches(':disabled')&&!node.closest('[inert],[hidden]');}
