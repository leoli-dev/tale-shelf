import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {create,act} from 'react-test-renderer';
register('./tsx-hooks.mjs',import.meta.url);
const {useQueueHistory}=await import('../src/features/queue/useQueueHistory.ts');
const {historyGroups}=await import('../src/features/queue/data.ts');
const {QueueHistoryPager}=await import('../src/pages/queue/QueueHistory.tsx');
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
const rows=(prefix,n)=>Array.from({length:n},(_,i)=>({id:prefix+i,status:'completed',finished_at_ms:Date.now()-100000,book_id:'b',chapter_id:'c'}));
const page=(items,version='1:0',next_cursor=null)=>({items,history_version:version,next_cursor,server_now_ms:Date.now()});
const facets=version=>({history_version:version,books:[],counts:{active:0,completed:40,failed:0}});
function setup(list=null){
 const requests=[],published=[];
 const api={request:(path,options)=>new Promise((resolve,reject)=>requests.push({path,options,resolve,reject}))};
 let latest,tree;
 function Harness({tab='done',book='b',facet=null}){
  latest=useQueueHistory({api,actor:'owner',tab,book,chapter:'',facet,beginFacetRead:()=>({serial:0,key:'scope'}),admitFacet:data=>published.push(data)});
  return list && React.createElement(QueueHistoryPager,{history:latest,key:latest.scope});
 }
 return {
  requests,published,api,Harness,get latest(){return latest;},get tree(){return tree;},
  async mount(props={}){await act(async()=>{tree=create(React.createElement(Harness,props),{createNodeMock:()=>list});});},
  async update(props){await act(async()=>tree.update(React.createElement(Harness,props)));},
  async resolve(request,data){await act(async()=>request.resolve(data));},
  async unmount(){await act(async()=>tree.unmount());},
 };
}

async function pager(t){
 const original=globalThis.IntersectionObserver,observed=new Set();
 globalThis.IntersectionObserver=class {
  constructor(callback,options){this.options=options;this.notify=isIntersecting=>callback([{isIntersecting}]);}
  observe(node){assert.ok(node);observed.add(this);}
  disconnect(){observed.delete(this);}
 };
 t.after(()=>{if(original)globalThis.IntersectionObserver=original;else delete globalThis.IntersectionObserver;});
 const focused=[],scrolled=[],ownerDocument=new EventTarget();
 const displayed=()=>historyGroups(f.latest.items).flatMap(group=>group.chapters.flat()).map(job=>job.id);
 const f=setup({ownerDocument,querySelectorAll(selector){
  assert.equal(selector,'[data-job-id]');
  return displayed().map(jobId=>({
   dataset:{jobId},
   querySelector(selector){
    assert.equal(selector,'.queue-section-link');
    return {focus:options=>focused.push([jobId,options])};
   },
   scrollIntoView:options=>scrolled.push([jobId,options.block]),
  }));
 }});
 await f.mount();
 t.after(()=>f.unmount());
 async function publish(items,cursor,version='1:0'){
  await f.resolve(f.requests.at(-1),page(items,version,cursor));
  await f.resolve(f.requests.at(-1),facets(version));
 }
 const more=()=>act(async()=>{assert.equal(observed.size,1);[...observed][0].notify(true);});
 return {f,focused,scrolled,ownerDocument,displayed,publish,more,observed};
}

const sections=(last,n)=>rows('job',n).map((job,i)=>({...job,id:'job-'+(last-i),section_position:last-i-1}));

