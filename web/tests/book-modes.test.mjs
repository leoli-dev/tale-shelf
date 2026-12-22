import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {create,act} from 'react-test-renderer';
register('./tsx-hooks.mjs',import.meta.url);
const {ChapterRow}=await import('../src/pages/book/ChapterRow.tsx');
const {SectionRow}=await import('../src/pages/book/SectionRow.tsx');
const {useReorder}=await import('../src/features/reorder/useReorder.ts');
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
const section={id:'s',title:'节名',char_count:20,audio:{rendition_count:0,status:'none'}},chapter={id:'c',title:'章名',sections:[section]},reorder={active:null,register(){}};
test('browse rows omit handles; reorder rows have handles and inert reading links; select preserves checkboxes',()=>{
 const render=(Component,extra={})=>renderToStaticMarkup(React.createElement(Component,{section,chapter,index:0,bookId:'b',chapterId:'c',reorder,menu:React.createElement('button',null,'行菜单'),expanded:true,onToggle(){},...extra}));
 for(const Component of [ChapterRow,SectionRow]){
  const browse=render(Component);assert.doesNotMatch(browse,/data-reorder-handle/);assert.match(browse,/行菜单/);
  const sorting=render(Component,{reordering:true});assert.match(sorting,/data-reorder-handle/);assert.doesNotMatch(sorting,/行菜单/);
  const selecting=render(Component,{selection:{checked:false,count:0,toggle(){}}});assert.match(selecting,/checkbox/);assert.doesNotMatch(selecting,/data-reorder-handle/);
 }
 const inert=render(SectionRow,{reordering:true});assert.match(inert,/tabindex="-1"/);assert.doesNotMatch(inert,/href=/);
});
test('disabled reorder refuses pointer and keyboard pickup and cancels an active preview when disabled',async()=>{
 const events=new Map();globalThis.window={addEventListener(k,v){events.set(k,v);},removeEventListener(){}};
 globalThis.location={pathname:'/books/b',search:''};globalThis.document={querySelector(){return null;},elementFromPoint(){return null;},activeElement:null};globalThis.requestAnimationFrame=()=>0;
 let latest,tree,writes=0,captures=0;
 function Harness({disabled}){latest=useReorder({groups:[{id:'c',items:['s','t']}],disabled,onCommit:async()=>{writes++;return true;},label:id=>id});return null;}
 const event={key:'Enter',button:0,clientX:1,clientY:1,currentTarget:{setPointerCapture(){captures++;}},preventDefault(){}};
 await act(async()=>{tree=create(React.createElement(Harness,{disabled:true}));});
 await act(async()=>{latest.key('s',event);latest.pointer('s',event);events.get('pointermove')?.({clientX:40,clientY:40});events.get('pointerup')?.({clientX:40,clientY:40});});
 assert.equal(latest.active,null);assert.equal(writes,0);assert.equal(captures,0);
 await act(async()=>tree.update(React.createElement(Harness,{disabled:false})));
 await act(async()=>latest.key('s',event));assert.equal(latest.active,'s');
 await act(async()=>tree.update(React.createElement(Harness,{disabled:true})));
 assert.equal(latest.active,null);assert.equal(latest.preview,null);assert.equal(writes,0);
 await act(async()=>tree.unmount());
});
test('shared controllers and same-controller contacts retain one pointer until its own release',async()=>{
 const events=new Map(),ownership={current:null};globalThis.window={innerHeight:900,scrollBy(){},addEventListener(k,v){if(!events.has(k))events.set(k,new Set());events.get(k).add(v);},removeEventListener(k,v){events.get(k)?.delete(v);}};
 const target={dataset:{dropGroup:'c',dropId:'t'},querySelector:()=>null,getBoundingClientRect:()=>({top:0,height:60}),closest:()=>target};
 globalThis.location={pathname:'/books/b',search:''};globalThis.document={querySelector:()=>null,elementFromPoint:()=>target,activeElement:null};globalThis.requestAnimationFrame=()=>0;
 let sectionHook,chapterHook,tree,captures=[],writes=[];
 function Harness(){sectionHook=useReorder({ownership,groups:[{id:'c',items:['s','t']}],disabled:false,onCommit:async(id,groups)=>{writes.push({id,groups});return true;},label:id=>id});chapterHook=useReorder({ownership,groups:[{id:'chapters',items:['c','d']}],disabled:false,onCommit:async()=>{writes.push('chapter');return true;},label:id=>id});return null;}
 const pointer=(id,y=0)=>({pointerId:id,button:0,clientX:1,clientY:y,currentTarget:{setPointerCapture(id){captures.push(id);}},preventDefault(){}}),emit=(name,event)=>{for(const fn of events.get(name)??[])fn(event);};
 await act(async()=>{tree=create(React.createElement(Harness));});
 await act(async()=>{sectionHook.pointer('s',pointer(1));sectionHook.pointer('t',pointer(2));chapterHook.pointer('c',pointer(3));emit('pointermove',pointer(2,80));});
 assert.deepEqual(captures,[1]);assert.equal(sectionHook.active,null);assert.equal(chapterHook.active,null);
 await act(async()=>emit('pointermove',pointer(1,80)));assert.equal(sectionHook.active,'s');assert.equal(chapterHook.active,null);const pointerDraft=sectionHook.preview;
 await act(async()=>{for(const key of ['ArrowUp','Home','End','Enter',' '])sectionHook.key('s',{key,preventDefault(){}});});assert.deepEqual(sectionHook.preview,pointerDraft);assert.equal(writes.length,0);
 await act(async()=>{emit('pointerup',pointer(2,80));emit('pointercancel',pointer(3,80));chapterHook.key('c',{key:'Enter',preventDefault(){}});});
 assert.equal(sectionHook.active,'s');assert.equal(chapterHook.active,null);assert.equal(writes.length,0);
 await act(async()=>emit('pointerup',pointer(1,80)));assert.equal(writes.length,1);assert.deepEqual(writes[0],{id:'s',groups:[{id:'c',items:['t','s']}]});assert.equal(ownership.current,null);
 await act(async()=>{sectionHook.pointer('s',pointer(4));emit('pointermove',pointer(4,80));});assert.equal(sectionHook.active,'s');
 await act(async()=>sectionHook.key('s',{key:'Escape',preventDefault(){}}));assert.equal(sectionHook.active,null);assert.equal(ownership.current,null);assert.equal(writes.length,1);
 await act(async()=>tree.unmount());
});
