import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {create,act} from 'react-test-renderer';

globalThis.IS_REACT_ACT_ENVIRONMENT=true;
register('./tsx-hooks.mjs',import.meta.url);

const {PlayerProvider,usePlayer}=await import('../src/features/player/PlayerProvider.tsx');
const {PreferencesProvider}=await import('../src/features/reading/PreferencesProvider.tsx');
const {ReadAlong}=await import('../src/features/reading/ReadAlong.tsx');
const {locateFactoryWarning,currentWarningLocate,clearWarningLocate}=await import('../src/features/reading/warning-locate.ts');

const noop=()=>{};
const flush=async()=>{await new Promise(setImmediate);await new Promise(setImmediate);};

class MockBrowser extends EventTarget {
 constructor(initial='https://synthetic/books/b1/chapters/c2/sections/s1'){
  super();
  this.location=new URL(initial);
  this.scrollY=0;
  this.innerHeight=844;
  this.scrollCalls=[];
  this.events=[];
  this.document=new EventTarget();
  this.document.activeElement=null;
  this.document.querySelector=()=>null;
  this.document.getElementById=()=>null;
  this.scrollTo=(x,y)=>{
   if(typeof x==='object'&&x){this.scrollY=x.top??0;this.scrollCalls.push(x);this.events.push({type:'scroll',opts:x});}
   else{this.scrollY=y??0;this.scrollCalls.push({x,y});this.events.push({type:'scroll',opts:{x,y}});}
  };
  this.requestAnimationFrame=()=>0;
 }
}

function setupEnv(){
 const prev={};
 for(const key of ['window','document','localStorage','matchMedia','getComputedStyle','ResizeObserver','MutationObserver','requestAnimationFrame','cancelAnimationFrame','CSS','Highlight','NodeFilter','Range','Element','HTMLElement'])prev[key]=globalThis[key];
 const prevLocation=globalThis.location;
 class MockElement extends EventTarget {}
 class MockHTMLElement extends MockElement {}
 globalThis.Element=MockElement;
 globalThis.HTMLElement=MockHTMLElement;
 const win=new MockBrowser();
 const storage=new Map();
 const ls={getItem:k=>storage.has(k)?storage.get(k):null,setItem:(k,v)=>storage.set(k,String(v)),removeItem:k=>storage.delete(k),clear:()=>storage.clear(),key:i=>[...storage.keys()][i]??null,get length(){return storage.size;}};
 const frames=new Map();
 let nextFrame=1;
 const raf=fn=>{const id=nextFrame++;frames.set(id,fn);return id;};
 const caf=id=>{frames.delete(id);};
 const runFrames=()=>{const pending=[...frames.entries()];frames.clear();for(const [,fn] of pending)fn();};
 const doc=win.document;
 doc.documentElement={scrollHeight:5000,dataset:{siteStyle:'reading-room',theme:'light'},style:{values:new Map(),getPropertyValue(k){return this.values.get(k)??'';},setProperty(k,v){this.values.set(k,v);},removeProperty(k){this.values.delete(k);}}};
 doc.scrollingElement=doc.documentElement;
 doc.body={};
 doc.hidden=false;
 doc.visibilityState='visible';
 doc.fonts=new EventTarget();
 globalThis.window=win;
 globalThis.document=doc;
 Object.defineProperty(globalThis,'location',{configurable:true,enumerable:true,get:()=>win.location,set:v=>{win.location=v;}});
 globalThis.localStorage=ls;
 globalThis.matchMedia=q=>({matches:q.includes('max-width: 767px')?true:false,addEventListener(){},removeEventListener(){}});
 const state={
  overflowY:'visible',
  rangeRects:[],
  paragraphRect:{top:-300,bottom:1500,height:1800,width:400},
 };
 globalThis.getComputedStyle=()=>({overflowY:state.overflowY,bottom:'22px',top:'0px',height:'844px'});
 globalThis.ResizeObserver=class{observe(){}disconnect(){}};
 globalThis.MutationObserver=class{observe(){}disconnect(){}};
 globalThis.requestAnimationFrame=raf;
 globalThis.cancelAnimationFrame=caf;
 win.requestAnimationFrame=raf;
 const highlights=new Map();
 globalThis.CSS={highlights};
 globalThis.Highlight=class{constructor(...ranges){this.ranges=ranges;}};
 globalThis.NodeFilter={SHOW_TEXT:4};
 globalThis.Range=class{
  setStart(node,offset){this.startNode=node;this.startOffset=offset;}
  setEnd(node,offset){this.endNode=node;this.endOffset=offset;}
  toString(){const end=this.startNode===this.endNode?this.endOffset:this.startNode.textContent.length;return this.startNode.textContent.slice(this.startOffset,end);}
  getClientRects(){return state.rangeRects;}
  getBoundingClientRect(){return state.rangeRects[0]??{top:0,bottom:0,height:0,width:0};}
 };
 return {
  win,doc,state,highlights,runFrames,
  restore(){
   if(prevLocation===undefined)delete globalThis.location;else globalThis.location=prevLocation;
   for(const [k,v] of Object.entries(prev)){
    if(v===undefined)delete globalThis[k];
    else globalThis[k]=v;
   }
  },
 };
}