test('approaching the footer requests one page and appends without reordering, scrolling or moving focus',async t=>{
 const {f,focused,scrolled,displayed,publish,more,observed}=await pager(t);
 assert.equal(observed.size,0);
 await publish(sections(365,20),'next');
 const first=displayed();
 assert.equal(f.tree.root.findAllByType('button').length,0);
 const [observer]=observed;
 assert.equal(observer.options.rootMargin,'0px 0px 400px 0px');
 const before=f.requests.length;
 await act(async()=>observer.notify(false));
 assert.equal(f.requests.length,before);
 await act(async()=>{observer.notify(true);observer.notify(true);});
 assert.equal(observed.size,0);
 assert.equal(f.requests.length,before+1);
 assert.equal(f.requests.at(-1).options.query.cursor,'next');
 assert.equal(f.requests.at(-1).options.query.limit,'20');
 assert.equal(f.tree.root.findByProps({'aria-busy':true}).props.inert,false);
 assert.equal(f.tree.root.findByProps({role:'status'}).children.join(''),'正在读取更早的任务…');
 assert.deepEqual(displayed(),first);
 await publish(sections(345,20),'last');
 assert.deepEqual(displayed(),[...first,...sections(345,20).map(job=>job.id)]);
 assert.deepEqual(scrolled,[]);
 assert.deepEqual(focused,[]);
 assert.equal(f.tree.root.findByProps({role:'status'}).children.join(''),'已显示 40 条');
 const firstTwo=displayed();
 await more();
 assert.equal(f.requests.at(-1).options.query.cursor,'last');
 await publish(sections(325,3),null);
 assert.deepEqual(displayed(),[...firstTwo,'job-325','job-324','job-323']);
 assert.deepEqual(scrolled,[]);
 assert.deepEqual(focused,[]);
 assert.equal(observed.size,0);
 assert.equal(f.tree.root.findAllByType('button').length,0);
 assert.equal(f.tree.root.findByProps({role:'status'}).children.join(''),'已显示全部 43 条');
});

test('a newer job during paging and passive refreshes respect server order without taking focus',async t=>{
 const {f,scrolled,focused,displayed,publish,more}=await pager(t);
 await publish(sections(365,20),'next');
 await more();
 await f.update({facet:facets('2:0')});
 await publish([...sections(10,1),...sections(365,39)],'later','2:0');
 assert.equal(displayed()[0],'job-10');
 assert.equal(displayed().at(-1),'job-327');
 await f.update({facet:facets('3:0')});
 await publish(sections(400,40),'latest','3:0');
 assert.equal(displayed()[0],'job-400');
 assert.deepEqual(scrolled,[]);
 assert.deepEqual(focused,[]);
});

test('a late footer notification cannot interrupt a refresh or reuse a stale cursor',async t=>{
 const {f,observed,publish}=await pager(t);
 await publish(sections(365,20),'old');
 const [oldObserver]=observed;
 await f.update({facet:facets('2:0')});
 const refresh=f.requests.at(-1);
 assert.equal(observed.size,0);
 await act(async()=>oldObserver.notify(true));
 assert.equal(f.requests.at(-1),refresh);
 assert.equal(refresh.options.signal.aborted,false);
 await act(async()=>refresh.reject(new Error('unavailable')));
 assert.equal(f.latest.stale,true);
 assert.equal(observed.size,0);
 assert.equal(f.tree.root.findByProps({'aria-busy':false}).props.inert,true);
});

test('a failed page offers an inline retry at the requested extent and appends the recovered rows in place',async t=>{
 const {f,scrolled,focused,displayed,publish,more,observed}=await pager(t);
 await publish(sections(365,20),'next');
 const first=displayed();
 await more();
 await act(async()=>f.requests.at(-1).reject(new Error('unavailable')));
 assert.equal(f.latest.items.length,20);
 assert.deepEqual(scrolled,[]);
 assert.equal(observed.size,0);
 const footer=f.tree.root.findByProps({className:'queue-history-more'});
 const retry=footer.findByProps({role:'alert'}).findByType('button');
 assert.equal(retry.children.join(''),'重新读取');
 await act(async()=>{retry.props.onClick();});
 assert.equal(f.requests.at(-1).options.query.limit,'40');
 assert.equal(f.requests.at(-1).options.query.cursor,undefined);
 await publish(sections(365,40),'later');
 assert.equal(observed.size,1);
 assert.equal(f.latest.extending,false);
 assert.deepEqual(displayed().slice(0,20),first);
 assert.equal(displayed().at(-1),'job-326');
 assert.deepEqual(scrolled,[]);
 assert.deepEqual(focused,[]);
});

test('user input, failed reads and changing history scopes leave focus and scroll alone',async t=>{
 const {f,focused,scrolled,ownerDocument,publish,more}=await pager(t);
 await publish(sections(365,20),'next');
 await more();
 ownerDocument.dispatchEvent(new Event('wheel'));
 await publish(sections(345,20),'last');
 await more();
 await act(async()=>f.requests.at(-1).reject(new Error('unavailable')));
 await f.update({facet:facets('2:0')});
 await publish(sections(365,60),'later','2:0');
 await more();
 await f.update({tab:'failed',book:'other',facet:facets('2:0')});
 await publish([{...sections(4,1)[0],status:'failed'}],null,'2:0');
 assert.deepEqual(scrolled,[]);
 assert.deepEqual(focused,[]);
});

