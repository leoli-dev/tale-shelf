import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import ts from 'typescript';
import React from 'react';
import {create,act} from 'react-test-renderer';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
// Exercise the real TSX component without a browser or changing application exports.
const source=(await readFile(new URL('../src/ui/Scrubber.tsx',import.meta.url),'utf8')).replace("import './controls.css';",'');
const compiled=ts.transpileModule(source,{compilerOptions:{jsx:ts.JsxEmit.ReactJSX,module:ts.ModuleKind.ESNext}}).outputText.replaceAll('"react/jsx-runtime"',JSON.stringify(import.meta.resolve('react/jsx-runtime'))).replaceAll("'react'",JSON.stringify(import.meta.resolve('react')));
const {Scrubber,TimelineScrubber}=await import('data:text/javascript;base64,'+Buffer.from(compiled).toString('base64'));

test('shared settings Scrubber preserves native range and continuous accessible change behavior',async()=>{
 const changes=[];let tree;
 try{
  await act(()=>{tree=create(React.createElement(Scrubber,{label:'正文字号（像素）',value:18,min:14,max:32,step:1,valueText:'18 px',onChange:n=>changes.push(n)}));});
  const input=tree.root.findByType('input');assert.equal(input.props.type,'range');assert.equal(input.props['aria-valuetext'],'18 px');assert.equal(input.props.min,14);assert.equal(input.props.max,32);
  input.props.onChange({currentTarget:{valueAsNumber:19}});input.props.onChange({currentTarget:{valueAsNumber:20}});assert.deepEqual(changes,[19,20]);
  await act(()=>tree.update(React.createElement(Scrubber,{label:'正文行高',value:1.6,min:1.4,max:2.4,step:0.1,onChange:n=>changes.push(n)})));
  assert.equal(tree.root.findByType('input').props.step,0.1);
 }finally{await act(()=>tree?.unmount());}
});

test('player timeline retains preview through timeupdate, commits once, cancels held gestures and ignores late releases',async()=>{
 globalThis.window=new EventTarget();let resize;
 globalThis.ResizeObserver=class{constructor(fn){resize=fn;}observe(){}disconnect(){}};
 let rect={left:0,top:0,width:200,height:44},captured=null;const changes=[],dragging=[];
 const node={getBoundingClientRect:()=>({...rect}),focus(){},setPointerCapture:id=>{captured=id;},hasPointerCapture:id=>captured===id,releasePointerCapture:()=>{captured=null;}};
 const base={label:'播放进度',value:20,max:100,valueText:'0:20 / 1:40',format:String,onChange:(...args)=>changes.push(args),onDragging:n=>dragging.push(n)};
 let tree;const slider=()=>tree.root.findByProps({role:'slider'});
 const event=(x=120,id=1)=>({button:0,pointerId:id,clientX:x,currentTarget:node,preventDefault(){}});
 try{
  await act(()=>{tree=create(React.createElement(TimelineScrubber,base),{createNodeMock:()=>node});});
  await act(()=>slider().props.onPointerDown(event()));assert.equal(slider().props['aria-valuenow'],60);assert.match(slider().props['aria-valuetext'],/预览 60/);
  await act(()=>tree.update(React.createElement(TimelineScrubber,{...base,value:27})));assert.equal(slider().props['aria-valuenow'],60);assert.deepEqual(changes,[]);
  await act(()=>slider().props.onPointerUp(event(150)));await act(()=>slider().props.onPointerUp(event(150)));assert.deepEqual(changes,[[75,false]]);
  for(const name of ['onPointerCancel','onLostPointerCapture']){
   await act(()=>slider().props.onPointerDown(event()));await act(()=>slider().props[name](event(120,99)));assert.equal(slider().props['aria-valuenow'],60);assert.equal(captured,1);assert.equal(dragging.at(-1),true);await act(()=>slider().props[name](event()));assert.equal(captured,null);
  }
  for(const cancel of [()=>slider().props.onPointerCancel(event()),()=>slider().props.onLostPointerCapture(event()),()=>{const e=new Event('keydown');e.key='Escape';window.dispatchEvent(e);},()=>resize()]){
   await act(()=>slider().props.onPointerDown(event()));await act(cancel);await act(()=>slider().props.onPointerUp(event()));assert.equal(changes.length,1);assert.equal(captured,null);
  }
  await act(()=>slider().props.onPointerDown(event()));rect.top=40;await act(()=>slider().props.onPointerUp(event()));assert.equal(changes.length,1);
  await act(()=>slider().props.onPointerDown(event()));await act(()=>tree.update(React.createElement(TimelineScrubber,{...base,key:'new-rendition'})));await act(()=>slider().props.onPointerUp(event()));assert.equal(changes.length,1);
  await act(()=>slider().props.onPointerDown(event(80)));await act(()=>slider().props.onPointerUp(event(80)));assert.deepEqual(changes.at(-1),[40,false]);
  slider().props.onKeyDown({key:'ArrowRight',preventDefault(){}});assert.deepEqual(changes.at(-1),[25,true]);slider().props.onKeyDown({key:'End',preventDefault(){}});assert.deepEqual(changes.at(-1),[100,true]);assert.equal(dragging.at(-1),false);
 }finally{await act(()=>tree?.unmount());delete globalThis.ResizeObserver;}
});
