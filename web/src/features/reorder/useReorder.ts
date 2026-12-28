import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { move,step,type Group } from './order';
export type GestureOwner={current:{controller:symbol;pointerId:number|null;cancel:()=>void}|null};
function reveal(node:HTMLElement){
 node.focus({preventScroll:true});
 const page=node.closest('.book-page'),header=document.querySelector('.p0-header'),bar=page?.querySelector('.book-reorder-bar'),chapter=node.closest('[data-chapter-block]')?.querySelector('.p0-chapter');
 const top=Math.max(header?.getBoundingClientRect().bottom??0,bar?.getBoundingClientRect().bottom??0,chapter&&!chapter.contains(node)?chapter.getBoundingClientRect().bottom:0)+6,r=node.getBoundingClientRect();
 if(r.top<top)window.scrollBy(0,r.top-top);else if(r.bottom>innerHeight-6)window.scrollBy(0,r.bottom-innerHeight+6);
}
export function useReorder({groups,disabled,disabledReason,onCommit,label,unit='项',groupName,onAnnouncement,onPreviewGroup,ownership:sharedOwnership,lockGroups=false,contextKey='',canPreview=()=>true}:{canPreview?:(groups:Group[])=>boolean;lockGroups?:boolean;contextKey?:string;ownership?:GestureOwner;groups:Group[];disabled:boolean;disabledReason?:string;onCommit:(id:string,groups:Group[])=>Promise<boolean>;label:(id:string)=>string;unit?:string;groupName?:(id:string)=>string;onAnnouncement?:(value:string)=>void;onPreviewGroup?:(id:string)=>void}) {
 const localOwnership=useRef<GestureOwner['current']>(null),ownership=sharedOwnership??localOwnership,controller=useRef(Symbol('reorder'));
 function owns(){return ownership.current?.controller===controller.current;}
 function release(){if(owns())ownership.current=null;}
 const invalidPointerTarget=useRef(false);
 const gestureContext=useRef<{key:string;path:string;groups:string}|null>(null);
 const groupsKey=JSON.stringify(groups);
 const [active,setActive]=useState<string|null>(null),[preview,setPreview]=useState<Group[]|null>(null),[announcement,setAnnouncement]=useState('');
 // The active handle can jump out of the viewport. Keep its ID across the
 // return to the saved order, so cancellation and deferred focus can find it.
 const [lastPicked,setLastPicked]=useState<string|null>(null);
 const draft=useRef<Group[]|null>(null),picked=useRef<string|null>(null),origin=useRef<{x:number;y:number;id:string;pointerId:number}|null>(null),dragged=useRef(false);
 const handles=useRef(new Map<string,HTMLButtonElement>()),mounted=useRef(true),intent=useRef(0),pendingFocus=useRef<{id:string;group?:string;serial:number;path:string}|null>(null),inFlightFocus=useRef<{id:string;serial:number}|null>(null),focusAttempt=useRef(()=>{});
 const [,wakeFocus]=useState(0);
 function abandonFocus(){intent.current++;pendingFocus.current=null;inFlightFocus.current=null;}
 focusAttempt.current=()=>{
  const request=pendingFocus.current;if(!request||disabled||!mounted.current)return;
  if(request.serial!==intent.current||request.path!==location.pathname+location.search){pendingFocus.current=null;return;}
  const node=handles.current.get(request.id);
  if(!node?.isConnected||node.disabled||node.getAttribute('aria-pressed')!=='false'||!node.getClientRects().length||request.group&&node.closest<HTMLElement>('[data-drop-group]')?.dataset.dropGroup!==request.group)return;
  if(document.activeElement!==document.body&&document.activeElement!==node){abandonFocus();return;}
  reveal(node);if(document.activeElement===node)pendingFocus.current=null;
 };
 function register(id:string,node:HTMLButtonElement|null){if(node){handles.current.set(id,node);focusAttempt.current();}else handles.current.delete(id);}
 useLayoutEffect(()=>{focusAttempt.current();});
 useEffect(()=>{mounted.current=true;const interact=()=>{if(pendingFocus.current||inFlightFocus.current)abandonFocus();};const focused=(event:FocusEvent)=>{const request=pendingFocus.current??inFlightFocus.current,node=event.target;if(request&&node instanceof HTMLElement&&node!==document.body&&node.dataset.reorderId!==request.id)abandonFocus();};window.addEventListener('pointerdown',interact,true);window.addEventListener('keydown',interact,true);window.addEventListener('focusin',focused);window.addEventListener('taleshelf:before-navigate',interact);window.addEventListener('popstate',interact);return()=>{mounted.current=false;release();abandonFocus();window.removeEventListener('pointerdown',interact,true);window.removeEventListener('keydown',interact,true);window.removeEventListener('focusin',focused);window.removeEventListener('taleshelf:before-navigate',interact);window.removeEventListener('popstate',interact);};},[]);
 useEffect(()=>{if(announcement)onAnnouncement?.(announcement);},[announcement]);
 const pointerHandlers=useRef({move:(_event:globalThis.PointerEvent)=>{},up:(_event:globalThis.PointerEvent)=>{},cancel:(_event?:globalThis.PointerEvent)=>{}});
 useEffect(()=>{if(disabled){release();origin.current=null;dragged.current=false;picked.current=null;draft.current=null;setActive(null);setPreview(null);}},[disabled]);
 useLayoutEffect(()=>{if(picked.current&&gestureContext.current&&(gestureContext.current.key!==contextKey||gestureContext.current.groups!==groupsKey))cancel(false);},[contextKey,groupsKey]);
 useLayoutEffect(()=>{if(active&&!origin.current){const node=handles.current.get(active);if(node)reveal(node);}},[active,preview]);
 useEffect(()=>{const move=(event:globalThis.PointerEvent)=>pointerHandlers.current.move(event),up=(event:globalThis.PointerEvent)=>pointerHandlers.current.up(event),cancel=(event?:globalThis.PointerEvent)=>pointerHandlers.current.cancel(event),escape=(event:globalThis.KeyboardEvent)=>{if(event.key==='Escape'&&!event.defaultPrevented&&!document.querySelector('dialog[open]')&&(origin.current||picked.current)){event.preventDefault();cancel();}};window.addEventListener('pointermove',move);window.addEventListener('pointerup',up);window.addEventListener('pointercancel',cancel);window.addEventListener('keydown',escape);return()=>{window.removeEventListener('pointermove',move);window.removeEventListener('pointerup',up);window.removeEventListener('pointercancel',cancel);window.removeEventListener('keydown',escape);};},[]);
 function begin(id:string){
  const group=groups.find(g=>g.items.includes(id));
  if(!group||ownership.current&&!owns())return;
  gestureContext.current={key:contextKey,path:location.pathname+location.search,groups:groupsKey};
  ownership.current??={controller:controller.current,pointerId:null,cancel:()=>cancel(false)};
  picked.current=id;
  draft.current=groups.map(g=>({...g,items:g.items.slice()}));
  setLastPicked(id);
  setActive(id);
  setPreview(draft.current);
  setAnnouncement(`已拿起「${label(id)}」，第 ${group.items.indexOf(id)+1} ${unit}，共 ${group.items.length} ${unit}。用方向键移动，Enter 放下，Esc 取消。`);
 }
 function cancel(restoreFocus=true,announce=true){
  release();
  origin.current=null;
  dragged.current=false;
  const id=picked.current;
  picked.current=null;
  draft.current=null;
  setActive(null);
  setPreview(null);
  setAnnouncement(announce?'没有移动':'');
  if(restoreFocus&&id)requestAnimationFrame(()=>{
   const node=handles.current.get(id);
   if(node?.isConnected&&(document.activeElement===document.body||document.activeElement===node))reveal(node);
  });
 }
 function blur(id:string){requestAnimationFrame(()=>{if(picked.current===id&&!origin.current&&document.activeElement!==document.querySelector(`[data-reorder-id="${id}"]`))cancel(false);});}
 async function finish(){if(disabled||!gestureContext.current||gestureContext.current.key!==contextKey||gestureContext.current.path!==location.pathname+location.search||gestureContext.current.groups!==groupsKey){cancel(false);return;}release();const id=picked.current,value=draft.current;picked.current=null;draft.current=null;setActive(null);setPreview(null);if(!id||!value)return;const serial=++intent.current,path=location.pathname+location.search;inFlightFocus.current={id,serial};let saved=false;if(JSON.stringify(value)===JSON.stringify(groups))setAnnouncement('没有移动');else try{saved=await onCommit(id,value);if(!mounted.current)return;const destination=value.find(g=>g.items.includes(id))!;setAnnouncement(saved?`「${label(id)}」已移到 ${groupName?.(destination.id)??'书中'}，第 ${destination.items.indexOf(id)+1} ${unit}`:'没有移动');}catch{if(!mounted.current)return;setAnnouncement('没有移动');}if(mounted.current&&intent.current===serial){inFlightFocus.current=null;pendingFocus.current={id,group:saved?value.find(g=>g.items.includes(id))?.id:undefined,serial,path};wakeFocus(v=>v+1);}}
 function key(id:string,event:KeyboardEvent){if(disabled||ownership.current&&!owns())return;if(origin.current){if(event.key==='Escape'){event.preventDefault();cancel();}return;}if(active===id&&event.key==='Tab'){event.preventDefault();cancel(false);requestAnimationFrame(()=>{const nodes=Array.from(document.querySelectorAll<HTMLElement>('a[href],button,input,select,textarea,summary')).filter(n=>n.tabIndex>=0&&!n.matches(':disabled')&&n.getClientRects().length&&getComputedStyle(n).visibility!=='hidden');const at=nodes.findIndex(n=>n.dataset.reorderId===id);nodes[at+(event.shiftKey?-1:1)]?.focus();});return;}if(['Enter',' '].includes(event.key)){event.preventDefault();if(active===id)void finish();else begin(id);}else if(active===id&&['ArrowUp','ArrowDown','Home','End','Escape'].includes(event.key)){event.preventDefault();if(event.key==='Escape'){cancel();return;}let next=draft.current!;if(event.key==='Home'||event.key==='End'){const g=next.find(g=>g.items.includes(id))!;next=move(next,id,g.id,event.key==='Home'?0:g.items.length-1);}else if(lockGroups){const g=next.find(g=>g.items.includes(id))!;next=move(next,id,g.id,g.items.indexOf(id)+(event.key==='ArrowUp'?-1:1));}else next=step(next,id,event.key==='ArrowUp'?-1:1);if(!canPreview(next)){setAnnouncement('这个位置不能整批移动。');return;}const g=next.find(g=>g.items.includes(id))!;onPreviewGroup?.(g.id);draft.current=next;setPreview(next);setAnnouncement(`「${label(id)}」，${groupName?.(g.id)??'书中'}，第 ${g.items.indexOf(id)+1} ${unit}，共 ${g.items.length} ${unit}`);}}
 function pointer(id:string,event:PointerEvent){
  if(disabled||event.button!==0||origin.current||ownership.current?.pointerId!=null)return;
  ownership.current?.cancel();
  ownership.current={controller:controller.current,pointerId:event.pointerId,cancel:()=>cancel(false)};
  invalidPointerTarget.current=false;origin.current={x:event.clientX,y:event.clientY,id,pointerId:event.pointerId};dragged.current=false;event.currentTarget.setPointerCapture(event.pointerId);
 }
 function hit(event:Pick<PointerEvent,'clientX'|'clientY'>){const node=document.elementFromPoint(event.clientX,event.clientY);if(groups.length===1&&groups[0].id==='chapters')return node?.closest<HTMLElement>('[data-chapter-block]')??null;return node?.closest<HTMLElement>('[data-drop-group]:not([data-chapter-block])')??node?.closest<HTMLElement>('[data-section-group]')??null;}
 function pointerMove(event:globalThis.PointerEvent){const start=origin.current;if(!start||!owns()||event.pointerId!==start.pointerId)return;if(!dragged.current){if(Math.hypot(event.clientX-start.x,event.clientY-start.y)<6)return;dragged.current=true;begin(start.id);}const target=hit(event),node=handles.current.get(start.id),page=node?.closest('.book-page'),bar=page?.querySelector('.book-reorder-bar'),header=document.querySelector('.p0-header'),chapter=groups[0]?.id==='chapters'?null:(target??node)?.closest('[data-chapter-block]')?.querySelector('.p0-chapter');if(event.clientY>window.innerHeight-44)window.scrollBy(0,16);if(event.clientY<Math.max(bar?.getBoundingClientRect().bottom??0,header?.getBoundingClientRect().bottom??0,chapter?.getBoundingClientRect().bottom??0)+6)window.scrollBy(0,-16);if(!target)return;const group=target.dataset.sectionGroup??target.dataset.dropGroup!,after=target.dataset.dropId;const base=draft.current??groups,g=base.find(g=>g.id===group);if(!g||lockGroups&&!g.items.includes(start.id)||after&&!g.items.includes(after))return;const without=g.items.filter(id=>id!==start.id);const position=after?without.indexOf(after)+(event.clientY>target.getBoundingClientRect().top+target.getBoundingClientRect().height/2?1:0):0;if(after===start.id){invalidPointerTarget.current=!canPreview(base);return;}const next=move(base,start.id,group,Math.max(0,position));invalidPointerTarget.current=!canPreview(next);if(invalidPointerTarget.current){setAnnouncement('这个位置不能整批移动。');return;}draft.current=next;setPreview(next);}
 pointerHandlers.current={move:pointerMove,up:event=>{if(!origin.current||!owns()||event.pointerId!==origin.current.pointerId)return;const valid=hit(event);if(!valid||!(draft.current??groups).some(g=>g.id===(valid.dataset.sectionGroup??valid.dataset.dropGroup)&&(!lockGroups||g.items.includes(origin.current!.id))&&(!valid.dataset.dropId||g.items.includes(valid.dataset.dropId)))){origin.current=null;dragged.current=false;cancel();return;}if(dragged.current)pointerMove(event);if(invalidPointerTarget.current){cancel();return;}origin.current=null;release();if(dragged.current){dragged.current=false;void finish();}},cancel:event=>{if(event&&(!origin.current||!owns()||event.pointerId!==origin.current.pointerId))return;cancel();}};
 return {active,lastPicked,preview,announcement,key,pointer,cancel,blur,register,disabledReason};
}
