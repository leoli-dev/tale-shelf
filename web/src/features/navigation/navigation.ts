export type NavigationTransaction={to:string;proceed:()=>void;cancel:()=>void};
type Options={replace?:boolean;preserveView?:boolean;bookmarkJump?:boolean;readAlongJump?:boolean;onCommit?:(visitId:number)=>void};
let active:((to:string,options?:Options)=>void)|undefined;
let visit={id:0,kind:'initial' as 'initial'|'push'|'pop'};
let navScroll:{visitId:number;windowTop:number|null;mainTop:number|null}|null=null;
export function navigationVisit(){return visit;}
export function consumeNavigationScroll(visitId:number,elementScroll:boolean,top:number){
 if(!navScroll||navScroll.visitId!==visitId)return false;
 const expected=elementScroll?navScroll.mainTop:navScroll.windowTop;
 if(expected===null)return false;
 if(elementScroll)navScroll.mainTop=null;else navScroll.windowTop=null;
 if(navScroll.mainTop===null&&navScroll.windowTop===null)navScroll=null;
 return Math.abs(top-expected)<=1;
}
export function clearNavigationScroll(visitId?:number){
 if(visitId===undefined||navScroll?.visitId===visitId)navScroll=null;
}
export function navigate(to:string,options:Options={}){active?.(to,options);}
/** 回退操作被拒绝时用 `go()` 恢复位置，避免新增历史记录。 */
export function installNavigation(win:Window,changed:()=>void){
 visit={id:visit.id,kind:'initial'};
 const key='taleshelfPosition';
 const previousRestoration=win.history.scrollRestoration;win.history.scrollRestoration='manual';
 let index=Number.isInteger(win.history.state?.[key])?win.history.state[key]:0;
 win.history.replaceState({...win.history.state,[key]:index},'',win.location.href);
 let installed=true,interaction=0,scrollInput=0;const focusInput=()=>{interaction++;};win.document.addEventListener('focusin',focusInput,true);const interacted=()=>{interaction++;scrollInput++;};const inputEvents=['keydown','pointerdown','wheel','touchstart'] as const;inputEvents.forEach(name=>win.document.addEventListener(name,interacted,true));
 let restoring=false,replaying=false,pending:NavigationTransaction|null=null,afterRestore:(()=>void)|null=null,pendingScrollResetVisit:number|null=null;
 const views=new Map<number,{y:number;main:number;side:number;focus:string|null;sectionTop?:number}>();
 let restoreObserver:MutationObserver|null=null,restoreTimer:ReturnType<typeof setTimeout>|null=null,bookmarkTimer:ReturnType<typeof setTimeout>|null=null,releaseRestore:(()=>void)|null=null;
 function capture(link?:HTMLAnchorElement){
  // Touch navigation may activate a link without focusing it.
  const section=link?.id?.startsWith('book-section-')?link:null;
  const node=section??win.document.activeElement as HTMLElement|null;
  views.set(index,{
   y:win.scrollY,
   main:win.document.querySelector<HTMLElement>('.section-main')?.scrollTop??0,
   side:win.document.querySelector<HTMLElement>('.section-reader-side')?.scrollTop??0,
   focus:node?.id?`#${CSS.escape(node.id)}`:node?.getAttribute('aria-label')?`${node.tagName.toLowerCase()}[aria-label=${JSON.stringify(node.getAttribute('aria-label'))}]`:null,
   sectionTop:section?.getBoundingClientRect().top,
  });
 }
 function stopRestore(){restoreObserver?.disconnect();if(restoreTimer)clearTimeout(restoreTimer);if(bookmarkTimer)clearTimeout(bookmarkTimer);releaseRestore?.();releaseRestore=null;}
 function restore(preserveAfterLayout=false){
  stopRestore();const view=views.get(index),restoreVisit=visit.id;let cancelled=false,ownFocus=false,viewportRestored=false;
  const cancel=()=>{cancelled=true;stopRestore();};
  const focusChanged=()=>{if(!ownFocus)cancel();};
  const events=['keydown','pointerdown','wheel','touchstart'] as const;
  events.forEach(name=>win.document.addEventListener(name,cancel,true));win.document.addEventListener('focusin',focusChanged,true);
  releaseRestore=()=>{events.forEach(name=>win.document.removeEventListener(name,cancel,true));win.document.removeEventListener('focusin',focusChanged,true);};
  const apply=(expired=false)=>{
   if(!installed||cancelled||visit.id!==restoreVisit)return true;
   const reader=/^\/books\/[^/]+\/chapters\/[^/]+\/sections\/[^/]+$/.test(win.location.pathname),book=/^\/books\/[^/]+(?:\/chapters\/[^/]+)?$/.test(win.location.pathname);
   const main=win.document.querySelector<HTMLElement>('.section-main'),revision=new URLSearchParams(win.location.search).get('revision');
   // Reject obsolete reader DOM left mounted during a revision transition.
   if(reader&&!win.document.querySelector('.not-found')&&(!main||main.dataset&&(main.dataset.readerPath!==win.location.pathname||main.dataset.readerSelector!==(revision??'')||(revision?main.dataset.readerRevision!==revision:main.dataset.readerCurrent!=='true')))||book&&!win.document.querySelector('.book-page,.not-found'))return false;
   const search=win.location.pathname==='/library'&&new URLSearchParams(win.location.search).get('search')==='1';
   const saved=view?.focus?win.document.querySelector<HTMLElement>(view.focus):null;
   const reachable=(node:HTMLElement|null)=>!!node&&node.getClientRects().length>0&&!node.matches(':disabled')&&!node.closest('[inert],[hidden]');
   const panel=view?.focus?.startsWith('#section-bookmark-desktop-')?win.document.querySelector<HTMLElement>('.section-reader-side .section-bookmarks'):null;
   const waiting=!expired&&!reachable(saved)&&reachable(panel)&&panel?.dataset.bookmarksPending==='true';
   const node=search?win.document.getElementById('library-search'):reachable(saved)?saved:win.document.getElementById('main');
   if(!node)return false;
   if(!viewportRestored||!waiting){
    // Reveal only inside the independently scrolling aside; never move reader/window.
    if(node===saved){const side=node.closest<HTMLElement>('.section-reader-side');if(side){side.scrollTop=view?.side??0;const rect=node.getBoundingClientRect(),clip=side.getBoundingClientRect(),gap=5;if(rect.height>clip.height-gap*2||rect.top<clip.top+gap)side.scrollTop+=rect.top-clip.top-gap;else if(rect.bottom>clip.bottom-gap)side.scrollTop+=rect.bottom-clip.bottom+gap;}}
    ownFocus=true;node.focus({preventScroll:true});ownFocus=false;
   }
   // The bookmark deadline starts at reader readiness, independently of body loading.
   if(!viewportRestored){
    if(restoreTimer)clearTimeout(restoreTimer);
    if(waiting)bookmarkTimer=setTimeout(()=>{apply(true);stopRestore();},3000);
    // Wrapped titles change the height of a directory as blocks are laid out.
    // Restore the opened link's viewport position, falling back if it was removed.
    const targetY=node===saved&&view?.sectionTop!==undefined
     ? Math.max(0,win.scrollY+node.getBoundingClientRect().top-view.sectionTop)
     : view?.y??0;
    const targetMain=view?.main??0,movedWin=Math.abs((win.scrollY??0)-targetY)>0.5,movedMain=!!main&&Math.abs(main.scrollTop-targetMain)>0.5;
    if(movedWin||movedMain)navScroll={visitId:restoreVisit,windowTop:movedWin?targetY:null,mainTop:movedMain?targetMain:null};
    win.scrollTo(0,targetY);
    if(main)main.scrollTop=targetMain;
    viewportRestored=true;
   }
   return !waiting;
  };
  const finish=()=>{restoreObserver?.disconnect();if(restoreTimer)clearTimeout(restoreTimer);if(preserveAfterLayout&&view)win.requestAnimationFrame(()=>{if(!cancelled&&visit.id===restoreVisit){viewportRestored=false;apply();stopRestore();}});else stopRestore();};
  if(apply())finish();else{
   restoreObserver=new MutationObserver(()=>{if(apply())finish();});restoreObserver.observe(win.document.body,{childList:true,subtree:true,attributes:true,attributeFilter:['data-bookmarks-pending','data-reader-path','data-reader-selector','data-reader-revision','data-reader-current']});
   // Reader readiness itself remains bounded, without spending the bookmark wait.
   if(!viewportRestored)restoreTimer=setTimeout(()=>{const fallback=win.document.querySelector<HTMLElement>('.section-loading#main');if(!cancelled&&visit.id===restoreVisit){ownFocus=true;fallback?.focus({preventScroll:true});ownFocus=false;}stopRestore();},15000);
  }
 }
 function commit(kind:'push'|'pop',preserveView=false,bookmarkJump=false,readAlongJump=false,onCommit?:(visitId:number)=>void,resetScroll=false){stopRestore();visit={id:visit.id+1,kind};const needReset=resetScroll&&(win.scrollY??0)>0;pendingScrollResetVisit=needReset?visit.id:null;navScroll=needReset?{visitId:visit.id,windowTop:0,mainTop:null}:null;onCommit?.(visit.id);win.dispatchEvent(new Event('taleshelf:navigation-commit'));changed();const committed=visit.id,committedInteraction=interaction,committedScrollInput=scrollInput;win.requestAnimationFrame(()=>{if(pendingScrollResetVisit===committed)pendingScrollResetVisit=null;if(!installed||visit.id!==committed)return;if(needReset){if(scrollInput!==committedScrollInput)clearNavigationScroll(committed);else if(navScroll?.visitId===committed&&(win.scrollY??0)>0)win.scrollTo?.(0,0);return;}if(interaction!==committedInteraction)return;const anchoredReader=/^\/books\/[^/]+\/chapters\/[^/]+\/sections\/[^/]+$/.test(win.location.pathname)&&new URLSearchParams(win.location.search).has('offset');if(!bookmarkJump&&!readAlongJump&&!(kind==='push'&&anchoredReader&&!preserveView))restore(preserveView);});}
 function request(to:string,run:()=>void){if(pending)return;let settled=false;const transaction:NavigationTransaction={to,proceed(){if(settled)return;settled=true;pending=null;run();},cancel(){settled=true;pending=null;afterRestore=null;}};pending=transaction;const event=new CustomEvent<NavigationTransaction>('taleshelf:before-navigate',{cancelable:true,detail:transaction});if(win.dispatchEvent(event))transaction.proceed();}
 function push(to:string,options:Options={},link?:HTMLAnchorElement){const url=new URL(to,win.location.href);if(url.origin!==win.location.origin)return;const target=url.pathname+url.search+url.hash,same=target===win.location.pathname+win.location.search+win.location.hash;if(same&&!options.bookmarkJump&&!options.readAlongJump)return;request(target,()=>{if(!options.replace||!options.preserveView)capture(link);const carryReset=!!options.replace&&!!options.preserveView&&!!options.readAlongJump&&pendingScrollResetVisit===visit.id;if(!same){if(options.replace)win.history.replaceState({...win.history.state,[key]:index},'',target);else{index++;win.history.pushState({[key]:index},'',target);}}const resetScroll=(!same&&!!options.readAlongJump&&!options.preserveView)||carryReset;commit(options.replace&&options.preserveView?visit.kind==='pop'?'pop':'push':'push',!!options.replace&&!!options.preserveView,!!options.bookmarkJump,!!options.readAlongJump,options.onCommit,resetScroll);});}
 function pop(){const next=win.history.state?.[key];if(!Number.isInteger(next)){changed();return;}if(restoring){restoring=false;const resume=afterRestore;afterRestore=null;resume?.();return;}if(replaying){replaying=false;index=next;commit('pop');return;}const delta=next-index;if(!delta)return;capture();const to=win.location.pathname+win.location.search;let allowed=true;request(to,()=>{if(allowed){index=next;commit('pop');}else{const replay=()=>{replaying=true;win.history.go(delta);};if(restoring)afterRestore=replay;else replay();}});if(pending){allowed=false;restoring=true;win.history.go(-delta);}}
 const click=(event:MouseEvent)=>{const anchor=(event.target as Element).closest<HTMLAnchorElement>('a[href]');if(!anchor||event.defaultPrevented||event.button!==0||event.metaKey||event.ctrlKey||event.shiftKey||event.altKey||anchor.hasAttribute('download')||anchor.target&&anchor.target!=='_self')return;const url=new URL(anchor.href);if(url.origin!==win.location.origin||url.hash)return;event.preventDefault();anchor.closest('details')?.removeAttribute('open');push(url.pathname+url.search,{},anchor);};
 active=push;win.addEventListener('popstate',pop);win.document.addEventListener('click',click);
 return()=>{installed=false;navScroll=null;pendingScrollResetVisit=null;win.document.removeEventListener('focusin',focusInput,true);inputEvents.forEach(name=>win.document.removeEventListener(name,interacted,true));active=undefined;win.history.scrollRestoration=previousRestoration;stopRestore();win.removeEventListener('popstate',pop);win.document.removeEventListener('click',click);};
}
