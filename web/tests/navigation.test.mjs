import {test} from 'node:test';
import assert from 'node:assert/strict';
import {installNavigation,navigate,navigationVisit} from '../src/features/navigation/navigation.ts';
class Browser extends EventTarget{
 constructor(){super();this.location=new URL('https://synthetic/library');this.scrollY=0;this.document=new EventTarget();this.document.activeElement=null;this.document.querySelector=()=>null;this.document.getElementById=()=>null;this.requestAnimationFrame=()=>0;const entries=[{url:this.location.href,state:null}];let at=0;const owner=this;this.history={get length(){return entries.length;},get state(){return entries[at].state;},scrollRestoration:'auto',replaceState(state,_,url){entries[at]={state,url:new URL(url,owner.location).href};owner.location=new URL(entries[at].url);},pushState(state,_,url){entries.splice(++at);entries.push({state,url:new URL(url,owner.location).href});owner.location=new URL(entries[at].url);},go(delta){setImmediate(()=>{if(at+delta<0||at+delta>=entries.length)return;at+=delta;owner.location=new URL(entries[at].url);owner.dispatchEvent(new Event('popstate'));});}};}
}
const flush=async()=>{await new Promise(setImmediate);await new Promise(setImmediate);};
test('canceled and confirmed Back preserve the original history entries and Forward destination',async()=>{
 const win=new Browser();const visited=[];const stop=installNavigation(win,()=>visited.push(win.location.pathname));navigate('/book');navigate('/reader');assert.equal(win.history.length,3);
 let transaction;const guard=e=>{e.preventDefault();transaction=e.detail;};win.addEventListener('taleshelf:before-navigate',guard);
 win.history.go(-1);await flush();assert.equal(win.location.pathname,'/reader');transaction.cancel();assert.equal(win.history.length,3);
 win.history.go(-1);await flush();transaction.proceed();await flush();assert.equal(win.location.pathname,'/book');assert.equal(win.history.length,3);win.removeEventListener('taleshelf:before-navigate',guard);
 win.history.go(-1);await flush();assert.equal(win.location.pathname,'/library');win.history.go(1);await flush();assert.equal(win.location.pathname,'/book');win.history.go(1);await flush();assert.equal(win.location.pathname,'/reader');stop();assert.equal(win.history.scrollRestoration,'auto');
});
test('confirmation before the rollback event queues exactly one replay',async()=>{
 const win=new Browser();const stop=installNavigation(win,()=>{});navigate('/book');navigate('/reader');win.addEventListener('taleshelf:before-navigate',event=>{event.preventDefault();setImmediate(()=>event.detail.proceed());});win.history.go(-1);await flush();await flush();assert.equal(win.location.pathname,'/book');assert.equal(win.history.length,3);stop();
});

test('navigation visits distinguish committed POP from direct/pushed chapter intent',async()=>{
 const win=new Browser();const stop=installNavigation(win,()=>{});
 assert.equal(navigationVisit().kind,'initial');
 navigate('/chapter');const pushed=navigationVisit();assert.equal(pushed.kind,'push');
 navigate('/reader');assert.ok(navigationVisit().id>pushed.id);
 win.history.go(-1);await flush();assert.equal(navigationVisit().kind,'pop');
 let transaction;win.addEventListener('taleshelf:before-navigate',e=>{e.preventDefault();transaction=e.detail;});
 const before=navigationVisit();win.history.go(-1);await flush();transaction.cancel();
 assert.equal(navigationVisit(),before,'canceled history navigation must not publish a new visit');
 stop();
});