async function mountReader(env,{text,enabled,timings}){
 const rend={
  id:'rend-1',revision_id:'rev-1',revision_number:1,is_current_revision:true,
  provider_label:'测试',model_display_name:'Qwen3-TTS',voice_display_name:'我的声音',
  options:{speed:1},duration_ms:30000,byte_size:1000,created_at_ms:1,
  file_url:'/api/v1/audio/rend-1/file',
 };
 const audioData={section_id:'s1',current_revision_id:'rev-1',selected_rendition_id:null,effective_rendition_id:'rend-1',items:[rend],active_jobs:[]};
 const snapshot={
  directory:{id:'b1',title:'书',author:'作者',version:1,cover_url:null,chapters:[]},
  section:{id:'s1',book_id:'b1',book_title:'书',chapter_id:'c2',chapter_title:'章',title:'节',position:0,version:1,char_count:Array.from(text).length,revision_number:1,audio:{state:'current',rendition_count:1},current_revision:{id:'rev-1',number:1,char_count:Array.from(text).length},prev:null,next:null},
  body:{revision_id:'rev-1',number:1,char_count:Array.from(text).length,text},
 };
 const prefs={theme:'light',font_family:'serif',font_size:18,line_height:1.8,reader_width:'medium',style:'reading-room',reader_background:'theme',reader_text:'theme',playback_rate:1};
 const timingsHeaders=new Headers({
  'x-rendition-id':'rend-1','x-section-id':'s1','x-revision-id':'rev-1','x-current-revision-id':'rev-1','x-alignment-status':'done',
 });
 const timingsBody={version:1,granularity:'chunk',chunks:[{range:[0,text.length],start:0,end:30}]};
 const api={
  requestWithMeta:async(path)=>{
   if(path==='/audio/{id}/timings')return timings?await timings({body:timingsBody,headers:timingsHeaders}):{body:timingsBody,headers:timingsHeaders};
   return {body:prefs,etag:'"1"'};
  },
  request:async()=>({items:[]}),
 };
 const audioEl=new EventTarget();
 Object.assign(audioEl,{
  dataset:{rendition:'rend-1'},src:'https://synthetic/api/v1/audio/rend-1/file',currentSrc:'https://synthetic/api/v1/audio/rend-1/file',
  currentTime:5,duration:30,paused:!enabled,ended:false,seeking:false,error:null,playbackRate:1,volume:1,
  pause(){this.paused=true;},play:async()=>{audioEl.paused=false;},load(){},
  getAttribute(name){return name==='src'?this.src:null;},removeAttribute(){},
 });
 const pNode={
  dataset:{start:'0'},isConnected:true,_attrs:new Map(),
  setAttribute(k,v){this._attrs.set(k,v);},removeAttribute(k){this._attrs.delete(k);},getAttribute(k){return this._attrs.get(k)??null;},
  getBoundingClientRect:()=>env.state.paragraphRect,
  focus(opts){env.win.events.push({type:'focus',opts});},
 };
 const holder={textContent:text,_textNode:{textContent:text,isConnected:true}};
 env.doc.createTreeWalker=()=>{let done=false;return{nextNode(){if(done)return null;done=true;return holder._textNode;}};};
 const mainEl={
  scrollTop:500,scrollHeight:4000,clientHeight:600,dataset:{},
  getBoundingClientRect:()=>({top:0,bottom:600,height:600}),
  scrollTo(opts){this.scrollTop=Math.max(0,Math.min(opts.top,this.scrollHeight-this.clientHeight));env.win.events.push({type:'main-scroll',opts});},
  addEventListener(){},removeEventListener(){},
 };
 const headerEl={getBoundingClientRect:()=>({top:0,bottom:56,height:56})};
 const dockEl={getBoundingClientRect:()=>({top:700,bottom:760,height:60})};
 const rootDiv={
  closest:sel=>sel==='.section-main'?mainEl:null,
  querySelectorAll:sel=>sel==='.reading-paragraph-text'?[holder]:sel==='p[data-start]'?[pNode]:[],
  focus(){},
 };
 env.doc.querySelector=sel=>{
  if(sel==='audio:not([data-preview-audio])')return audioEl;
  if(sel==='.section-main')return mainEl;
  if(sel==='dialog[open]')return null;
  if(sel==='.p0-player')return dockEl;
  if(sel.includes('.p0-header'))return headerEl;
  if(sel==='.reader-controls')return null;
  return null;
 };
 env.doc.getElementById=()=>mainEl;
 let player;
 function Harness(){
  player=usePlayer();
  return React.createElement(ReadAlong,{api,snapshot,enabled,audio:audioData,activeParagraph:0,setActiveParagraph:noop,suspended:false});
 }
 let tree;
 await act(async()=>{
  tree=create(
   React.createElement(PreferencesProvider,{api,actor:'u1'},React.createElement(PlayerProvider,{api},React.createElement(Harness))),
   {createNodeMock(el){
    if(el.type==='audio')return audioEl;
    if(el.type==='div'&&el.props.role==='group')return rootDiv;
    return {getBoundingClientRect:()=>({height:64,top:536,bottom:600}),getClientRects:()=>[{width:10,height:10}],parentElement:null,contains:()=>false,closest:()=>null,matches:()=>false,querySelector:()=>null,querySelectorAll:()=>[],scrollIntoView(){},focus(){}};
   }},
  );
 });
 await flush();
 await act(async()=>{
  player.state={...player.state,phase:enabled?'playing':'paused',book:snapshot.directory,queue:[{id:'s1',title:'节',chapterId:'c2'}],index:0,rendition:rend,versions:[rend],position:5,duration:30};
  for(const l of player.listeners)l();
 });
 await flush();
 return {tree,player,audioEl,mainEl,pNode};
}