test('failed newer rebase fences obsolete actions and cursor until explicit same-extent retry succeeds',async()=>{
 const f=setup();await f.mount();await f.resolve(f.requests[0],page(rows('old',20),'1:0','old-cursor'));await f.resolve(f.requests[1],facets('1:0'));
 await act(async()=>{void f.latest.more();});const held=f.requests.at(-1);
 await f.update({facet:facets('2:0')});await act(async()=>f.requests.at(-1).reject(new Error('synthetic replacement failure')));
 assert.equal(f.latest.loading,false);assert.equal(f.latest.stale,true);assert.match(f.latest.error,/failure/);
 const count=f.requests.length;await f.resolve(held,page(rows('obsolete',20),'1:0','obsolete-cursor'));assert.equal(f.requests.length,count);assert.equal(f.latest.stale,true);
 await act(async()=>{void f.latest.refresh();});assert.equal(f.requests.at(-1).options.query.limit,'40');await f.resolve(f.requests.at(-1),page(rows('fresh',25),'2:0'));await f.resolve(f.requests.at(-1),facets('2:0'));assert.equal(f.latest.stale,false);assert.equal(f.latest.extent,40);assert.equal(f.latest.next_cursor,null);await f.unmount();
});
test('held append is superseded by an authoritative same-extent rebase and cannot publish obsolete rows',async()=>{
 const f=setup();await f.mount();await f.resolve(f.requests[0],page(rows('old',20),'1:0','cursor-20'));await f.resolve(f.requests[1],facets('1:0'));assert.equal(f.latest.items.length,20);
 await act(async()=>{void f.latest.more();});const held=f.requests.at(-1);assert.equal(held.options.query.cursor,'cursor-20');
 await f.update({facet:facets('2:0')});const rebase=f.requests.at(-1);assert.equal(held.options.signal.aborted,true);assert.equal(rebase.options.query.limit,'40');assert.equal(rebase.options.query.cursor,undefined);
 const fresh=[...rows('moved-in',1),...rows('fresh',39)];await f.resolve(rebase,page(fresh,'2:0','cursor-40'));await f.resolve(f.requests.at(-1),facets('2:0'));assert.equal(f.latest.items.length,40);assert.equal(f.latest.items[0].id,'moved-in0');
 const count=f.requests.length;await f.resolve(held,page(rows('obsolete',20),'1:0','old-cursor'));assert.equal(f.requests.length,count);assert.equal(f.latest.next_cursor,'cursor-40');assert.ok(f.latest.items.every(j=>!j.id.startsWith('obsolete')));
 await f.update({facet:{...facets('2:0'),counts:{active:9,completed:40,failed:0}}});assert.equal(f.requests.length,count);assert.equal(f.latest.items.length,40);await f.unmount();
});
test('a moved row is discovered in an empty scope and a subsequent trash revision removes it authoritatively',async()=>{
 const f=setup();await f.mount();await f.resolve(f.requests[0],page([],'1:0'));await f.resolve(f.requests[1],facets('1:0'));assert.equal(f.latest.items.length,0);
 await f.update({facet:facets('2:0')});await f.resolve(f.requests.at(-1),page(rows('moved',1),'2:0'));await f.resolve(f.requests.at(-1),facets('2:0'));assert.equal(f.latest.items[0].id,'moved0');
 await f.update({facet:facets('3:0')});await f.resolve(f.requests.at(-1),page([],'3:0'));await f.resolve(f.requests.at(-1),facets('3:0'));assert.equal(f.latest.items.length,0);assert.equal(f.latest.loading,false);await f.unmount();
});
test('populated scope transitions expose no prior rows, cursor or error and never publish an older actor scope',async()=>{
 const f=setup();await f.mount();await f.resolve(f.requests[0],page(rows('prior',20),'1:0','prior-cursor'));await f.resolve(f.requests[1],facets('1:0'));await act(async()=>{void f.latest.more();});const held=f.requests.at(-1);
 await f.update({tab:'failed',book:'other'});assert.deepEqual(f.latest.items,[]);assert.equal(f.latest.next_cursor,null);assert.equal(f.latest.error,'');const count=f.requests.length;await f.resolve(held,page(rows('late',20),'1:0'));assert.equal(f.requests.length,count);assert.deepEqual(f.latest.items,[]);await f.unmount();
});
