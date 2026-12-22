import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {create,act} from 'react-test-renderer';
import {renderToStaticMarkup} from 'react-dom/server';
register('./tsx-hooks.mjs',import.meta.url);
const {useSectionBookmarks}=await import('../src/features/reading/useSectionBookmarks.ts');
const {SectionBookmarks,bookmarkHref}=await import('../src/features/reading/SectionBookmarks.tsx');
const {jumpBookmark}=await import('../src/features/reading/offset-mapping.ts');
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
globalThis.location={pathname:'/books/b/chapters/c/sections/s',search:'?custom=keep',hash:'#read'};
globalThis.document={querySelector:()=>null};
const snapshot=(id='s',revision='r')=>({section:{id,book_id:'b',current_revision:{id:revision}},body:{revision_id:revision,text:'第一段\n第二段',char_count:7}});
const mark=(id='one',section='s',offset=0)=>({id,book_id:'b',book_title:'书',chapter_id:'c',chapter_title:'章',section_id:section,section_title:'节',revision_id:'r',revision_number:1,char_offset:offset,excerpt:'第一段',note:'',is_current_revision:true,created_at_ms:1});
const page=(items,next_cursor=null)=>({items,next_cursor});
test('a snapshot-null transition keeps section ownership but dispatches no unidentifiable bookmark read',async()=>{
 const pending=[];const api={request:(path,options)=>new Promise(resolve=>pending.push({path,options,resolve}))};let latest,tree;
 function Harness({value}){latest=useSectionBookmarks(api,value,'s');return null;}
 await act(async()=>{tree=create(React.createElement(Harness,{value:null}));});assert.equal(pending.length,0);
 await act(async()=>tree.update(React.createElement(Harness,{value:snapshot()})));assert.equal(pending.length,1);await act(async()=>pending[0].resolve(page([mark()])));
 await act(async()=>{void latest.create(2);});const write=pending.at(-1);await act(async()=>tree.update(React.createElement(Harness,{value:null})));assert.equal(pending.at(-1),write);assert.equal(latest.busy,true);
 await act(async()=>write.resolve(mark('new')));assert.equal(pending.at(-1),write);assert.equal(latest.editor,null);
 await act(async()=>tree.update(React.createElement(Harness,{value:snapshot('s','r2')})));assert.equal(pending.at(-1).path,'/bookmarks');assert.equal(latest.busy,false);await act(async()=>pending.at(-1).resolve(page([mark('new')])));assert.equal(latest.items[0].id,'new');await act(async()=>tree.unmount());
});
test('section reads paginate, deduplicate, discard late scopes and retry failures',async()=>{
 const pending=[];const api={request:(path,options)=>new Promise((resolve,reject)=>pending.push({path,options,resolve,reject}))};let latest,tree;
 function Harness({value}){latest=useSectionBookmarks(api,value);return null;}
 await act(async()=>{tree=create(React.createElement(Harness,{value:snapshot()}));});
 assert.deepEqual(pending[0].options.query,{section_id:'s',order:'position',limit:'100'});
 await act(async()=>pending[0].resolve(page([mark()],'next')));
 assert.equal(latest.loaded,false);assert.equal(pending[1].options.query.cursor,'next');
 await act(async()=>pending[1].resolve(page([mark(),mark('two','s',4)])));
 assert.deepEqual(latest.items.map(b=>b.id),['one','two']);assert.equal(latest.loaded,true);
 await act(async()=>{void latest.refresh();});const held=pending.at(-1);
 await act(async()=>tree.update(React.createElement(Harness,{value:snapshot('other','r2')})));
 assert.equal(latest.items.length,0);assert.equal(held.options.signal.aborted,true);
 await act(async()=>held.resolve(page([mark('stale')])));assert.equal(latest.items.length,0);
 await act(async()=>pending.at(-1).reject(Error('读取失败')));assert.equal(latest.error,'读取失败');assert.equal(latest.loading,false);
 await act(async()=>{void latest.refresh();});await act(async()=>pending.at(-1).resolve(page([])));assert.equal(latest.error,'');assert.equal(latest.loaded,true);
 await act(async()=>tree.unmount());
});
test('authoritative writes invalidate reads, reject overlap, update notes and remove marks',async()=>{
 const pending=[];const api={request:(path,options)=>new Promise((resolve,reject)=>pending.push({path,options,resolve,reject}))};let latest,tree;
 function Harness({value}){latest=useSectionBookmarks(api,value);return null;}
 await act(async()=>{tree=create(React.createElement(Harness,{value:snapshot()}));});
 const oldRead=pending[0];await act(async()=>{void latest.create(4);void latest.create(0);});assert.equal(pending.length,2);
 assert.equal(JSON.parse(pending[1].options.body).char_offset,4);
 await act(async()=>pending[1].resolve(mark('new','s',4)));
 assert.equal(latest.items[0].id,'new');assert.equal(latest.editor.bookmark.revision_id,'r');
 await act(async()=>oldRead.resolve(page([mark('late')])));assert.deepEqual(latest.items.map(b=>b.id),['new']);
 await act(async()=>latest.setNote('备注😀'));await act(async()=>{void latest.saveNote();});const patch=pending.at(-1);assert.equal(patch.options.method,'PATCH');assert.equal(JSON.parse(patch.options.body).note,'备注😀');
 await act(async()=>patch.resolve({...mark('new','s',4),note:'server note'}));assert.equal(latest.items[0].note,'server note');assert.equal(latest.editor,null);
 await act(async()=>{void latest.remove('new');});await act(async()=>pending.at(-1).resolve(null));assert.deepEqual(latest.items,[]);
 // A create settling after changing body revision cannot open an old note editor.
 await act(async()=>{void latest.create(0);});const late=pending.at(-1);
 await act(async()=>tree.update(React.createElement(Harness,{value:snapshot('s','next-revision')})));
 await act(async()=>late.resolve(mark('late')));assert.equal(latest.editor,null);assert.deepEqual(latest.items,[]);
 await act(async()=>tree.unmount());
});
for(const operation of ['create','note','delete'])for(const staleLast of [false,true])test(`${operation} across revision reconciles section and excludes duplicates, stale GET last=${staleLast}`,async()=>{
 const pending=[];const api={request:(path,options)=>new Promise((resolve,reject)=>pending.push({path,options,resolve,reject}))};let latest,tree;
 function Harness({value}){latest=useSectionBookmarks(api,value,'s');return null;}
 await act(async()=>{tree=create(React.createElement(Harness,{value:snapshot()}));});
 await act(async()=>pending.at(-1).resolve(page([mark()])));
 await act(async()=>{if(operation==='note'){latest.edit(mark());}});
 await act(async()=>{if(operation==='create')void latest.create(4);else if(operation==='note'){latest.setNote('new');}else void latest.remove('one');});
 if(operation==='note')await act(async()=>{void latest.saveNote();});
 const write=pending.at(-1);
 // SectionPage briefly has no snapshot while reading the other revision.
 await act(async()=>tree.update(React.createElement(Harness,{value:null})));
 await act(async()=>tree.update(React.createElement(Harness,{value:snapshot('s','r2')})));
 const stale=pending.at(-1);assert.equal(latest.busy,true);
 const count=pending.length;await act(async()=>{void latest.create(0);void latest.remove('one');});assert.equal(pending.length,count);
 if(!staleLast)await act(async()=>stale.resolve(page([mark()])));
 const result=operation==='create'?mark('new','s',4):operation==='note'?{...mark(),note:'new'}:null;
 await act(async()=>write.resolve(result));
 const reconcile=pending.at(-1);assert.notEqual(reconcile,stale);assert.equal(stale.options.signal.aborted,true);assert.equal(latest.busy,false);assert.equal(latest.editor,null);
 const authoritative=operation==='create'?[mark(),result]:operation==='note'?[result]:[];
 await act(async()=>reconcile.resolve(page(authoritative)));
 if(staleLast)await act(async()=>stale.resolve(page([mark()])));
 assert.deepEqual(latest.items,authoritative);
 await act(async()=>tree.unmount());
});
for(const operation of ['create','note','delete'])for(const staleLast of [false,true])test(`${operation} settles into a remounted API/section owner, stale GET last=${staleLast}`,async()=>{
 const pending=[];const api={request:(path,options)=>new Promise(resolve=>pending.push({path,options,resolve}))};let latest,tree;
 function Harness({value}){latest=useSectionBookmarks(api,value);return null;}
 const mount=async value=>act(async()=>{tree=create(React.createElement(Harness,{value}));});
 await mount(snapshot());await act(async()=>pending.at(-1).resolve(page([mark()])));
 if(operation==='note'){await act(async()=>latest.edit(mark()));await act(async()=>latest.setNote('remounted'));}
 await act(async()=>{if(operation==='create')void latest.create(4);else if(operation==='note')void latest.saveNote();else void latest.remove('one');});const write=pending.at(-1);
 await act(async()=>tree.unmount());await mount(snapshot('other'));await act(async()=>pending.at(-1).resolve(page([])));assert.equal(latest.busy,false);assert.deepEqual(latest.items,[]);
 await act(async()=>tree.unmount());await mount(snapshot());const stale=pending.at(-1);assert.equal(latest.busy,true);
 const count=pending.length;await act(async()=>{void latest.create(0);void latest.remove('one');});assert.equal(pending.length,count);
 if(!staleLast)await act(async()=>stale.resolve(page([mark()])));
 const result=operation==='create'?mark('new','s',4):operation==='note'?{...mark(),note:'remounted'}:null;
 await act(async()=>write.resolve(result));const fresh=pending.at(-1);assert.notEqual(fresh,stale);assert.equal(stale.options.signal.aborted,true);
 const expected=operation==='create'?[mark(),result]:operation==='note'?[result]:[];await act(async()=>fresh.resolve(page(expected)));
 if(staleLast)await act(async()=>stale.resolve(page([mark()])));
 assert.deepEqual(latest.items,expected);assert.equal(latest.editor,null);assert.equal(latest.busy,false);await act(async()=>tree.unmount());
});
for(const isolation of ['section','api'])test(`outgoing mutation cannot reconcile another ${isolation}`,async()=>{
 const pending=[];const makeApi=()=>({request:(path,options)=>new Promise(resolve=>pending.push({path,options,resolve}))});const api=makeApi(),otherApi=makeApi();let latest,tree;
 function Harness({value,client}){latest=useSectionBookmarks(client,value);return null;}
 await act(async()=>{tree=create(React.createElement(Harness,{client:api,value:snapshot()}));});await act(async()=>pending.at(-1).resolve(page([mark()])));
 await act(async()=>{void latest.remove('one');});const write=pending.at(-1);
 await act(async()=>tree.update(React.createElement(Harness,{client:isolation==='api'?otherApi:api,value:snapshot(isolation==='section'?'other':'s','r2')})));
 const count=pending.length;await act(async()=>pending.at(-1).resolve(page([])));await act(async()=>write.resolve(null));assert.equal(pending.length,count);assert.equal(latest.busy,false);assert.deepEqual(latest.items,[]);
 await act(async()=>tree.unmount());
});
test('list includes empty, note, revision, contextual actions and global navigation',()=>{
 const base={loaded:true,items:[],error:'',loading:false,busy:false,create(){},edit(){},remove(){}};
 const render=bookmarks=>renderToStaticMarkup(React.createElement(SectionBookmarks,{bookmarks,snapshot:snapshot()}));
 assert.match(render(base),/这一节还没有书签/);
 const html=render({...base,items:[mark(),{...mark('old'),is_current_revision:false,note:'伏笔'}]});
 assert.match(html,/建在第 1 版正文/);assert.match(html,/备注：伏笔/);assert.match(html,/编辑备注/);assert.match(html,/删除书签/);assert.match(html,/href="\/bookmarks"/);assert.match(html,/revision=r&amp;offset=0&amp;bookmark=1/);
 assert.equal(bookmarkHref(mark(),snapshot()),'/books/b/chapters/c/sections/s?custom=keep&offset=0#read');
});
test('mutation failures retain feedback and notes while reconciliation reads and explicit retries settle',async()=>{
 const pending=[];const api={request:(path,options)=>new Promise((resolve,reject)=>pending.push({path,options,resolve,reject}))};let latest,tree;
 function Harness(){latest=useSectionBookmarks(api,snapshot());return null;}
 await act(async()=>{tree=create(React.createElement(Harness));});await act(async()=>pending.at(-1).resolve(page([mark()])));
 await act(async()=>latest.edit(mark()));await act(async()=>latest.setNote('未保存备注'));
 await act(async()=>{void latest.saveNote();});await act(async()=>pending.at(-1).reject(Error('保存未确认，请重新读取')));
 assert.equal(latest.error,'保存未确认，请重新读取');assert.equal(latest.editor.value,'未保存备注');
 await act(async()=>pending.at(-1).resolve(page([mark()])));assert.equal(latest.error,'保存未确认，请重新读取');assert.equal(latest.items[0].note,'');
 await act(async()=>{void latest.saveNote();});await act(async()=>pending.at(-1).resolve({...mark(),note:'未保存备注'}));assert.equal(latest.editor,null);assert.equal(latest.items[0].note,'未保存备注');
 await act(async()=>tree.unmount());
});
test('jump uses containing data-start paragraph, focuses it and respects reduced motion',()=>{
 let focused=false,scroll;const classes=new Set();const p={dataset:{start:'4'},tabIndex:-1,focus:()=>focused=true,scrollIntoView:value=>scroll=value,classList:{add:(...v)=>v.forEach(x=>classes.add(x)),remove:(...v)=>v.forEach(x=>classes.delete(x))}};
 const root={querySelectorAll:()=>[{dataset:{start:'0'}},p]};globalThis.matchMedia=()=>({matches:true});
 assert.equal(jumpBookmark(root,6),p);assert.equal(focused,true);assert.deepEqual(scroll,{block:'start',behavior:'instant'});assert.equal(classes.has('bookmark-flash'),true);
});