function locate(env,startChar,endChar){
 return act(async()=>{
  locateFactoryWarning({bookId:'b1',chapterId:'c2',sectionId:'s1',renditionId:'rend-1',revisionId:'rev-1',isCurrentRevision:true,startChar,endChar,startMs:0,endMs:0},null);
 });
}

test('Factory warning locate scrolls the first visible text line on narrow long paragraphs and falls back to the paragraph',async t=>{
 const env=setupEnv();
 const text='长'.repeat(600);
 let mounted;
 try{
  mounted=await mountReader(env,{text,enabled:false,timings:null});
  const win=env.win;
  win.events.length=0;
  win.scrollCalls.length=0;
  // Mobile document scroll: the paragraph starts above the viewport and is
  // taller than several screens; the warning's first line sits far below it.
  env.state.overflowY='visible';
  env.state.paragraphRect={top:-300,bottom:1500,height:1800,width:400};
  env.state.rangeRects=[{top:1260,bottom:1290,height:30,width:120}];
  win.scrollY=1000;
  await locate(env,520,523);
  await flush();
  await act(async()=>{env.runFrames();});
  assert.equal(currentWarningLocate(),null,'the warning request is consumed after locating');
  assert.equal(env.highlights.get('taleshelf-warning')?.ranges[0].toString(),'长长长');
  assert.equal(win.scrollCalls.length,1);
  // Visible viewport is 56..688 (header offset and player dock clearance).
  // Line 1260 is centered in that 632px area from scrollY=1000 -> 1903.
  assert.deepEqual(win.scrollCalls[0],{top:1903,behavior:'smooth'});
  assert.notEqual(win.scrollCalls[0].top,644,'must not align to the tall paragraph start');
  assert.deepEqual(win.events.map(e=>e.type),['focus','scroll'],'focus happens before the explicit warning scroll');
  assert.deepEqual(win.events[0].opts,{preventScroll:true});
  assert.equal(mounted.pNode.getAttribute('data-warning-highlight'),'true');

  // Desktop element scroll with no text line boxes falls back to the owning
  // paragraph rect and scrolls the reader container itself.
  env.state.overflowY='auto';
  env.state.rangeRects=[];
  env.state.paragraphRect={top:1000,bottom:1600,height:600,width:400};
  win.events.length=0;
  win.scrollCalls.length=0;
  await locate(env,0,3);
  await flush();
  await act(async()=>{env.runFrames();});
  assert.equal(currentWarningLocate(),null);
  assert.equal(win.scrollCalls.length,0,'desktop scrolling must not write the window');
  assert.deepEqual(win.events.map(e=>e.type),['focus','main-scroll']);
  // Main viewport is 0..600, paragraph top 1000 from scrollTop 500 -> 1500.
  assert.deepEqual(win.events[1].opts,{top:1500,behavior:'smooth'});
  assert.equal(mounted.mainEl.scrollTop,1500);
 }finally{
  await act(async()=>mounted?.tree.unmount());
  clearWarningLocate();
  env.restore();
 }
});