test('canonical replace preserves the original POP view and history entry instead of capturing a loading reader',async()=>{
 const win=new Browser(),main={scrollTop:0,focus(){}};
 win.document.querySelector=()=>main;win.document.getElementById=()=>main;
 win.scrollTo=(_x,y)=>{win.scrollY=y;};win.requestAnimationFrame=callback=>{setImmediate(callback);return 0;};
 const stop=installNavigation(win,()=>{}),search='?revision=saved&offset=5&bookmark=1';
 navigate('/books/b/chapters/old/sections/s'+search);await flush();
 main.scrollTop=240;win.scrollY=30;navigate('/library');await flush();
 win.history.go(-1);await flush();assert.equal(main.scrollTop,240);
 main.scrollTop=0;win.scrollY=0;
 navigate('/books/b/chapters/current/sections/s'+search,{replace:true,preserveView:true});await flush();
 assert.equal(win.history.length,3);assert.equal(main.scrollTop,240);assert.equal(win.scrollY,30);assert.equal(win.location.search,search);
 win.history.go(-1);await flush();assert.equal(win.location.pathname,'/library');
 win.history.go(1);await flush();assert.equal(win.location.pathname,'/books/b/chapters/current/sections/s');assert.equal(main.scrollTop,240);stop();
});
test('bookmark pushes have one jump owner, same URL reactivates without another entry, and POP restores manual view',async()=>{
 const win=new Browser(),frames=[],main={scrollTop:0,focus(){}};let focus=0,changed=0;
 win.document.querySelector=()=>main;win.document.getElementById=()=>({focus(){focus++;}});
 win.scrollTo=()=>{};win.requestAnimationFrame=callback=>{frames.push(callback);return frames.length;};
 const stop=installNavigation(win,()=>changed++),reader='/books/b/chapters/c/sections/s';
 navigate(reader);frames.splice(0).forEach(f=>f());main.scrollTop=300;
 navigate(reader+'?offset=10',{bookmarkJump:true});frames.splice(0).forEach(f=>f());assert.equal(main.scrollTop,300);const firstFocus=focus;
 main.scrollTop=650;navigate(reader+'?offset=20',{bookmarkJump:true});frames.splice(0).forEach(f=>f());assert.equal(focus,firstFocus);
 const length=win.history.length,id=navigationVisit().id;
 navigate(reader+'?offset=20',{bookmarkJump:true});assert.equal(win.history.length,length);assert.equal(navigationVisit().id,id+1);assert.equal(changed,4);
 frames.splice(0).forEach(f=>f());win.history.go(-1);await flush();frames.splice(0).forEach(f=>f());assert.equal(main.scrollTop,650);assert.equal(navigationVisit().kind,'pop');
 win.history.go(-1);await flush();frames.splice(0).forEach(f=>f());assert.equal(main.scrollTop,300);stop();
});
test('outgoing restore frames cannot focus or scroll the next route',()=>{
 const win=new Browser(),frames=[];let focus=0;
 win.document.querySelector=()=>null;win.document.getElementById=()=>({focus(){focus++;}});win.scrollTo=()=>{};win.requestAnimationFrame=f=>{frames.push(f);return frames.length;};
 const stop=installNavigation(win,()=>{});navigate('/first');navigate('/second');frames[0]();assert.equal(focus,0);frames[1]();assert.equal(focus,1);stop();
});