test('Factory warning locate keeps its position when read-along timings resolve afterwards',async t=>{
 const env=setupEnv();
 const text='长'.repeat(600);
 let timingsResolve;
 let mounted;
 try{
  mounted=await mountReader(env,{text,enabled:true,timings:()=>new Promise(resolve=>{timingsResolve=resolve;})});
  const win=env.win;
  const {player}=mounted;
  win.events.length=0;
  win.scrollCalls.length=0;
  env.state.overflowY='visible';
  env.state.paragraphRect={top:-300,bottom:1500,height:1800,width:400};
  env.state.rangeRects=[{top:1260,bottom:1290,height:30,width:120}];
  win.scrollY=1000;
  await locate(env,520,523);
  await flush();
  await act(async()=>{env.runFrames();});
  assert.equal(win.scrollCalls.length,1);
  assert.equal(win.scrollCalls[0].top,1903);
  const warningTop=win.scrollCalls[0].top;
  // Timings arrive after the warning was located: read-along becomes active
  // and would normally follow the cue. The explicit warning position wins.
  await act(async()=>{
   timingsResolve({body:{version:1,granularity:'chunk',chunks:[{range:[0,text.length],start:0,end:30}]},headers:new Headers({
    'x-rendition-id':'rend-1','x-section-id':'s1','x-revision-id':'rev-1','x-current-revision-id':'rev-1','x-alignment-status':'done',
   })});
  });
  await flush();
  await act(async()=>{env.runFrames();});
  await flush();
  await act(async()=>{env.runFrames();});
  assert.equal(player.snapshot().phase,'playing');
  assert.equal(win.scrollCalls.length,1,'resolving read-along state must not scroll away from the warning');
  assert.equal(win.scrollY,warningTop);
 }finally{
  await act(async()=>mounted?.tree.unmount());
  clearWarningLocate();
  env.restore();
 }
});