test('Back restores the opened directory link after wrapped titles change block heights',async t=>{
 const css=globalThis.CSS;
 globalThis.CSS={escape:s=>s};
 const win=new Browser(),frames=[];
 let top=37000,visible=true,focused='';
 const main={scrollTop:0,focus(){focused='main';}};
 const link={
  id:'book-section-s',href:'https://synthetic/books/b/chapters/c/sections/s',
  hasAttribute:()=>false,closest:()=>null,matches:()=>false,getClientRects:()=>[{}],
  getBoundingClientRect:()=>({top:top-win.scrollY}),focus(){focused='link';},
 };
 win.document.closest=selector=>selector==='a[href]'?link:null;
 win.document.querySelector=selector=>selector==='#book-section-s'?(visible?link:null):main;
 win.document.getElementById=()=>main;
 win.requestAnimationFrame=callback=>frames.push(callback);
 win.scrollTo=(_,y)=>{win.scrollY=y;};
 const frame=()=>frames.splice(0).forEach(f=>f());
 const stop=installNavigation(win,()=>{});
 t.after(()=>{stop();globalThis.CSS=css;});
 navigate('/books/b');frame();
 const open=()=>{
  // A touch activation does not always update activeElement.
  const click=Object.assign(new Event('click',{cancelable:true}),{button:0});
  win.document.dispatchEvent(click);frame();
  assert.equal(win.location.pathname,'/books/b/chapters/c/sections/s');
 };
 win.scrollY=36700;
 open();
 top=26000;
 win.history.go(-1);await flush();frame();
 assert.equal(focused,'link');
 assert.equal(link.getBoundingClientRect().top,300);
 // If the section was deleted while reading, use normal pixel restoration.
 open();
 visible=false;
 win.history.go(-1);await flush();frame();
 assert.equal(focused,'main');
 assert.equal(win.scrollY,25700);
});

test('revision POP waits for destination DOM and its exact pending bookmark, without repeating scroll',async()=>{
 const previous=globalThis.MutationObserver;let notify;
 globalThis.MutationObserver=class{constructor(callback){notify=callback;}observe(){}disconnect(){}};
 const win=new Browser(),frames=[],reader='/books/b/chapters/c/sections/s';let rowVisible=true,focused='',scrolls=0;
 const main={dataset:{readerSelector:'',readerPath:reader,readerRevision:'current',readerCurrent:'true'},scrollTop:420,focus(){focused='main';}},panel={dataset:{bookmarksPending:'false'},getClientRects:()=>[{}],matches:()=>false,closest:()=>null};
 const row={id:'section-bookmark-desktop-one',getClientRects:()=>rowVisible?[{}]:[],matches:()=>false,closest:()=>null,focus(){focused='row';}};
 win.document.body={};win.document.querySelector=selector=>selector==='.section-main'?main:selector==='.section-reader-side .section-bookmarks'?panel:selector==='#section-bookmark-desktop-one'&&rowVisible?row:null;win.document.getElementById=()=>main;win.requestAnimationFrame=f=>{frames.push(f);return frames.length;};win.scrollTo=()=>{scrolls++;};
 const css=globalThis.CSS;globalThis.CSS={escape:s=>s};const stop=installNavigation(win,()=>{});
 try{
  navigate(reader);frames.splice(0).forEach(f=>f());main.scrollTop=420;win.document.activeElement=row;
  navigate(reader+'?revision=old',{bookmarkJump:true});frames.splice(0).forEach(f=>f());main.dataset.readerSelector='old';main.dataset.readerRevision='old';main.dataset.readerCurrent='false';win.document.activeElement=null;rowVisible=false;focused='outgoing';
  win.history.go(-1);await flush();frames.splice(0).forEach(f=>f());const before=scrolls;assert.equal(focused,'outgoing');
  panel.dataset.bookmarksPending='true';main.dataset.readerSelector='';main.dataset.readerRevision='current';main.dataset.readerCurrent='true';main.scrollTop=0;notify();assert.equal(main.scrollTop,420);assert.equal(scrolls,before+1);assert.equal(focused,'main');
  rowVisible=true;panel.dataset.bookmarksPending='false';notify();assert.equal(focused,'row');assert.equal(scrolls,before+1);
 }finally{stop();globalThis.CSS=css;globalThis.MutationObserver=previous;}
});

test('teardown invalidates an initial queued restore frame without another navigation',()=>{const win=new Browser(),frames=[];let focus=0;win.requestAnimationFrame=f=>{frames.push(f);return frames.length;};win.document.getElementById=()=>({focus(){focus++;}});win.scrollTo=()=>{};const stop=installNavigation(win,()=>{});navigate('/library?search=1');stop();frames.forEach(f=>f());assert.equal(focus,0);});
