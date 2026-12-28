import React from 'react';
import {create,act} from 'react-test-renderer';
import {usePreparedSection} from '../src/features/player/usePreparedSection.ts';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {PlayerEngine} from '../src/features/player/player-engine.ts';
import {ApiError} from '../src/api/client.ts';
import {sectionPlayLabel,bookResumeLabel} from '../src/features/player/entry-copy.ts';
import {progressItems,listeningView} from '../src/features/player/playback-data.ts';

const book={id:'book',title:'合成书',author:'',version:1,cover_url:null,chapters:[{id:'chapter',title:'测试章',version:1,sections:['first','last'].map(id=>({id,title:id,version:1,char_count:2}))}]};
const rendition=id=>({id,revision_id:'r',revision_number:1,is_current_revision:true,provider_label:'合成来源',model_display_name:'合成模型',voice_display_name:'合成声音',options:{},duration_ms:60000,byte_size:100,created_at_ms:1,file_url:'/api/v1/audio/'+id+'/file'});
const view=(id,missing)=>({section_id:id,current_revision_id:'r',selected_rendition_id:null,effective_rendition_id:missing?null:id,items:missing?[]:id==='first'?[rendition('first'),rendition('alternate')]:[rendition(id)],active_jobs:[]});

test('FE-19 discrete Media Session updates, fast seek, platform actions and callback fences',async()=>{
 const descriptors=[['mediaSession',navigator],['userAgent',navigator],['platform',navigator],['maxTouchPoints',navigator],['MediaMetadata',globalThis]].map(([key,target])=>({key,target,value:Object.getOwnPropertyDescriptor(target,key)}));
 const handlers=new Map(),positions=[],writes=[];
 Object.defineProperty(navigator,'mediaSession',{configurable:true,value:{setActionHandler:(name,fn)=>handlers.set(name,fn),setPositionState:value=>{if(value)positions.push(value);}}});
 Object.defineProperty(globalThis,'MediaMetadata',{configurable:true,value:class{constructor(value){Object.assign(this,value);}}});
 Object.defineProperty(navigator,'userAgent',{configurable:true,value:'iPhone'});
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  await e.prepare('book','first');assert.equal(positions.length,0);assert.ok(!handlers.get('seekto'));
  await e.play();const baseline=positions.length;
  a.currentTime=12;for(let i=0;i<20;i++)a.dispatchEvent(new Event('timeupdate'));
  assert.equal(positions.length,baseline);assert.equal(e.state.position,12);
  assert.equal(handlers.get('previoustrack'),null);assert.equal(handlers.get('nexttrack'),null);
  const before=writes.length;e.seek(25);a.dispatchEvent(new Event('seeked'));a.dispatchEvent(new Event('seeked'));assert.equal(writes.length,before+1);assert.equal(positions.at(-1).position,25);
  let fast;a.fastSeek=n=>{fast=n;};const fastBefore=writes.length;handlers.get('seekto')({seekTime:31,fastSeek:true});assert.equal(fast,31);assert.equal(a.currentTime,25);assert.equal(writes.length,fastBefore);assert.equal(positions.at(-1).position,31);a.dispatchEvent(new Event('timeupdate'));e.report('pause');assert.equal(writes.length,fastBefore);a.currentTime=30.9;a.dispatchEvent(new Event('seeked'));a.dispatchEvent(new Event('seeked'));assert.equal(writes.length,fastBefore+1);assert.equal(writes.at(-1).position_ms,30900);
  delete a.fastSeek;handlers.get('seekto')({seekTime:32,fastSeek:true});assert.equal(a.currentTime,32);
  handlers.get('seekbackward')({});assert.equal(a.currentTime,17);handlers.get('seekforward')({});assert.equal(a.currentTime,32);
  e.pause();assert.equal(positions.at(-1).position,32);e.setRate(1.5);assert.equal(positions.at(-1).playbackRate,1.5);
  const stale=handlers.get('seekto');Object.defineProperty(navigator,'userAgent',{configurable:true,value:'desktop'});
  await e.load(1);assert.equal(typeof handlers.get('previoustrack'),'function');assert.equal(typeof handlers.get('nexttrack'),'function');
  const count=writes.length;stale({seekTime:44});assert.equal(a.currentTime,0);assert.equal(writes.length,count);
  e.forgetBook('book');a.currentTime=45;for(const event of ['seeked','ratechange','timeupdate'])a.dispatchEvent(new Event(event));assert.equal(e.state.position,0);assert.equal(writes.length,count);
 }finally{e.dispose();for(const {key,target,value} of descriptors){if(value)Object.defineProperty(target,key,value);else delete target[key];}}
});

test('FE-19 keyboard repeat coalesces progress, pointer preview suppresses ticks, and source switches fence timers',async()=>{
 const writes=[],{engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  await e.start('book','first');e.pause();const before=writes.length;
  for(const target of [5,10,15]){e.seek(target,{keyboard:true});a.dispatchEvent(new Event('seeked'));a.dispatchEvent(new Event('timeupdate'));}
  assert.equal(a.currentTime,15);assert.equal(writes.length,before);await new Promise(r=>setTimeout(r,350));assert.equal(writes.length,before+1);assert.equal(writes.at(-1).position_ms,15000);
  e.setTimelineDragging(true);a.currentTime=18;a.dispatchEvent(new Event('timeupdate'));assert.equal(writes.length,before+1);e.setTimelineDragging(false);e.seek(30);a.dispatchEvent(new Event('seeked'));assert.equal(writes.length,before+2);
  e.seek(35,{keyboard:true});await e.load(1);const switched=writes.length;await new Promise(r=>setTimeout(r,350));assert.equal(writes.length,switched);
 }finally{e.dispose();}
});
class SyntheticAudio extends EventTarget {
 src=''; dataset={}; currentTime=0; duration=60; paused=true; playbackRate=1; volume=1;
 get ended(){return this.currentTime>=this.duration;}
 load(){if(this.src)this.dispatchEvent(new Event('loadedmetadata'));}
 removeAttribute(){this.src='';}
 getAttribute(){return this.src;}
 async play(){this.paused=false;this.dispatchEvent(new Event('play'));}
 pause(){if(!this.paused){this.paused=true;this.dispatchEvent(new Event('pause'));}}
}
test('FE-19 terminal keyboard seek persists one completed checkpoint across native pause and ended',async()=>{
 const writes=[],{engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  await e.start('book','last');const before=writes.length;
  e.seek(a.duration,{keyboard:true});a.dispatchEvent(new Event('seeking'));a.dispatchEvent(new Event('seeked'));a.pause();a.dispatchEvent(new Event('ended'));
  await new Promise(r=>setTimeout(r,350));
  assert.equal(e.state.phase,'ended');assert.equal(writes.length,before+1);assert.equal(writes.at(-1).position_ms,60000);assert.equal(writes.at(-1).completed,true);
  await e.play();assert.equal(a.currentTime,0);assert.equal(writes.at(-1).completed,false);
 }finally{e.dispose();}
});
test('FE-19 missing fast-seek settlement recovers the native clock and failure/source transitions fence recovery',async(t)=>{
 const positions=[],descriptor=Object.getOwnPropertyDescriptor(navigator,'mediaSession');
 Object.defineProperty(navigator,'mediaSession',{configurable:true,value:{setActionHandler(){},setPositionState:v=>{if(v)positions.push(v);}}});
 t.mock.timers.enable({apis:['setTimeout']});
 const writes=[],{engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  await e.start('book','first','first');a.fastSeek=()=>{};const before=writes.length;
  e.seek(45,{fast:true});a.currentTime=12;a.dispatchEvent(new Event('timeupdate'));assert.equal(e.state.position,45);assert.equal(writes.length,before);
  t.mock.timers.tick(1500);assert.equal(e.state.position,12);assert.equal(writes.length,before+1);assert.equal(writes.at(-1).position_ms,12000);
  a.currentTime=13;e.pause();assert.equal(writes.at(-1).position_ms,13000);
  for(const event of ['error','abort','emptied']){
   e.seek(46,{fast:true});a.dispatchEvent(new Event(event));assert.equal(positions.at(-1).position,a.currentTime,event+' restores Media Session clock');const count=writes.length;t.mock.timers.tick(1500);assert.equal(writes.length,count,event+' clears recovery');
   a.currentTime=14;e.report('pause');assert.equal(writes.at(-1).position_ms,14000,event+' releases reporting');
  }
  e.seek(47,{fast:true});await e.load(1);const count=writes.length;t.mock.timers.tick(1500);assert.equal(writes.length,count);assert.equal(e.state.position,0);
  e.seek(48,{fast:true});e.forgetBook('book');t.mock.timers.tick(1500);assert.equal(e.state.phase,'idle');assert.equal(writes.length,count);
 }finally{e.dispose();t.mock.timers.reset();if(descriptor)Object.defineProperty(navigator,'mediaSession',descriptor);else delete navigator.mediaSession;}
});
test('FE-19 fast seek still seeking at timeout defers its explicit checkpoint until late native settlement',async(t)=>{
 const positions=[],descriptor=Object.getOwnPropertyDescriptor(navigator,'mediaSession');
 Object.defineProperty(navigator,'mediaSession',{configurable:true,value:{setActionHandler(){},setPositionState:v=>{if(v)positions.push(v);}}});
 t.mock.timers.enable({apis:['setTimeout','Date'],now:1000000});
 const writes=[],{engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  await e.start('book','first');a.currentTime=25;a.seeking=true;a.fastSeek=()=>{};const before=writes.length;
  e.seek(5,{fast:true});t.mock.timers.tick(1500);assert.equal(e.state.position,25);assert.equal(writes.length,before,'timeout cannot report the old clock as a settled seek');
  // Normal playback reporting recovers even if the browser leaves seeking set.
  a.currentTime=26;a.dispatchEvent(new Event('timeupdate'));assert.equal(writes.at(-1).position_ms,26000);e.report('pause');assert.equal(writes.at(-1).position_ms,26000);
  const normal=writes.length,publications=positions.length;t.mock.timers.tick(11000);a.currentTime=4.8;a.seeking=false;a.dispatchEvent(new Event('timeupdate'));
  assert.equal(writes.length,normal+1);assert.equal(writes.at(-1).position_ms,4800,'late explicit rewind overrides the interim reporting floor');
  assert.equal(e.state.position,4.8);assert.equal(positions.length,publications+1);assert.equal(positions.at(-1).position,4.8,'timeupdate publishes settlement even if seeked never arrives');
  a.currentTime=4.9;a.dispatchEvent(new Event('timeupdate'));assert.equal(positions.length,publications+1,'ordinary timeupdate does not publish Media Session position');
  a.dispatchEvent(new Event('seeked'));a.dispatchEvent(new Event('seeked'));assert.equal(writes.length,normal+1,'subsequent seeked events do not repeat the settled checkpoint');
  a.seeking=true;e.seek(30,{fast:true});t.mock.timers.tick(1500);await e.load(1);const switched=writes.length;a.seeking=false;a.dispatchEvent(new Event('seeked'));assert.equal(writes.length,switched,'source change fences late settlement');
 }finally{e.dispose();t.mock.timers.reset();if(descriptor)Object.defineProperty(navigator,'mediaSession',descriptor);else delete navigator.mediaSession;}
});
function fixture(extension){
 globalThis.window=new EventTarget();globalThis.document=new EventTarget();
 const api={request:async(path,opt={})=>{
   const custom=extension?.(path,opt);if(custom!==undefined)return custom;
   if(path==='/books/{id}')return book;
   if(path==='/sections/{id}/audio')return view(opt.pathParams.id);
   if(path==='/playback/progress')return opt.method?undefined:{items:[]};
   throw Error(path);
 }};
 const engine=new PlayerEngine(api),audio=new SyntheticAudio();
 engine.attach(audio);
 return {engine,audio};
}
test('default rate changes preserve current and remembered book rates and apply to a new book',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>p==='/books/{id}'?{...book,id:o.pathParams.id}:undefined);
 try{
  e.setDefaultRate(1.25);await e.start('book','first');assert.equal(a.playbackRate,1.25);
  e.setRate(1.35);e.setDefaultRate(2);assert.equal(a.playbackRate,1.35);assert.equal(e.state.rate,1.35);
  await e.load(1);assert.equal(a.playbackRate,1.35);
  await e.start('new-book','first');assert.equal(a.playbackRate,2);
  e.setDefaultRate(0.75);assert.equal(a.playbackRate,2);
  await e.start('book','first');assert.equal(a.playbackRate,1.35);
  await e.start('third-book','first');assert.equal(a.playbackRate,0.75);
 }finally{e.dispose();}
});
test('a cold playback entry waits for resolved preferences and preserves a newer entry and pause intent',async()=>{
 const {engine:e,audio:a}=fixture();
 try{
  e.waitForPreferences();const old=e.start('book','first'),latest=e.start('book','last');e.pause();assert.equal(e.state.rendition,null);assert.equal(a.src,'');
  e.setDefaultRate(1.5);await Promise.all([old,latest]);assert.equal(e.state.rendition.id,'last');assert.equal(a.playbackRate,1.5);assert.equal(a.paused,true);
 }finally{e.dispose();}
});
test('disposing an actor releases cold playback waiters without starting their audio',async()=>{
 const {engine:e,audio:a}=fixture();e.waitForPreferences();const pending=e.start('book','first');e.dispose();await pending;assert.equal(a.src,'');assert.equal(e.state.rendition,null);
});
test('a failed initial preference read makes ordinary playback retry actionable without adopting a fallback rate',async()=>{
 const {engine:e,audio:a}=fixture();let retries=0;
 try{
  e.waitForPreferences(()=>{retries++;e.preferenceReadState('');});e.preferenceReadState('阅读与播放设置未能读取，请重试。');const pending=e.start('book','first');
  assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);assert.equal(a.src,'');e.retry();assert.equal(retries,1);assert.equal(e.state.phase,'loading');
  e.preferenceReadState('阅读与播放设置未能读取，请重试。');e.toggle();assert.equal(retries,2);e.setDefaultRate(1.5);await pending;assert.equal(a.playbackRate,1.5);assert.equal(e.state.error,'');
 }finally{e.dispose();}
});
test('a later preference read failure does not disturb established current or remembered rates',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>p==='/books/{id}'?{...book,id:o.pathParams.id}:undefined);
 try{
  e.setDefaultRate(1.25);await e.start('book','first');e.setRate(1.35);e.setDefaultRate(2);e.preferenceReadState('设置读取失败');assert.equal(e.state.error,'');assert.equal(a.playbackRate,1.35);
  await e.start('other','first');assert.equal(a.playbackRate,2);await e.start('book','first');assert.equal(a.playbackRate,1.35);
 }finally{e.dispose();}
});
test('retry preserves the explicit rendition after a progress read error',async()=>{
 let fault=true;
 const {engine:e}=fixture((p,o)=>p==='/playback/progress'&&!o.method&&o.query.rendition_ids==='alternate'&&fault?Promise.reject(Error('synthetic network interruption')):undefined);
 try{
   await e.start('book','first','alternate');assert.notEqual(e.state.error,'');
   fault=false;
   e.retry();
   await new Promise(resolve=>setImmediate(resolve));
   assert.equal(e.state.rendition?.id,'alternate');
 }finally{e.dispose();}
});
test('a delayed switch write cannot cause a quick return to lose the current local resume position',async()=>{
 let state={rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:0};
 let unblock;
 const held=new Promise(resolve=>unblock=resolve);
 const {engine:e,audio:a}=fixture((p,o)=>{
   if(p!=='/playback/progress')return;
   if(o.method==='PUT'){
     const value=JSON.parse(o.body);
     if(value.rendition_id==='first')return held.then(()=>{if(value.client_ts_ms>state.client_ts_ms)state=value;});
   }else if(o.query.rendition_ids==='first')return {items:[state]};
 });
 try{
   await e.start('book','first');
   a.currentTime=40;
   await e.start('book','last');
   await e.start('book','first');
   assert.equal(a.currentTime,37);
 }finally{unblock();e.dispose();}
});
test('stale play settlement during pause and resume cannot pause the newer same-rendition play',async()=>{
 const {engine:e,audio:a}=fixture();
 const native=a.play.bind(a);
 let unblock;
 let calls=0;
 a.play=async()=>{if(++calls===1){await native();await new Promise(resolve=>unblock=resolve);}else await native();};
 try{
   await e.start('book','first');
   e.pause();
   await e.play();
   assert.equal(a.paused,false);
   unblock();
   await new Promise(resolve=>setImmediate(resolve));
   assert.equal(a.paused,false);
 }finally{e.dispose();}
});
test('idle or waiting playback controls have a usable last-section skip outcome',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'&&o.pathParams.id==='last'?view('last',true):undefined);
 try{
   await e.start('book','last');
   assert.equal(e.state.phase,'waiting_next');
   await e.advance();
   assert.equal(e.state.phase,'ended');assert.equal(a.paused,true);
   e.toggle();
   assert.notEqual(e.state.phase,'ended','primary control can recover');
   await new Promise(resolve=>setImmediate(resolve));
 }finally{e.dispose();}
});
test('audio completed during the 30-second prefetch window is available at the section boundary',async()=>{
 let ready=false;
 const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'&&o.pathParams.id==='last'?view('last',!ready):undefined);
 try{
   await e.start('book','first');
   a.currentTime=32;a.dispatchEvent(new Event('timeupdate'));
   await new Promise(resolve=>setImmediate(resolve)); // cache the missing projection.
   ready=true; // next audio finishes after the prefetch.
   a.currentTime=60;a.dispatchEvent(new Event('ended'));
   await new Promise(resolve=>setImmediate(resolve));
   assert.equal(e.state.phase,'playing');
   assert.equal(e.state.rendition?.id,'last');
 }finally{e.dispose();}
});
test('a confirmed deletion of the requested book fences its pending directory read',async()=>{
 let unblock;
 const held=new Promise(resolve=>unblock=resolve);
 const {engine:e,audio:a}=fixture(p=>p==='/books/{id}'?held:undefined);
 try{
   const start=e.start('book','first');
   e.forgetBook('book');
   unblock(book);await start;
   assert.equal(e.state.phase,'idle');assert.equal(a.src,'');
 }finally{e.dispose();}
});

test('stale progress read cannot publish a newer rollback while old writes settle in reverse order',async()=>{
 let remote={rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:0};
 const writes=[],release=[];let holdRead=false,finishRead;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p!=='/playback/progress')return;
  if(o.method){const v=JSON.parse(o.body);writes.push(v);return new Promise(resolve=>release.push(()=>{if(v.rendition_id==='first'&&v.client_ts_ms>remote.client_ts_ms)remote=v;resolve();}));}
  if(o.query.rendition_ids==='first'){const snapshot={...remote};if(holdRead)return new Promise(resolve=>finishRead=()=>resolve({items:[snapshot]}));return{items:[snapshot]};}
 });
 try{await e.start('book','first');a.currentTime=40;await e.start('book','last');holdRead=true;const returning=e.start('book','first');for(let n=0;n<20&&!finishRead;n++)await new Promise(setImmediate);assert.ok(finishRead);for(const f of [...release].reverse())f();await new Promise(setImmediate);finishRead();await returning;assert.equal(a.currentTime,37);e.report('hidden');e.pause();assert.ok(writes.filter(w=>w.rendition_id==='first').every(w=>w.position_ms>=40000));e.seek(5);assert.equal(writes.at(-1).position_ms,5000,'a deliberate seek may rewind');}finally{release.forEach(f=>f());e.dispose();}
});

test('book resume retains the resolved explicit rendition after failure even if effective changes',async()=>{
 let fail=true,replaced=false,reads=0;
 const {engine:e}=fixture((p,o)=>{
  if(p==='/books/{id}/listening')return{section_id:'first',rendition_id:'alternate',position_ms:10000,client_ts_ms:0};
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first')return{...view('first'),effective_rendition_id:replaced?'first':'alternate'};
  if(p==='/playback/progress'&&!o.method&&++reads===2&&fail)return Promise.reject(new ApiError('http','synthetic',503));
  if(p==='/playback/progress'&&!o.method)return{items:[{rendition_id:o.query.rendition_ids,position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:0}]};
 });
 try{await e.start('book');assert.ok(e.state.error);fail=false;replaced=true;e.retry();await new Promise(setImmediate);assert.equal(e.state.rendition?.id,'alternate');}finally{e.dispose();}
});

test('effective replacement during a stale positive handoff recovers, explicit deletion never falls back',async()=>{
 let replaced=false,failOnce=true;
 const {engine:e}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first')return{...view('first'),effective_rendition_id:replaced?'alternate':'first'};
  if(p==='/playback/progress'&&!o.method&&o.query.rendition_ids==='first'&&failOnce){failOnce=false;replaced=true;return Promise.reject(new ApiError('http','removed',404));}
 });
 try{await e.start('book','first');assert.equal(e.state.rendition?.id,'alternate');failOnce=true;await e.start('book','first','first');assert.equal(e.state.phase,'paused');assert.equal(e.state.rendition,null);e.retry();await new Promise(setImmediate);assert.equal(e.state.rendition?.id,'first','explicit retry stays explicit once that rendition is available');}finally{e.dispose();}
});

test('late positive recheck and progress data cannot autoplay after account or explicit intent changes',async()=>{
 let ready=false,release;const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'&&o.pathParams.id==='last'?ready?new Promise(resolve=>release=()=>resolve(view('last'))):view('last',true):undefined);
 try{await e.start('book','last');ready=true;const pending=e.recheck(true);await e.start('book','first','alternate');release();await pending;assert.equal(e.state.rendition?.id,'alternate');assert.equal(a.dataset.rendition,'alternate');}finally{e.dispose();}
});

test('confirmed rendition or section deletion fences a pending requested start',async()=>{
 for(const kind of ['rendition','section']){let release;const {engine:e,audio:a}=fixture(p=>p==='/books/{id}'?new Promise(resolve=>release=()=>resolve(book)):undefined);try{const pending=e.start('book','first','alternate');if(kind==='rendition')e.forgetRendition('alternate');else e.forgetSections(['first']);release();await pending;assert.equal(e.state.phase,'idle');assert.equal(a.src,'');}finally{e.dispose();}}
});

test('book entry skips thousands of empty sections but verifies candidates and newer checkpoints',async()=>{
 const sections=Array.from({length:2166},(_,i)=>({id:String(i),audio:{rendition_count:0}}));
 const directory={...book,chapters:[{...book.chapters[0],sections}]};
 const reads=[];
 let checkpoint;
 const {engine}=fixture((path,options)=>{
  if(path==='/books/{id}/listening')return checkpoint??Promise.reject(new ApiError('http','missing',404));
  if(path==='/playback/progress')return {items:[{...checkpoint,duration_ms:60000,completed:false}]};
  if(path==='/sections/{id}/audio'){
   const id=options.pathParams.id;
   reads.push(id);
   return view(id,id==='2164');
  }
 });
 try{
  assert.equal(await engine.bookEntry(directory),null);
  assert.deepEqual(reads,[]);
  // An old recording can still be explicitly selected, so has_current alone is insufficient.
  sections[2164].audio=sections[2165].audio={rendition_count:1,has_current:false,state:'outdated_only'};
  assert.deepEqual(await engine.bookEntry(directory),{sectionId:'2165',renditionId:'2165',resume:false});
  assert.deepEqual(reads.splice(0),['2164','2165']);
  checkpoint={section_id:'42',rendition_id:'42',position_ms:100,client_ts_ms:0};
  assert.deepEqual(await engine.bookEntry(directory),{sectionId:'42',renditionId:'42',resume:true});
  assert.deepEqual(reads,['42']);
 }finally{engine.dispose();}
});

test('book entry follows unfinished, completed, missing-effective and empty-library rules',async()=>{
 let location={section_id:'first',rendition_id:'first',position_ms:0,client_ts_ms:0},completed=false,firstAudio=true,lastAudio=true;
 const {engine:e}=fixture((p,o)=>{
  if(p==='/books/{id}/listening')return location??Promise.reject(new ApiError('http','missing',404));
  if(p==='/sections/{id}/audio')return view(o.pathParams.id,o.pathParams.id==='first'?!firstAudio:!lastAudio);
  if(p==='/playback/progress'&&!o.method)return{items:[{rendition_id:o.query.rendition_ids,position_ms:0,duration_ms:60000,completed,client_ts_ms:0}]};
 });
 try{assert.deepEqual(await e.bookEntry(book),{sectionId:'first',renditionId:'first',resume:true});completed=true;assert.deepEqual(await e.bookEntry(book),{sectionId:'last',renditionId:'last',resume:true});location={section_id:'last',rendition_id:'last',position_ms:0,client_ts_ms:0};assert.deepEqual(await e.bookEntry(book),{sectionId:'first',renditionId:'first',resume:false});location=null;assert.equal((await e.bookEntry(book)).resume,false);firstAudio=false;assert.equal((await e.bookEntry(book)).sectionId,'last');lastAudio=false;assert.equal(await e.bookEntry(book),null);}finally{e.dispose();}
});

test('locked section copy uses saved seconds, completion and hour formatting',()=>{
 assert.equal(sectionPlayLabel(undefined),'播放本节');assert.equal(sectionPlayLabel({position_ms:999,completed:false}),'播放本节');assert.equal(sectionPlayLabel({position_ms:96000,completed:false}),'从 1:36 继续');assert.equal(sectionPlayLabel({position_ms:3661000,completed:false}),'从 1:01:01 继续');assert.equal(sectionPlayLabel({position_ms:96000,completed:true}),'播放本节');assert.equal(bookResumeLabel(book,'first'),'从 测试章 › first 继续');
});
test('implicit media recovery after pause never autoplays the replacement',async()=>{
 let replaced=false;const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'&&o.pathParams.id==='first'?{...view('first'),effective_rendition_id:replaced?'alternate':'first'}:undefined);
 try{await e.start('book','first');e.pause();replaced=true;a.dispatchEvent(new Event('error'));await new Promise(setImmediate);assert.equal(e.state.rendition?.id,'alternate');assert.equal(e.state.phase,'paused');assert.equal(a.paused,true);}finally{e.dispose();}
});
test('pending metadata respects a later pause and pending listening reads stop on account disposal',async()=>{
 let release;const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&!o.method?new Promise(resolve=>release=()=>resolve({items:[]})):undefined);
 try{const pending=e.start('book','first');for(let n=0;n<10&&!release;n++)await new Promise(setImmediate);e.pause();release();await pending;assert.equal(a.paused,true);assert.equal(e.state.phase,'paused');}finally{e.dispose();}
 let resolveListening,calls=0;const {engine:other}=fixture(p=>{calls++;if(p==='/books/{id}/listening')return new Promise(resolve=>resolveListening=()=>resolve({section_id:'first',rendition_id:'first',position_ms:0,client_ts_ms:0}));});
 const pending=other.start('book');for(let n=0;n<10&&!resolveListening;n++)await new Promise(setImmediate);other.dispose();const before=calls;resolveListening();await pending;assert.equal(calls,before);assert.equal(other.state.phase,'idle');
});
test('acknowledged local progress beats an older read and a newer peer controls resume and the next report',async()=>{
 const original=Date.now;Date.now=()=>10000;let peer=null;const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}return{items:[peer??{rendition_id:o.query.rendition_ids,position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:0}]};}});
 try{await e.start('book','first');a.currentTime=40;await e.start('book','last');await new Promise(setImmediate);await e.start('book','first');assert.equal(a.currentTime,37);e.report('hidden');assert.ok(writes.filter(w=>w.rendition_id==='first').every(w=>w.position_ms>=40000));await e.start('book','last');peer={rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:20000};await e.start('book','first');assert.equal(a.currentTime,47);e.report('hidden');assert.equal(writes.at(-1).position_ms,50000);assert.equal((await e.progress('first')).client_ts_ms,20000);}finally{e.dispose();Date.now=original;}
});
test('book pointer timestamps are reconciled separately from rendition checkpoints',async()=>{
 const original=Date.now;Date.now=()=>10000;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/books/{id}/listening')return{section_id:'last',rendition_id:'last',position_ms:50000,client_ts_ms:20000};
  if(p==='/playback/progress'&&!o.method)return{items:[{rendition_id:o.query.rendition_ids,position_ms:o.query.rendition_ids==='last'?50000:13000,duration_ms:60000,completed:false,client_ts_ms:o.query.rendition_ids==='last'?20000:0}]};
 });
 try{await e.start('book','first');a.currentTime=40;await e.start('book');assert.equal(e.state.rendition?.id,'last');assert.equal(a.currentTime,47);assert.equal((await e.progress('first')).position_ms,40000);assert.equal(e.bookCheckpoints.get('book').client_ts_ms,20000);}finally{e.dispose();Date.now=original;}
 const {engine:fresh,audio:freshAudio}=fixture((p,o)=>p==='/playback/progress'&&!o.method?{items:[{rendition_id:o.query.rendition_ids,position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:0}]}:undefined);
 try{await fresh.start('book','first');assert.equal(freshAudio.currentTime,10);}finally{fresh.dispose();}
});
test('playback read parsing requires bounded client timestamps',()=>{
 const p={rendition_id:'first',position_ms:0,duration_ms:1,completed:false,client_ts_ms:0};assert.deepEqual(progressItems({items:[p]},'first'),[p]);
 for(const stamp of [undefined,-1,Number.MAX_SAFE_INTEGER+1,'1']){assert.throws(()=>progressItems({items:[{...p,client_ts_ms:stamp}]},'first'));assert.throws(()=>listeningView({section_id:'first',rendition_id:'first',position_ms:0,client_ts_ms:stamp}));}
});
test('book pointer server tie wins independently of the locally saved rendition',async()=>{
 const original=Date.now;Date.now=()=>10000;let latest=0;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/books/{id}/listening')return{section_id:'last',rendition_id:'last',position_ms:50000,client_ts_ms:latest};
  if(p==='/playback/progress'){if(o.method){const v=JSON.parse(o.body);if(v.rendition_id==='first')latest=v.client_ts_ms;return Promise.resolve();}return{items:[{rendition_id:o.query.rendition_ids,position_ms:o.query.rendition_ids==='last'?50000:0,duration_ms:60000,completed:false,client_ts_ms:o.query.rendition_ids==='last'?latest:0}]};}
 });
 try{await e.start('book','first');a.currentTime=40;await e.start('book');assert.equal(e.state.rendition?.id,'last');assert.equal(a.currentTime,47);assert.equal((await e.progress('first')).position_ms,40000);}finally{e.dispose();Date.now=original;}
});
test('a progress read older than the authoritative book pointer stays stopped on retry',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/books/{id}/listening')return{section_id:'first',rendition_id:'first',position_ms:40000,client_ts_ms:100};
  if(p==='/playback/progress'&&!o.method)return{items:[{rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:1}]};
 });
 try{await e.start('book');assert.equal(e.state.phase,'paused');assert.equal(a.paused,true);e.retry();await new Promise(setImmediate);assert.equal(e.state.phase,'paused');assert.equal(a.src,'');}finally{e.dispose();}
});
test('scoped deletion cancels an unresolved book resume but unrelated deletion does not',async()=>{
 for(const kind of ['section','rendition']){let release;const {engine:e,audio:a}=fixture(p=>p==='/books/{id}'?new Promise(resolve=>release=()=>resolve(book)):undefined);try{const pending=e.start('book');if(kind==='section')e.forgetSections(['first'],'other-book');else e.forgetRendition('alternate','other-book');assert.equal(e.state.phase,'loading');if(kind==='section')e.forgetSections(['last'],'book');else e.forgetRendition('first','book');release();await pending;assert.equal(e.state.phase,'idle');assert.equal(a.src,'');}finally{e.dispose();}}
});

test('a newer peer read during loaded playback fences the next report while explicit seek can rewind',async()=>{
 const original=Date.now;Date.now=()=>30000;let peer=null;const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}return{items:peer?[peer]:[]};}});
 try{await e.start('book','first');a.currentTime=13;e.report('pause');peer={rendition_id:'first',position_ms:40000,duration_ms:60000,completed:false,client_ts_ms:40000};await e.progress('first');e.report('hidden');assert.equal(writes.at(-1).position_ms,40000);e.seek(5);assert.equal(writes.at(-1).position_ms,5000);}finally{e.dispose();Date.now=original;}
});

test('native reset timeupdate before metadata cannot prefetch with an unknown duration',async()=>{
 let nextReads=0;const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/sections/{id}/audio'&&o.pathParams.id==='last')nextReads++;});
 const load=a.load.bind(a);a.load=()=>{a.dispatchEvent(new Event('timeupdate'));load();};
 try{await e.start('book','first');assert.equal(nextReads,0);a.currentTime=40;a.dispatchEvent(new Event('timeupdate'));await new Promise(setImmediate);assert.equal(nextReads,1);}finally{e.dispose();}
});

test('an older concurrent header read cannot roll back a newer loaded server checkpoint before the first local write',async()=>{
 let finishOld,reads=0;const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}if(++reads===1)return new Promise(resolve=>finishOld=()=>resolve({items:[{rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:1}]}));return{items:[{rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:2}]};}});
 try{const header=e.progress('first');await e.start('book','first');assert.equal(a.currentTime,47);assert.equal(writes.length,0);finishOld();assert.equal((await header).position_ms,50000);e.report('hidden');assert.equal(writes.at(-1).position_ms,50000);}finally{e.dispose();}
});

test('a newer completed peer read protects completion until a deliberate seek or replay',async()=>{
 let peer={rendition_id:'first',position_ms:10000,duration_ms:60000,completed:false,client_ts_ms:1};const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}return{items:[peer]};}});
 try{await e.start('book','first');peer={...peer,position_ms:60000,completed:true,client_ts_ms:2};await e.progress('first');e.report('hidden');assert.equal(writes.at(-1).completed,true);assert.equal(writes.at(-1).position_ms,60000);e.seek(5);assert.equal(writes.at(-1).completed,false);assert.equal(writes.at(-1).position_ms,5000);await e.start('book','first');assert.equal(a.currentTime,2);}finally{e.dispose();}
});

test('a newer authoritative checkpoint received before metadata governs resume and the first report',async()=>{
 let peer={rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:1};const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'?o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):{items:[peer]}:undefined);a.load=()=>{};
 try{await e.start('book','first');assert.equal(e.state.phase,'loading');peer={...peer,position_ms:50000,client_ts_ms:2};await e.progress('first');a.dispatchEvent(new Event('loadedmetadata'));assert.equal(a.currentTime,47);e.report('hidden');assert.equal(writes.at(-1).position_ms,50000);}finally{e.dispose();}
});

test('a concrete book CTA survives the previous paused section switch report',async()=>{
 const original=Date.now;let now=10000;Date.now=()=>now;let pointer={section_id:'first',rendition_id:'first',position_ms:0,client_ts_ms:0};const checkpoints={first:{rendition_id:'first',position_ms:0,duration_ms:60000,completed:false,client_ts_ms:0},last:{rendition_id:'last',position_ms:40000,duration_ms:60000,completed:false,client_ts_ms:20000}};
 const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/books/{id}/listening')return pointer;if(p==='/playback/progress'){if(o.method){const v=JSON.parse(o.body);if(v.client_ts_ms>checkpoints[v.rendition_id].client_ts_ms)checkpoints[v.rendition_id]=v;if(v.client_ts_ms>pointer.client_ts_ms)pointer={section_id:v.rendition_id,rendition_id:v.rendition_id,position_ms:v.position_ms,client_ts_ms:v.client_ts_ms};return Promise.resolve();}return{items:[checkpoints[o.query.rendition_ids]]};}});
 try{await e.start('book','first');e.pause();pointer={section_id:'last',rendition_id:'last',position_ms:40000,client_ts_ms:20000};const entry=await e.bookEntry(book);assert.equal(entry.sectionId,'last');now=30000;await e.startBookEntry('book',entry);assert.equal(e.state.rendition.id,'last');assert.equal(a.currentTime,37);}finally{e.dispose();Date.now=original;}
});

test('book resolution retry still checks completion before choosing the final next target',async()=>{
 let fail=true;const {engine:e}=fixture((p,o)=>{if(p==='/books/{id}/listening')return{section_id:'first',rendition_id:'first',position_ms:60000,client_ts_ms:2};if(p==='/playback/progress'&&!o.method&&o.query.rendition_ids==='first'){if(fail){fail=false;return Promise.reject(new ApiError('http','synthetic completion lookup',503));}return{items:[{rendition_id:'first',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:2}]};}});
 try{await e.start('book');assert.equal(e.state.phase,'paused');e.retry();await new Promise(setImmediate);assert.equal(e.state.rendition.id,'last');}finally{e.dispose();}
});

test('a completed-final book fallback starts fresh while an explicit section entry resumes its unfinished checkpoint',async()=>{
 const extend=(p,o)=>{if(p==='/books/{id}/listening')return{section_id:'last',rendition_id:'last',position_ms:60000,client_ts_ms:20};if(p==='/playback/progress'&&!o.method){const id=o.query.rendition_ids;return{items:[{rendition_id:id,position_ms:id==='first'?40000:60000,duration_ms:60000,completed:id==='last',client_ts_ms:id==='first'?10:20}]};}};
 const fresh=fixture(extend);try{const entry=await fresh.engine.bookEntry(book);assert.equal(entry.resume,false);await fresh.engine.startBookEntry('book',entry);assert.equal(fresh.audio.currentTime,0);assert.equal(fresh.engine.state.rendition.id,'first');}finally{fresh.engine.dispose();}
 const resume=fixture(extend);try{await resume.engine.start('book','first','first');assert.equal(resume.audio.currentTime,37);}finally{resume.engine.dispose();}
});

test('an invalidated advertised effective rendition does not fall back before the CTA is resolved again',async()=>{
 let changed=false;const {engine:e,audio:a}=fixture((p,o)=>p==='/books/{id}/listening'?{section_id:'first',rendition_id:'first',position_ms:0,client_ts_ms:0}:p==='/sections/{id}/audio'&&o.pathParams.id==='first'?{...view('first'),effective_rendition_id:changed?'alternate':'first'}:p==='/playback/progress'&&!o.method?{items:[{rendition_id:o.query.rendition_ids,position_ms:0,duration_ms:60000,completed:false,client_ts_ms:0}]}:undefined);
 try{const entry=await e.bookEntry(book);changed=true;await e.startBookEntry('book',entry);assert.equal(a.src,'');assert.match(e.state.error,/入口已更新/);const refreshed=await e.bookEntry(book);await e.startBookEntry('book',refreshed);assert.equal(e.state.rendition.id,'alternate');}finally{e.dispose();}
});

test('paragraph playback rejects a replaced voice or revision before applying its cue', async () => {
 for (const change of [
  {effective_rendition_id:'alternate'},
  {current_revision_id:'new'},
  {items:[{...rendition('first'),revision_id:'old',is_current_revision:false}]},
 ]) {
  const {engine, audio} = fixture(path => path === '/sections/{id}/audio' ? {...view('first'), ...change} : undefined);
  try {
   await engine.startFromCue('book','first',rendition('first'),12500);
   assert.match(engine.state.error,/已更新/);
   assert.equal(audio.src,'');
   assert.equal(audio.paused,true);
  } finally { engine.dispose(); }
 }
});

test('a later track selection supersedes a paragraph start waiting for metadata', async () => {
 const {engine, audio} = fixture();
 audio.load = () => {};
 try {
  await engine.startFromCue('book','first',rendition('first'),12500);
  await engine.start('book','last');
  audio.dispatchEvent(new Event('loadedmetadata'));
  assert.equal(engine.state.rendition.id,'last');
  assert.equal(audio.currentTime,0);
  assert.equal(audio.paused,false);
 } finally { engine.dispose(); }
});

test('late prior-intent progress cannot change the reporting floor of a fresh start',async()=>{
 let release,reads=0;const writes=[];const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}if(++reads===1)return new Promise(resolve=>release=()=>resolve({items:[{rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:2}]}));return{items:[{rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:1}]};}});
 try{const stale=e.progress('first');await e.startBookEntry('book',{sectionId:'first',renditionId:'first',resume:false});assert.equal(a.currentTime,0);release();await stale;e.report('hidden');assert.equal(writes.at(-1).position_ms,0);}finally{e.dispose();}
});

test('automatic reports honor a newer old-intent read after metadata without repositioning running audio',async()=>{
 for(const completed of [false,true]){let release,reads=0;const writes=[];const {engine:e,audio:a}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}if(++reads===1)return new Promise(resolve=>release=()=>resolve({items:[{rendition_id:'first',position_ms:completed?60000:50000,duration_ms:60000,completed,client_ts_ms:2}]}));return{items:[{rendition_id:'first',position_ms:13000,duration_ms:60000,completed:false,client_ts_ms:1}]};}});
 try{const old=e.progress('first');await e.start('book','first');assert.equal(a.currentTime,10);release();await old;assert.equal(a.currentTime,10,'an old UI read must not seek running audio');e.pause();e.report('hidden');assert.equal(a.currentTime,10,'report reconciliation must not seek audio');assert.ok(writes.length&&writes.every(p=>p.position_ms>=(completed?60000:50000)));assert.equal(writes.at(-1).completed,completed);e.seek(5);e.pause();e.report('hidden');assert.equal(writes.at(-1).position_ms,5000);assert.equal(writes.at(-1).completed,false);}finally{e.dispose();}}
});

test('automatic reports retain a deliberate rewind against an already known future-clock checkpoint',async()=>{
 const original=Date.now;Date.now=()=>30000;let peer=null;const writes=[];const {engine:e}=fixture((p,o)=>{if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}return{items:peer?[peer]:[]};}});
 try{await e.start('book','first');peer={rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:40000};await e.progress('first');e.seek(5);await e.progress('first');e.pause();e.report('hidden');assert.equal(writes.at(-1).position_ms,5000);}finally{e.dispose();Date.now=original;}
});

test('deliberate replay after native ended clears the completed reporting checkpoint',async()=>{
 const writes=[];const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{await e.start('book','last');a.currentTime=60;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);assert.equal(writes.at(-1).completed,true);await e.play();assert.equal(a.currentTime,0);e.report('hidden');assert.equal(writes.at(-1).position_ms,0);assert.equal(writes.at(-1).completed,false);}finally{e.dispose();}
});

test('preparation seeks to resume without play, progress writes, or media session side effects',async()=>{
 const writes=[];const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'?o.method?(writes.push(o),Promise.resolve()):{items:[{rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:1}]}:undefined);
 try{
  let plays=0;const native=a.play.bind(a);a.play=()=>{plays++;return native();};
  await e.prepare('book','first',{});
  assert.equal(e.state.phase,'ready');assert.equal(a.currentTime,20);assert.equal(plays,0);
  for(const event of ['seeked','timeupdate'])a.dispatchEvent(new Event(event));
  document.dispatchEvent(new Event('visibilitychange'));window.dispatchEvent(new Event('pagehide'));
  for(const reason of ['seek','hidden','pagehide','switch','pause','ended'])e.report(reason);
  assert.equal(writes.length,0);
  e.toggle();assert.equal(plays,1,'native play runs before returning from gesture');
  await new Promise(resolve=>setImmediate(resolve));assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,20);
  a.currentTime=25;e.pause();assert.ok(writes.length>0);
 }finally{e.dispose();}
});
test('reader shortcuts stay uncanceled through preparation and held play, then resume after successful play',async()=>{
 const writes=[];const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(o),Promise.resolve()):undefined);
 const key=value=>{const event=new Event('keydown',{cancelable:true});Object.defineProperties(event,{key:{value},target:{value:{closest:()=>null}}});window.dispatchEvent(event);return event.defaultPrevented;};
 try{
  let plays=0,resolve;const native=a.play.bind(a);a.play=()=>{plays++;return new Promise(r=>resolve=()=>{void native();r();});};
  await e.prepare('book','first',{});const position=a.currentTime;
  for(const value of [' ','ArrowRight','ArrowLeft'])assert.equal(key(value),false);
  assert.equal(plays,0);assert.equal(a.currentTime,position);assert.equal(writes.length,0);
  const pending=e.play();assert.equal(plays,1);
  for(const value of [' ','ArrowRight','ArrowLeft'])assert.equal(key(value),false);
  assert.equal(plays,1);assert.equal(a.currentTime,position);assert.equal(writes.length,0);
  resolve();await pending;assert.equal(e.state.phase,'playing');
  assert.equal(key(' '),true);assert.equal(e.state.phase,'paused');
  assert.equal(key('ArrowRight'),true);assert.equal(a.currentTime,position+15);
  assert.equal(key('ArrowLeft'),true);assert.equal(a.currentTime,position);
  a.play=native;assert.equal(key(' '),true);await new Promise(setImmediate);assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});
test('paragraph seek in ready stays unreported and starts synchronously at the block boundary',async()=>{
 const writes=[];const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(o),Promise.resolve()):undefined);
 try{
  await e.prepare('book','first',{});e.seek(30);a.dispatchEvent(new Event('seeked'));assert.equal(writes.length,0);
  let called=false;a.play=()=>{called=true;assert.equal(a.currentTime,30);return Promise.resolve();};
  const play=e.play();assert.equal(called,true);await play;assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});
test('page cleanup fences pending directory, audio and progress requests across books and sections',async()=>{
 for(const stage of ['/books/{id}','/sections/{id}/audio','/playback/progress']){
  let resolve;let held=true;const {engine:e,audio:a}=fixture((p,o)=>p===stage&&held?(held=false,new Promise(r=>resolve=r)):p==='/books/{id}'?{...book,id:o.pathParams.id}:undefined);
  try{
   const owner={},pending=e.prepare('book','first',owner);await new Promise(r=>setImmediate(r));assert.ok(resolve);
   e.releasePreparation(owner);assert.equal(e.state.phase,'idle');const next=e.prepare('second-book','last',{});
   resolve(stage==='/books/{id}'?book:stage==='/sections/{id}/audio'?view('first'):{items:[]});
   await Promise.all([pending,next]);assert.equal(e.state.book.id,'second-book');assert.equal(e.state.rendition.id,'last');assert.equal(a.paused,true);
  }finally{e.dispose();}
 }
});
test('preparation never replaces playing, paused or explicitly loading selections',async()=>{
 let resolve;const {engine:e}=fixture((p,o)=>p==='/books/{id}'&&o.pathParams.id==='slow'?new Promise(r=>resolve=r):undefined);
 try{
  await e.start('book','first');await e.prepare('other','last',{});assert.equal(e.state.rendition.id,'first');
  e.pause();await e.prepare('other','last',{});assert.equal(e.state.rendition.id,'first');
  const pending=e.start('slow','last');await e.prepare('other','first',{});resolve({...book,id:'slow'});await pending;assert.equal(e.state.rendition.id,'last');assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});
test('no audio preparation stays idle and an unplayed ready source is removed on cleanup',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'&&o.pathParams.id==='last'?view('last',true):undefined);
 try{
  await e.prepare('book','last',{});assert.equal(e.state.phase,'idle');assert.equal(a.src,'');
  const owner={};await e.prepare('book','first',owner);e.releasePreparation(owner);assert.equal(e.state.phase,'idle');assert.equal(a.src,'');
 }finally{e.dispose();}
});
test('explicit play owns a pending promise across cleanup; rejection remains ready and retryable',async()=>{
 const {engine:e,audio:a}=fixture();
 try{
  const owner={};await e.prepare('book','first',owner);a.play=()=>Promise.reject(Error('synthetic denied'));
  await e.play();assert.equal(e.state.phase,'ready');assert.match(e.state.error,/重试/);
  let resolve;a.play=()=>new Promise(r=>resolve=r);const pending=e.play();e.releasePreparation(owner);
  assert.equal(e.state.rendition.id,'first');resolve();await pending;assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});
test('an explicit start supersedes in-flight preparation and stale page cleanup',async()=>{
 let resolve,held=true;const {engine:e}=fixture((p)=>p==='/books/{id}'&&held?(held=false,new Promise(r=>resolve=r)):undefined);
 try{
  const owner={},pending=e.prepare('book','first',owner);await e.start('book','last');e.releasePreparation(owner);resolve(book);await pending;
  assert.equal(e.state.rendition.id,'last');assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});

test('book entry retains effective validation and explicit fresh start over same ready media',async()=>{
 let effective='first';const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'?{...view(o.pathParams.id),effective_rendition_id:effective}:undefined);
 try{
  await e.prepare('book','first',{});effective='alternate';
  await e.startBookEntry('book',{sectionId:'first',renditionId:'first',resume:true});
  assert.match(e.state.error,/入口已更新/);assert.equal(a.paused,true);
  await e.start('book','first','alternate',{sectionId:'first',renditionId:'alternate',resume:false});
  assert.equal(a.currentTime,0);assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});
test('rejected explicit play after page release removes the never-played source without writes',async()=>{
 const writes=[];const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(o),Promise.resolve()):undefined);
 try{
  const owner={};await e.prepare('book','first',owner);let reject;a.play=()=>new Promise((_,r)=>reject=r);
  const pending=e.play();e.releasePreparation(owner);reject(Error('synthetic play rejection'));await pending;
  assert.equal(e.state.phase,'idle');assert.equal(a.src,'');assert.equal(writes.length,0);
 }finally{e.dispose();}
});

test('mounted preparation tolerates repeated polling, route switches, editing, and React cleanup',async()=>{
 const {engine:e,audio:a}=fixture();let tree;let loads=0;const load=a.load.bind(a);a.load=()=>{loads++;load();};
 function Section({bookId='book',id='first',audio='first'}){usePreparedSection(e,bookId,id,audio);return null;}
 try{
  await act(async()=>{tree=create(React.createElement(React.StrictMode,null,React.createElement(Section)));});
  assert.equal(e.state.phase,'ready');const loaded=loads;
  await act(async()=>tree.update(React.createElement(React.StrictMode,null,React.createElement(Section,{audio:'first'}))));
  assert.equal(loads,loaded,'equal audio snapshots do not reload the source');
  await act(async()=>tree.update(React.createElement(Section,{bookId:'book',id:'last',audio:'last'})));
  assert.equal(e.state.rendition.id,'last');
  await act(async()=>tree.update(React.createElement(Section,{audio:null})));
  assert.equal(e.state.phase,'idle','historical/editing/absent audio releases ownership');
  await act(async()=>tree.update(React.createElement(Section)));
  await act(async()=>tree.unmount());assert.equal(a.src,'');assert.equal(e.state.phase,'idle');
 }finally{e.dispose();}
});

test('metadata and completed checkpoint events stay unreported until an actual successful play',async()=>{
 const writes=[];const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'?o.method?(writes.push(o),Promise.resolve()):{items:[{rendition_id:o.query.rendition_ids,position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:1}]}:undefined);
 try{
  a.load=()=>{};const owner={};await e.prepare('book','first',owner);assert.equal(e.state.phase,'loading');
  e.releasePreparation(owner);await e.prepare('book','last',{});a.dispatchEvent(new Event('loadedmetadata'));
  assert.equal(e.state.phase,'ready');assert.equal(e.state.rendition.id,'last');assert.equal(a.currentTime,0);
  a.dispatchEvent(new Event('seeked'));window.dispatchEvent(new Event('pagehide'));assert.equal(writes.length,0);
 }finally{e.dispose();}
});
test('canceling an explicit play after release cannot retain never-played ready media',async()=>{
 const {engine:e,audio:a}=fixture();
 try{
  const owner={};await e.prepare('book','first',owner);let resolve;a.play=()=>new Promise(r=>resolve=r);
  const pending=e.play();e.releasePreparation(owner);e.pause();resolve();await pending;
  assert.equal(e.state.phase,'idle');assert.equal(a.src,'');
 }finally{e.dispose();}
});

test('a failed explicit reload relinquishes its pending intent so later page cleanup can reset',async()=>{
 let fail=false;const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&!o.method&&fail?Promise.reject(Error('synthetic failed retry')):undefined);
 try{
  const owner={};await e.prepare('book','first',owner);fail=true;e.retry();await new Promise(r=>setImmediate(r));
  assert.match(e.state.error,/synthetic failed retry/);e.releasePreparation(owner);assert.equal(e.state.phase,'idle');assert.equal(a.src,'');
 }finally{e.dispose();}
});

test('review regression: a later toolbar checkpoint is reflected in actual ready playback',async()=>{
 let peer={rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:1};
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&!o.method?{items:[peer]}:undefined);
 try{
  await e.prepare('book','first');
  assert.equal(a.currentTime,20);
  peer={...peer,position_ms:50000,client_ts_ms:2};
  await e.progress('first');
  assert.equal(e.resumeDisplayPosition,50);
  let nativeTarget;
  a.play=()=>{nativeTarget=a.currentTime;return Promise.resolve();};
  await e.play();
  assert.equal(nativeTarget,47);
 }finally{e.dispose();}
});

test('review regression: an eligible mounted reader recovers when released unplayed media fails',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>p==='/books/{id}'?{...book,id:o.pathParams.id}:undefined);
 function Section({bookId,sectionId}){usePreparedSection(e,bookId,sectionId,sectionId);return null;}
 let entry,reject;
 try{
  await act(async()=>{entry=create(React.createElement(Section,{bookId:'book',sectionId:'first'}));});
  assert.equal(e.state.phase,'ready');
  a.play=()=>new Promise((_,r)=>reject=r);
  const pending=e.play();
  await act(async()=>entry.update(React.createElement(Section,{bookId:'other',sectionId:'last'})));
  assert.equal(e.state.rendition.id,'first');
  await act(async()=>{reject(Error('synthetic browser interruption'));await pending;});
  assert.equal(e.state.rendition?.id,'last');
 }finally{await act(async()=>entry?.unmount());e.dispose();}
});

test('ready checkpoints honor completion and server ties without seeking playing media',async()=>{
 let peer={rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:2};
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&!o.method?{items:[peer]}:undefined);
 try{
  await e.prepare('book','first');
  peer={...peer,position_ms:10000,client_ts_ms:1};await e.progress('first');assert.equal(a.currentTime,20);assert.equal(e.resumeDisplayPosition,23);
  peer={...peer,position_ms:50000,client_ts_ms:2};await e.progress('first');assert.equal(a.currentTime,47);assert.equal(e.resumeDisplayPosition,50);
  peer={...peer,completed:true,position_ms:60000,client_ts_ms:3};await e.progress('first');assert.equal(a.currentTime,0);assert.equal(e.resumeDisplayPosition,0);
  await e.play();a.currentTime=12;peer={...peer,position_ms:50000,completed:false,client_ts_ms:4};await e.progress('first');assert.equal(a.currentTime,12);
 }finally{e.dispose();}
});
test('a checkpoint read completing after explicit ready seek preserves native target and first real progress',async()=>{
 let resolve,hold=false;const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'?o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):hold?new Promise(r=>resolve=r):{items:[{rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:1}]}:undefined);
 try{
  await e.prepare('book','first');hold=true;const read=e.progress('first');e.seek(30);
  resolve({items:[{rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:2}]});await read;
  assert.equal(a.currentTime,30);assert.equal(e.resumeDisplayPosition,30);assert.equal(writes.length,0);
  let nativeTarget;a.play=()=>{nativeTarget=a.currentTime;return Promise.resolve();};const play=e.play();assert.equal(nativeTarget,30);await play;
  a.dispatchEvent(new Event('seeked'));assert.equal(writes.at(-1).position_ms,30000);
 }finally{e.dispose();}
});
test('resume:false from matching ready with a saved checkpoint still reloads and starts at zero',async()=>{
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&!o.method?{items:[{rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:1}]}:undefined);
 try{
  await e.prepare('book','first');assert.equal(a.currentTime,20);
  await e.start('book','first','first',{sectionId:'first',renditionId:'first',resume:false});assert.equal(a.currentTime,0);assert.equal(e.state.phase,'playing');
 }finally{e.dispose();}
});
test('preparation rejects a newer audio revision but preserves explicit older-rendition selection policy',async()=>{
 let newer=true;const {engine:e}=fixture((p,o)=>p==='/sections/{id}/audio'?{...view(o.pathParams.id),current_revision_id:newer?'new':'r',items:[{...rendition('first'),revision_id:'old',is_current_revision:false}]}:undefined);
 try{
  await e.prepare('book','first',{},'r');assert.equal(e.state.phase,'idle');
  newer=false;await e.prepare('book','first',{},'r');assert.equal(e.state.phase,'ready');assert.equal(e.state.rendition.revision_id,'old');
 }finally{e.dispose();}
});
test('eligible reader waits for idle without reclaiming successful A or looping its own missing audio',async()=>{
 let reads=0;const {engine:e,audio:a}=fixture((p,o)=>p==='/books/{id}'?{...book,id:o.pathParams.id}:p==='/sections/{id}/audio'&&o.pathParams.id==='last'?(reads++,view('last',true)):undefined);
 function Section({id='first'}){usePreparedSection(e,'book',id,id,'r');return null;}
 let tree;
 try{
  await act(async()=>{tree=create(React.createElement(Section));});let resolve;a.play=()=>new Promise(r=>resolve=r);const play=e.play();
  await act(async()=>tree.update(React.createElement(Section,{id:'last'})));resolve();await act(async()=>play);
  assert.equal(e.state.rendition.id,'first');assert.equal(e.state.phase,'playing');assert.equal(reads,0);
  await act(async()=>{e.forgetBook('book');await new Promise(r=>setImmediate(r));});
  assert.equal(e.state.phase,'idle');assert.equal(reads,1,'one owned missing preparation must not retry itself');
 }finally{await act(async()=>tree?.unmount());e.dispose();}
});

test('prepared sources do not install Media Session actions or positions before successful native play',async()=>{
 const descriptor=Object.getOwnPropertyDescriptor(navigator,'mediaSession'),metadataDescriptor=Object.getOwnPropertyDescriptor(globalThis,'MediaMetadata');
 const calls=[];const session={metadata:null,playbackState:'none',setActionHandler:(name,fn)=>{if(fn)calls.push(['action',name]);},setPositionState:value=>{if(value)calls.push(['position',value]);}};
 Object.defineProperty(navigator,'mediaSession',{configurable:true,value:session});Object.defineProperty(globalThis,'MediaMetadata',{configurable:true,value:class{constructor(value){Object.assign(this,value);}}});
 const {engine:e,audio:a}=fixture();
 try{
  await e.prepare('book','first');for(const event of ['timeupdate','seeked'])a.dispatchEvent(new Event(event));e.setRate(1.5);
  assert.deepEqual(calls,[]);assert.equal(session.metadata,null);assert.equal(session.playbackState,'none');
  await e.play();assert.ok(calls.some(([kind])=>kind==='action'));assert.ok(calls.some(([kind])=>kind==='position'));assert.equal(session.metadata.title,'first');
 }finally{e.dispose();if(descriptor)Object.defineProperty(navigator,'mediaSession',descriptor);else delete navigator.mediaSession;if(metadataDescriptor)Object.defineProperty(globalThis,'MediaMetadata',metadataDescriptor);else delete globalThis.MediaMetadata;}
});

test('same-section revision navigation cannot adopt an older explicit play promise',async()=>{
 let current='r',effective='first';
 const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'?{...view(o.pathParams.id),current_revision_id:current,effective_rendition_id:effective}:undefined);
 function Section({revision='r',audio='first'}){usePreparedSection(e,'book','first',audio,revision);return null;}
 let tree,reject;
 try{
  await act(async()=>{tree=create(React.createElement(Section));});
  a.play=()=>new Promise((_,r)=>reject=r);const play=e.play();current='new';effective='alternate';
  await act(async()=>tree.update(React.createElement(Section,{revision:'new',audio:'alternate'})));
  assert.equal(e.state.rendition.id,'first','the unresolved explicit play still owns its original source');
  await act(async()=>{reject(Error('synthetic canceled native start'));await play;});
  assert.equal(e.state.phase,'ready');assert.equal(e.state.rendition.id,'alternate');
 }finally{await act(async()=>tree?.unmount());e.dispose();}
});

test('a read started before ready paragraph activation cannot raise its first successful playback write',async()=>{
 const writes=[];let hold=false,resolveRead;
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'?o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):hold?new Promise(r=>resolveRead=r):{items:[{rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:1}]}:undefined);
 try{
  await e.prepare('book','first');hold=true;const read=e.progress('first');e.seek(30);await e.play();
  resolveRead({items:[{rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:2}]});await read;
  assert.equal(a.currentTime,30);assert.equal(writes.length,0);a.dispatchEvent(new Event('seeked'));assert.equal(writes.at(-1).position_ms,30000);
 }finally{e.dispose();}
});

for(const delta of [-1,1])for(const missing of [false,true])test(`ready explicit ${delta<0?'Previous':'Next'} transfers page ownership to ${missing?'waiting':'playing'} target revision`,async()=>{
 const source=delta<0?'last':'first',target=delta<0?'first':'last',writes=[];let resolve;
 const targetView={...view(target,missing),current_revision_id:target+'-revision'};
 const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'?o.pathParams.id===target?new Promise(r=>resolve=r):{...view(source),current_revision_id:source+'-revision'}:p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  const owner={};await e.prepare('book',source,owner,source+'-revision');assert.equal(e.state.phase,'ready');
  const pending=e.advance(delta);assert.equal(e.state.phase,'loading');e.releasePreparation(owner);assert.equal(e.state.phase,'loading');
  resolve(targetView);await pending;assert.equal(e.state.phase,missing?'waiting_next':'playing');assert.equal(e.state.queue[e.state.index].id,target);assert.equal(writes.filter(p=>p.rendition_id===source).length,0);
  if(missing){assert.equal(e.state.waiting.section_id,target);assert.equal(a.src,'');}else assert.equal(e.state.rendition.id,target);
 }finally{e.dispose();}
});
for(const delta of [-1,1])test(`ready explicit ${delta<0?'Previous':'Next'} failure retains global target and retry after page release`,async()=>{
 const source=delta<0?'last':'first',target=delta<0?'first':'last',writes=[];let fail=true;
 const {engine:e}=fixture((p,o)=>p==='/sections/{id}/audio'?o.pathParams.id===target&&fail?Promise.reject(Error('synthetic target interruption')):{...view(o.pathParams.id),current_revision_id:o.pathParams.id+'-revision'}:p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  const owner={};await e.prepare('book',source,owner,source+'-revision');await e.advance(delta);e.releasePreparation(owner);
  assert.equal(e.state.phase,'paused');assert.equal(e.state.queue[e.state.index].id,target);assert.match(e.state.error,/target interruption/);assert.equal(writes.filter(p=>p.rendition_id===source).length,0);
  fail=false;e.retry();await new Promise(r=>setImmediate(r));assert.equal(e.state.phase,'playing');assert.equal(e.state.rendition.id,target);
 }finally{e.dispose();}
});
test('Media Session transport shares explicit cross-section loading and ignores stale callbacks after ready replacement',async()=>{
 const descriptor=Object.getOwnPropertyDescriptor(navigator,'mediaSession'),metadataDescriptor=Object.getOwnPropertyDescriptor(globalThis,'MediaMetadata'),handlers=new Map();
 Object.defineProperty(navigator,'mediaSession',{configurable:true,value:{metadata:null,playbackState:'none',setActionHandler:(name,fn)=>handlers.set(name,fn),setPositionState:()=>{}}});
 Object.defineProperty(globalThis,'MediaMetadata',{configurable:true,value:class{constructor(value){Object.assign(this,value);}}});
 let missingLast=false;
 const {engine:e}=fixture((p,o)=>p==='/sections/{id}/audio'?{...view(o.pathParams.id,missingLast&&o.pathParams.id==='last'),current_revision_id:o.pathParams.id+'-revision'}:undefined);
 try{
  await e.prepare('book','first',{},'first-revision');assert.equal(handlers.get('nexttrack')??null,null);
  await e.play();const next=handlers.get('nexttrack');next();await new Promise(r=>setImmediate(r));assert.equal(e.state.rendition.id,'last');assert.equal(e.state.phase,'playing');
  handlers.get('previoustrack')();await new Promise(r=>setImmediate(r));assert.equal(e.state.rendition.id,'first');assert.equal(e.state.phase,'playing');
  missingLast=true;handlers.get('nexttrack')();await new Promise(r=>setImmediate(r));assert.equal(e.state.phase,'waiting_next');assert.equal(e.state.waiting.section_id,'last');
  e.forgetBook('book');await e.prepare('book','first',{},'first-revision');next();await new Promise(r=>setImmediate(r));assert.equal(e.state.phase,'ready');assert.equal(e.state.rendition.id,'first','a stale system callback cannot replace newly prepared media');
 }finally{e.dispose();if(descriptor)Object.defineProperty(navigator,'mediaSession',descriptor);else delete navigator.mediaSession;if(metadataDescriptor)Object.defineProperty(globalThis,'MediaMetadata',metadataDescriptor);else delete globalThis.MediaMetadata;}
});

test('TTS-20 default playback media error recovers same rendition at exact position without 3s rewind or stale tick rollback',async(t)=>{
 t.mock.timers.enable({apis:['Date'],now:10000});
 const writes=[];let server={rendition_id:'first',position_ms:35000,duration_ms:60000,completed:false,client_ts_ms:1};
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p!=='/playback/progress')return;
  if(o.method){const v=JSON.parse(o.body);writes.push(v);server=v;return Promise.resolve();}
  return {items:[server]};
 });
 try{
  await e.start('book','first');
  assert.equal(a.currentTime,32,'active resume keeps its 3-second lead-in');
  // First tick writes at t=10000 (position 35s); 5s later (inside 10s tick throttle), audio is at 45.2s.
  a.currentTime=35;a.dispatchEvent(new Event('timeupdate'));
  t.mock.timers.tick(5000);
  a.currentTime=45.2;a.dispatchEvent(new Event('timeupdate'));
  assert.equal(writes.at(-1).position_ms,35000,'tick is still throttled at 35s');
  // Simulate a transient media error where the browser drops duration/currentTime before recovery.
  const beforeWrites=writes.length;
  a.duration=Number.NaN;a.currentTime=0;a.readyState=0;
  const nativeLoad=a.load.bind(a);
  a.load=()=>{if(a.src){a.duration=60;a.readyState=4;}nativeLoad();};
  a.dispatchEvent(new Event('error'));
  await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first');
  assert.equal(e.state.phase,'playing');
  assert.equal(a.currentTime,45.2,'same-session fault recovery must restore exact interrupted position');
  assert.equal(writes.length,beforeWrites,'fault recovery must not emit a switch write');
  // Also test the healthy-duration error path (previously wrote switch=45200 then rewound 3s to 42.2).
  a.load=nativeLoad;
  await e.start('book','first');
  a.currentTime=48.6;a.dispatchEvent(new Event('timeupdate'));
  const beforeSecond=writes.length;
  a.dispatchEvent(new Event('error'));
  await new Promise(setImmediate);
  assert.equal(a.currentTime,48.6,'healthy-duration fault recovery must not rewind 3 seconds');
  assert.equal(writes.length,beforeSecond);
  // Normal active resume after switching away still applies the 3-second lead-in.
  a.currentTime=50;await e.start('book','last');await e.start('book','first');
  assert.equal(a.currentTime,47,'active resume still rewinds 3 seconds');
 }finally{e.dispose();t.mock.timers.reset();}
});

test('TTS-20 active playback error keeps interrupted rendition if still present and never silently autoplays a replacement when deleted',async()=>{
 let effective='first',deleted=false;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   const items=deleted?[rendition('alternate')]:[rendition('first'),rendition('alternate')];
   return {...view('first'),effective_rendition_id:effective,items};
  }
 });
 try{
  // Case 1: effective changed in background while interrupted rendition still exists.
  await e.start('book','first');a.currentTime=41.5;a.dispatchEvent(new Event('timeupdate'));
  effective='alternate';
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first','must not silently switch to another version while playing');
  assert.equal(e.state.phase,'playing');
  assert.equal(a.currentTime,41.5);
  // Case 2: fresh start, then interrupted rendition is deleted on server -> safe paused fallback with notice.
  effective='first';deleted=false;
  await e.start('book','first');a.currentTime=33.5;a.dispatchEvent(new Event('timeupdate'));
  effective='alternate';deleted=true;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');
  assert.equal(e.state.phase,'paused','deleted active rendition must not silently autoplay replacement');
  assert.equal(a.paused,true);
  assert.notEqual(e.state.error,'');
  await e.play();assert.equal(e.state.phase,'playing');assert.equal(e.state.error,'');
 }finally{e.dispose();}
});

test('TTS-20 auto-advance recovery, retry cap without loop, manual retry continuity, explicit rendition, pause/seek and prepared recovery',async(t)=>{
 t.mock.timers.enable({apis:['Date'],now:30000});
 const writes=[];let peer=null;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/playback/progress'){if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}return {items:peer?[peer]:[]};}
 });
 try{
  // Auto-advance from explicit rendition lands on implicit default path for next section.
  await e.start('book','first','first');
  a.currentTime=60;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'last');assert.equal(e.state.phase,'playing');
  a.currentTime=38.5;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'last');assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,38.5);
  // Second error on the same recovered section must not loop; manual retry restores interrupted position.
  let loads=0,failLoad=true;
  const nativeLoad=a.load.bind(a);
  a.load=()=>{if(a.src){loads++;if(failLoad){queueMicrotask(()=>a.dispatchEvent(new Event('error')));return;}}nativeLoad();};
  a.currentTime=44.2;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(loads,0,'already-recovered section does not auto-reload again');
  assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);
  failLoad=false;e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,44.2,'manual retry resumes interrupted position');

  // Fresh section: first auto-recovery fails before metadata -> second error stops (single retry cap), no loop.
  a.load=nativeLoad;
  await e.start('book','first');a.currentTime=27.4;a.dispatchEvent(new Event('timeupdate'));
  loads=0;failLoad=true;
  a.load=()=>{if(a.src){loads++;if(failLoad){queueMicrotask(()=>a.dispatchEvent(new Event('error')));return;}}nativeLoad();};
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(loads,1,'default audio auto-recovers at most once per section load');
  assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);
  failLoad=false;e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,27.4);

  // Explicit rendition error never auto-reloads and keeps failedMediaSerial.
  a.load=nativeLoad;
  await e.start('book','first','alternate');a.currentTime=19.3;a.dispatchEvent(new Event('timeupdate'));
  loads=0;a.load=()=>{if(a.src)loads++;nativeLoad();};
  const gen=e.selectionGeneration;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(loads,0,'explicit rendition never auto-reloads');
  assert.equal(e.mediaFailureGeneration,gen);
  assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,19.3);

  // Manual backward seek against a newer peer checkpoint + error recovery preserves seek position & floor.
  a.load=nativeLoad;
  peer={rendition_id:'first',position_ms:50000,duration_ms:60000,completed:false,client_ts_ms:40000};
  await e.start('book','first');
  e.seek(12);a.dispatchEvent(new Event('seeked'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(a.currentTime,12,'manual seek position survives fault recovery');
  assert.equal(e.state.phase,'playing');
  e.report('hidden');assert.equal(writes.at(-1).position_ms,12000,'deliberate rewind floor survives recovery');

  // Same-rendition error while paused keeps paused position without 3s rewind.
  peer=null;
  await e.start('book','first');a.currentTime=22.5;a.dispatchEvent(new Event('timeupdate'));
  e.pause();
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.equal(a.paused,true);assert.equal(a.currentTime,22.5);

  // Prepared section: error preserves ready seek and never writes progress.
  e.forgetBook('book');
  peer={rendition_id:'first',position_ms:23000,duration_ms:60000,completed:false,client_ts_ms:1};
  const prepWrites=writes.length;
  await e.prepare('book','first',{});
  assert.equal(a.currentTime,20);assert.equal(e.resumeDisplayPosition,23);
  e.seek(30);a.dispatchEvent(new Event('seeked'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'ready');assert.equal(a.paused,true);assert.equal(a.currentTime,30);assert.equal(e.resumeDisplayPosition,30);
  assert.equal(writes.length,prepWrites,'prepared recovery never writes progress');
 }finally{e.dispose();t.mock.timers.reset();}
});

test('TTS-20 rapid switch, pause, deletion during recovery and stale error/ended event isolation',async()=>{
 let releaseAudio;let holdFirst=false;
 const {engine:e,audio:a}=fixture((p,o)=>p==='/sections/{id}/audio'&&o.pathParams.id==='first'&&holdFirst?new Promise(r=>releaseAudio=()=>r(view('first'))):undefined);
 try{
  // Rapid switch fences in-flight recovery.
  await e.start('book','first');a.currentTime=25;holdFirst=true;
  a.dispatchEvent(new Event('error'));
  for(let i=0;i<10&&!releaseAudio;i++)await new Promise(setImmediate);
  assert.ok(releaseAudio);
  await e.start('book','last');
  releaseAudio();await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'last');assert.equal(e.state.phase,'playing');

  // Pause during in-flight recovery prevents autoplay on settlement.
  holdFirst=false;releaseAudio=null;
  await e.start('book','first');a.currentTime=28;a.dispatchEvent(new Event('timeupdate'));
  holdFirst=true;a.dispatchEvent(new Event('error'));
  for(let i=0;i<10&&!releaseAudio;i++)await new Promise(setImmediate);
  e.pause();releaseAudio();await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first');assert.equal(e.state.phase,'paused');assert.equal(a.paused,true);assert.equal(a.currentTime,28);

  // Deletion during in-flight recovery fences it cleanly.
  holdFirst=false;releaseAudio=null;
  await e.start('book','first');a.currentTime=15;holdFirst=true;
  a.dispatchEvent(new Event('error'));
  for(let i=0;i<10&&!releaseAudio;i++)await new Promise(setImmediate);
  e.forgetRendition('first');releaseAudio();await new Promise(setImmediate);
  assert.equal(e.state.phase,'idle');assert.equal(a.src,'');

  // Stale error with mismatched dataset.rendition or after ended is ignored; stale ended during loading is ignored.
  holdFirst=false;
  await e.start('book','last');
  a.dataset.rendition='stale-other';
  const gen=e.selectionGeneration;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.selectionGeneration,gen,'mismatched rendition error is ignored');
  assert.equal(e.state.phase,'playing');
  a.dataset.rendition='last';
  a.currentTime=60;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'ended');
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'ended','error after ended must not reload');
  // Stale ended during loading cannot advance.
  a.load=()=>{};
  const pending=e.start('book','last');
  a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'loading');assert.equal(e.state.index,1);
  a.dispatchEvent(new Event('loadedmetadata'));await pending;
  assert.equal(e.state.index,1);
 }finally{e.dispose();}
});

test('TTS-20 manual retry across 404 progress read preserves recovery context and retry cap',async()=>{
 let deleted=false,staleAudioReads=0,audioReads=0,progress404=false;
 const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   audioReads++;
   if(staleAudioReads>0){staleAudioReads--;return {...view('first'),effective_rendition_id:'first',items:[rendition('first'),rendition('alternate')]};}
   const items=deleted?[rendition('alternate')]:[rendition('first'),rendition('alternate')];
   return {...view('first'),effective_rendition_id:deleted?'alternate':'first',items};
  }
  if(p==='/playback/progress'){
   if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}
   if(progress404&&o.query.rendition_ids==='first')return Promise.reject(new ApiError('http','removed',404));
   return {items:[]};
  }
 });
 try{
  // First auto-recovery succeeds on 'first' (sets recovered=true).
  await e.start('book','first');a.currentTime=35;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first');assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,35);
  // Second error stops at retry cap; manual retry reads stale audio list, then hits 404 on progress.
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);
  deleted=true;staleAudioReads=1;progress404=true;
  const writesBefore=writes.length;
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');
  assert.equal(e.state.phase,'paused','404 fallback during fault recovery must not silently autoplay replacement');
  assert.equal(a.paused,true);
  assert.match(e.state.error,/已更换/);
  assert.equal(writes.length,writesBefore,'unconfirmed 404 replacement must not write progress');

  // Consecutive 404s remain bounded by a single recursive retry (no infinite loop).
  deleted=false;staleAudioReads=0;progress404=false;
  await e.start('book','first');a.currentTime=20;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  a.currentTime=25;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  staleAudioReads=5;progress404=true;audioReads=0;
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(audioReads,2,'404 recovery must stop after one recursive retry');
  assert.equal(e.state.phase,'paused');assert.notEqual(e.state.error,'');
 }finally{e.dispose();}
});

test('TTS-20 unconfirmed substitution blocks all replacement progress writes until active user confirmation',async()=>{
 let deleted=false;
 const writes=[];
 const completedAlt={rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:10};
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   const items=deleted?[rendition('alternate')]:[rendition('first'),rendition('alternate')];
   return {...view('first'),effective_rendition_id:deleted?'alternate':'first',items};
  }
  if(p==='/playback/progress'){
   if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}
   if(o.query.rendition_ids==='alternate')return {items:[completedAlt]};
   return {items:[]};
  }
 });
 try{
  // Active playback, original deleted, completed replacement -> no PUT before confirmation.
  await e.start('book','first');a.currentTime=24;a.dispatchEvent(new Event('timeupdate'));
  deleted=true;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');
  assert.equal(e.state.phase,'paused');assert.equal(a.paused,true);
  assert.match(e.state.error,/已更换/);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'loadedmetadata must not overwrite completed replacement');
  a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('seeked'));
  e.pause();
  Object.defineProperty(document,'visibilityState',{configurable:true,value:'hidden'});
  document.dispatchEvent(new Event('visibilitychange'));
  window.dispatchEvent(new Event('pagehide'));
  await e.advance(1);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'timeupdate/seeked/pause/leave/switch must not write replacement progress before confirmation');

  // Rejected play keeps replacement unconfirmed; successful play confirms and resumes normal writes.
  deleted=false;
  await e.start('book','first');a.currentTime=18;a.dispatchEvent(new Event('timeupdate'));
  deleted=true;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  const nativePlay=a.play.bind(a);
  a.play=()=>Promise.reject(Error('synthetic denied'));
  await e.play();
  assert.equal(e.state.phase,'paused');
  e.pause();
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'rejected play must not confirm replacement');
  a.play=nativePlay;
  await e.play();
  assert.equal(e.state.phase,'playing');assert.equal(e.state.error,'');
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,1,'confirmed play commits replay for completed replacement');
  assert.equal(writes.at(-1).position_ms,0);assert.equal(writes.at(-1).completed,false);
  a.currentTime=14;e.pause();
  assert.equal(writes.at(-1).rendition_id,'alternate');assert.equal(writes.at(-1).position_ms,14000);assert.equal(writes.at(-1).completed,false);

  // Explicit user seek also confirms replacement and writes the chosen position.
  deleted=false;
  await e.start('book','first');a.currentTime=19;a.dispatchEvent(new Event('timeupdate'));
  deleted=true;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  const beforeSeek=writes.filter(w=>w.rendition_id==='alternate').length;
  e.seek(22);
  assert.equal(e.state.error,'');
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,beforeSeek+1);
  assert.equal(writes.at(-1).position_ms,22000);assert.equal(writes.at(-1).completed,false);
 }finally{e.dispose();}
});

test('TTS-20 paused original rendition deletion shows substitution notice, stays paused, and preserves replacement progress',async()=>{
 let deleted=false;
 const writes=[];
 const completedAlt={rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:10};
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   const items=deleted?[rendition('alternate')]:[rendition('first'),rendition('alternate')];
   return {...view('first'),effective_rendition_id:deleted?'alternate':'first',items};
  }
  if(p==='/playback/progress'){
   if(o.method){writes.push(JSON.parse(o.body));return Promise.resolve();}
   if(o.query.rendition_ids==='alternate')return {items:[completedAlt]};
   return {items:[]};
  }
 });
 try{
  await e.start('book','first');a.currentTime=28;a.dispatchEvent(new Event('timeupdate'));
  e.pause();
  deleted=true;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');
  assert.equal(e.state.phase,'paused');assert.equal(a.paused,true);
  assert.match(e.state.error,/已更换/,'paused deletion must notify user about version replacement');
  a.dispatchEvent(new Event('timeupdate'));a.dispatchEvent(new Event('seeked'));e.pause();window.dispatchEvent(new Event('pagehide'));
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'paused deletion must not overwrite replacement progress');
  await e.play();
  assert.equal(e.state.phase,'playing');assert.equal(e.state.error,'');
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').at(-1).completed,false);
 }finally{e.dispose();}
});

test('TTS-20 valid seek after error overrides recovery snapshot across normal, zero, keyboard, and fastSeek',async(t)=>{
 t.mock.timers.enable({apis:['setTimeout','Date'],now:50000});
 const writes=[];let server={rendition_id:'alternate',position_ms:41000,duration_ms:60000,completed:false,client_ts_ms:10};
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p!=='/playback/progress')return;
  if(o.method){const v=JSON.parse(o.body);writes.push(v);server=v;return Promise.resolve();}
  return {items:[server]};
 });
 try{
  // Normal seek after explicit rendition error at 41s -> retry plays from 12s.
  await e.start('book','first','alternate');a.currentTime=41;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);
  e.seek(12);
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,12,'normal seek must override error snapshot');

  // Explicit seek to 0 after error -> retry plays from 0s.
  a.currentTime=41;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.seek(0);
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,0,'explicit seek to 0 must override error snapshot');

  // Keyboard seek before debounce timer fires -> retry plays from 12s and preserves rewind floor.
  a.currentTime=41;e.report('pause');
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.seek(12,{keyboard:true});
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,12,'keyboard seek before debounce must override error snapshot');
  e.report('hidden');assert.equal(writes.at(-1).position_ms,12000,'keyboard rewind floor must survive retry');

  // fastSeek before seeked arrives (including explicit 0) and after seeked settles.
  a.fastSeek=()=>{};
  a.currentTime=41;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.seek(12,{fast:true});
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,12,'pending fastSeek must override error snapshot');

  a.currentTime=41;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.seek(0,{fast:true});
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,0,'pending fastSeek to 0 must override error snapshot');

  a.currentTime=41;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.seek(12,{fast:true});a.currentTime=11.5;a.dispatchEvent(new Event('seeked'));
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,11.5,'settled fastSeek must override error snapshot');

  // Invalid seek must not overwrite error snapshot.
  a.currentTime=41;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.seek(Number.NaN);
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,41,'invalid seek must keep original error snapshot');
 }finally{e.dispose();t.mock.timers.reset();}
});

test('TTS-20 end-of-section sleep timer survives same-rendition recovery and clears on real switch or substitution',async()=>{
 let deleted=false;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   const items=deleted?[rendition('alternate')]:[rendition('first'),rendition('alternate')];
   return {...view('first'),effective_rendition_id:deleted?'alternate':'first',items};
  }
 });
 try{
  // Default same-rendition auto-recovery preserves end-of-section sleep timer.
  await e.start('book','first');
  e.setSleep('end');
  assert.deepEqual(e.state.sleep,{kind:'end',rendition:'first'});
  a.currentTime=30;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first');assert.equal(e.state.phase,'playing');
  assert.deepEqual(e.state.sleep,{kind:'end',rendition:'first'},'same-rendition recovery must keep end-of-section sleep timer');
  a.currentTime=60;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused','sleep timer must pause at end of section instead of advancing');
  assert.equal(e.state.rendition?.id,'first');
  assert.equal(e.state.sleep,null);

  // Explicit rendition manual retry also preserves end-of-section sleep timer.
  await e.start('book','first','alternate');
  e.setSleep('end');
  a.currentTime=25;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  e.retry();await new Promise(setImmediate);
  assert.deepEqual(e.state.sleep,{kind:'end',rendition:'alternate'});
  a.currentTime=60;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.equal(e.state.rendition?.id,'alternate');

  // Real switches (section advance and explicit version switch) still clear end-of-section sleep timer.
  await e.start('book','first');e.setSleep('end');
  await e.advance(1);assert.equal(e.state.sleep,null,'section switch must clear end-of-section sleep timer');
  await e.start('book','first');e.setSleep('end');
  await e.load(0,'alternate');assert.equal(e.state.sleep,null,'explicit rendition switch must clear end-of-section sleep timer');

  // Substitution onto a different rendition after deletion clears the old rendition's end-of-section sleep timer.
  await e.start('book','first');e.setSleep('end');
  deleted=true;
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');
  assert.equal(e.state.sleep,null,'substitution must clear old rendition end-of-section sleep timer');
 }finally{e.dispose();}
});

test('TTS-20 rejected play after recovery keeps fault context and position across retry, toggle, play and deletion',async()=>{
 let effective='first',deleted=false;
 const writes=[];
 const server={first:{rendition_id:'first',position_ms:42500,duration_ms:60000,completed:false,client_ts_ms:10},alternate:{rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:10}};
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   const items=deleted?[rendition('alternate')]:[rendition('first'),rendition('alternate')];
   return {...view('first'),effective_rendition_id:effective,items};
  }
  if(p==='/playback/progress'){
   if(o.method){const v=JSON.parse(o.body);writes.push(v);server[v.rendition_id]=v;return Promise.resolve();}
   const item=server[o.query.rendition_ids];
   return {items:item?[item]:[]};
  }
 });
 try{
  const nativePlay=a.play.bind(a);
  // 1. Recovery play rejects at 42.5s; background effective changes to alternate; retry keeps first at 42.5s (not 39.5s) and keeps end sleep timer.
  await e.start('book','first');
  e.setSleep('end');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  let rejectPlay=true;
  a.play=()=>rejectPlay?Promise.reject(Error('autoplay denied')):nativePlay();
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.equal(e.state.rendition?.id,'first');assert.equal(a.currentTime,42.5);
  assert.match(e.state.error,/点击播放重试/);
  effective='alternate';
  // Failed toggle also preserves recovery context.
  e.toggle();await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.equal(a.currentTime,42.5);
  rejectPlay=false;
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first','retry after rejected recovery play must keep interrupted rendition');
  assert.equal(e.state.phase,'playing');assert.equal(e.state.error,'');
  assert.equal(a.currentTime,42.5,'retry after rejected recovery play must not rewind to 39.5s');
  assert.deepEqual(e.state.sleep,{kind:'end',rendition:'first'},'end sleep timer survives retry after rejected recovery play');

  // 2. Recovery play rejects at 42.5s; original is deleted before retry -> must pause on replacement with notice, no autoplay, no PUT.
  effective='first';deleted=false;a.play=nativePlay;
  await e.start('book','first');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  rejectPlay=true;a.play=()=>rejectPlay?Promise.reject(Error('autoplay denied')):nativePlay();
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.equal(a.currentTime,42.5);
  deleted=true;effective='alternate';rejectPlay=false;
  const altWritesBefore=writes.filter(w=>w.rendition_id==='alternate').length;
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');
  assert.equal(e.state.phase,'paused','deleted original on retry after rejected recovery play must not silently autoplay replacement');
  assert.equal(a.paused,true);
  assert.match(e.state.error,/已更换/);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,altWritesBefore,'must not write replacement progress before confirmation');

  // 3. Recovery play rejects at 42.5s; toggle/play succeeds -> plays at 42.5s and clears recovery so a later fresh start still rewinds 3s.
  deleted=false;effective='first';a.play=nativePlay;
  await e.start('book','first');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  rejectPlay=true;a.play=()=>rejectPlay?Promise.reject(Error('autoplay denied')):nativePlay();
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  rejectPlay=false;
  await e.play();
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,42.5);
  a.currentTime=45;e.pause();
  await e.start('book','first');
  assert.equal(a.currentTime,42,'normal active resume still rewinds 3s after recovery finishes');
 }finally{e.dispose();}
});

test('TTS-20 unconfirmed substitution retry binds displayed rendition, blocks premature/rejected writes, guards new replacement C and handles consecutive errors',async()=>{
 let items=['first','alternate','third'],effective='first';
 const writes=[];
 const progress={
  alternate:{rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:10},
  third:{rendition_id:'third',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:10},
 };
 let staleAudioReads=0,progress404For=null;
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p==='/sections/{id}/audio'&&o.pathParams.id==='first'){
   if(staleAudioReads>0){staleAudioReads--;return {...view('first'),effective_rendition_id:'alternate',items:[rendition('alternate'),rendition('third')]};}
   return {...view('first'),effective_rendition_id:effective,items:items.map(rendition)};
  }
  if(p==='/playback/progress'){
   if(o.method){const v=JSON.parse(o.body);writes.push(v);progress[v.rendition_id]=v;return Promise.resolve();}
   if(progress404For&&o.query.rendition_ids===progress404For)return Promise.reject(new ApiError('http','removed',404));
   const item=progress[o.query.rendition_ids];
   return {items:item?[item]:[]};
  }
 });
 try{
  const nativePlay=a.play.bind(a),nativeLoad=a.load.bind(a);

  // 1. A deleted -> completed B shown unconfirmed. Retry with rejected play must NOT write B; leave/pause/switch still write nothing.
  await e.start('book','first');a.currentTime=24;a.dispatchEvent(new Event('timeupdate'));
  items=['alternate','third'];effective='alternate';
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');assert.equal(e.state.phase,'paused');assert.match(e.state.error,/已更换/);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0);
  a.play=()=>Promise.reject(Error('denied'));
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');assert.equal(e.state.phase,'paused');
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'rejected retry must not overwrite completed B');
  a.dispatchEvent(new Event('timeupdate'));a.dispatchEvent(new Event('seeked'));e.pause();
  Object.defineProperty(document,'visibilityState',{configurable:true,value:'hidden'});
  document.dispatchEvent(new Event('visibilitychange'));window.dispatchEvent(new Event('pagehide'));
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'passive/leave events after rejected retry must not write B');

  // 2. Default changes to C while B is still available: retry binds to B, writes nothing while play is pending, commits B only after play resolves.
  effective='third';
  let resolvePlay;
  a.play=()=>new Promise(resolve=>{resolvePlay=()=>{void nativePlay();resolve();};});
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate','retry must stay bound to displayed version B when still available');
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,0,'must not PUT B before play resolves');
  assert.equal(writes.filter(w=>w.rendition_id==='third').length,0,'must not touch unshown C');
  resolvePlay();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(e.state.error,'');
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,1,'commits B replay once play succeeds');
  assert.equal(writes.at(-1).position_ms,0);assert.equal(writes.at(-1).completed,false);
  assert.equal(writes.filter(w=>w.rendition_id==='third').length,0);

  // 3. A deleted -> completed B shown unconfirmed -> B is ALSO deleted and default becomes completed C -> retry must NOT autoplay or zero C.
  a.play=nativePlay;items=['first','alternate','third'];effective='first';
  progress.alternate={rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:Date.now()+1000};
  progress.third={rendition_id:'third',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:Date.now()+1000};
  await e.start('book','first');a.currentTime=18;a.dispatchEvent(new Event('timeupdate'));
  const bBefore=writes.filter(w=>w.rendition_id==='alternate').length;
  const cBefore=writes.filter(w=>w.rendition_id==='third').length;
  items=['alternate','third'];effective='alternate';
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');assert.equal(e.state.phase,'paused');
  // Now B is deleted (with stale audio list + 404 on B progress) and C becomes effective.
  items=['third'];effective='third';staleAudioReads=1;progress404For='alternate';
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);await new Promise(setImmediate);
  progress404For=null;
  assert.equal(e.state.rendition?.id,'third');
  assert.equal(e.state.phase,'paused','new unconfirmed replacement C must stay paused');
  assert.equal(a.paused,true);assert.match(e.state.error,/已更换/);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,bBefore,'must not write deleted B');
  assert.equal(writes.filter(w=>w.rendition_id==='third').length,cBefore,'must not overwrite unconfirmed C');
  // Passive events and section switch leave C untouched.
  e.pause();window.dispatchEvent(new Event('pagehide'));
  await e.advance(1);
  assert.equal(writes.filter(w=>w.rendition_id==='third').length,cBefore,'leave/switch from unconfirmed C must not write C');

  // 4. Consecutive media errors during retry of unconfirmed B keep B bound & protected across retry, toggle and play.
  for(const action of ['toggle','play']){
   items=['first','alternate','third'];effective='first';
   progress.alternate={rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:Date.now()+5000+(action==='play'?1000:0)};
   await e.start('book','first');a.currentTime=22;a.dispatchEvent(new Event('timeupdate'));
   const bErrBefore=writes.filter(w=>w.rendition_id==='alternate').length;
   const cErrBefore=writes.filter(w=>w.rendition_id==='third').length;
   items=['alternate','third'];effective='alternate';
   a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
   assert.equal(e.state.rendition?.id,'alternate');assert.equal(e.state.phase,'paused');
   let failLoad=true;
   a.load=()=>{if(a.src&&failLoad){queueMicrotask(()=>a.dispatchEvent(new Event('error')));return;}nativeLoad();};
   effective='third';
   e.retry();await new Promise(setImmediate);await new Promise(setImmediate);await new Promise(setImmediate);
   assert.equal(e.state.phase,'paused');assert.match(e.state.error,/请重试/);
   assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,bErrBefore,'consecutive load errors must not write B');
   assert.equal(writes.filter(w=>w.rendition_id==='third').length,cErrBefore,'consecutive load errors must not write C');
   // Now action reloads bound B cleanly and commits only on play success.
   failLoad=false;a.load=nativeLoad;
   if(action==='toggle')e.toggle();else await e.play();
   await new Promise(setImmediate);await new Promise(setImmediate);
   assert.equal(e.state.rendition?.id,'alternate',`${action} after failed substitution retry keeps bound B`);
   assert.equal(e.state.phase,'playing');assert.equal(e.state.error,'');
   assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,bErrBefore+1);
   assert.equal(writes.at(-1).completed,false);
  }

  // 5. Paused original deletion -> completed B -> retry with rejected play then valid seek confirms B.
  items=['first','alternate','third'];effective='first';
  progress.alternate={rendition_id:'alternate',position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:Date.now()+10000};
  await e.start('book','first');a.currentTime=28;a.dispatchEvent(new Event('timeupdate'));
  const bAfterToggle=writes.filter(w=>w.rendition_id==='alternate').length;
  e.pause();
  items=['alternate','third'];effective='alternate';
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate');assert.match(e.state.error,/已更换/);
  a.play=()=>Promise.reject(Error('denied'));
  e.retry();await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,bAfterToggle);
  e.seek(22);
  assert.equal(writes.filter(w=>w.rendition_id==='alternate').length,bAfterToggle+1);
  assert.equal(writes.at(-1).position_ms,22000);assert.equal(writes.at(-1).completed,false);
 }finally{e.dispose();}
});

test('TTS-20 pending fastSeek 42.5->12 followed immediately by error restores 12 across auto-recovery, retry, toggle and play',async()=>{
 const writes=[];
 const server={
  first:{rendition_id:'first',position_ms:40000,duration_ms:60000,completed:false,client_ts_ms:10},
  alternate:{rendition_id:'alternate',position_ms:40000,duration_ms:60000,completed:false,client_ts_ms:10},
 };
 const {engine:e,audio:a}=fixture((p,o)=>{
  if(p!=='/playback/progress')return;
  if(o.method){const v=JSON.parse(o.body);writes.push(v);server[v.rendition_id]=v;return Promise.resolve();}
  const item=server[o.query.rendition_ids];
  return {items:item?[item]:[]};
 });
 try{
  a.fastSeek=()=>{};
  // 1. Default rendition active fastSeek 42.5 -> 12, immediate error before seeked -> auto-recovery restores 12 and rewind floor.
  await e.start('book','first');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  e.seek(12,{fast:true});
  assert.equal(a.currentTime,42.5,'synthetic fastSeek leaves native currentTime unchanged before seeked');
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');
  assert.equal(a.currentTime,12,'auto-recovery after unsettled fastSeek must restore 12, not 42.5');
  e.report('hidden');assert.equal(writes.at(-1).position_ms,12000,'rewind floor must survive unsettled fastSeek error recovery');

  // 2. Pending fastSeek to 0 -> immediate error -> restores 0.
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  await e.start('book','first');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  e.seek(0,{fast:true});
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,0,'auto-recovery after unsettled fastSeek to 0 must restore 0');

  // 3. Explicit rendition pending fastSeek 42.5 -> 12 -> immediate error -> retry(), toggle(), and play() all restore 12.
  for(const action of ['retry','toggle','play']){
   server.alternate={rendition_id:'alternate',position_ms:40000,duration_ms:60000,completed:false,client_ts_ms:10};
   await e.start('book','first','alternate');
   a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
   e.seek(12,{fast:true});
   a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
   // Duplicate error on already-failed element must not overwrite pending fastSeek target with 42.5.
   a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
   assert.equal(e.state.phase,'paused');
   if(action==='retry')e.retry();else if(action==='toggle')e.toggle();else await e.play();
   await new Promise(setImmediate);await new Promise(setImmediate);
   assert.equal(e.state.phase,'playing',`${action} must resume playback`);
   assert.equal(a.currentTime,12,`${action} after unsettled fastSeek error must restore 12`);
   e.report('hidden');assert.equal(writes.at(-1).position_ms,12000,`${action} must preserve 12s rewind floor`);
  }
 }finally{e.dispose();}
});

test('TTS-20 late ended at 42.5/60 after same-element recovery is ignored while genuine and non-native terminal ended still advance',async()=>{
 const writes=[];
 const {engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  // 1a. Same-element recovery at 42.5/60 without sleep timer: late ended must NOT write completed or cross-section advance.
  await e.start('book','first');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first');assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,42.5);
  const noSleepWrites=writes.length;
  a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first','late ended at 42.5/60 must not cross-section advance');
  assert.equal(e.state.index,0);
  assert.equal(e.state.phase,'playing','late ended at 42.5/60 must keep playing');
  assert.equal(writes.length,noSleepWrites,'late ended at 42.5/60 must not write completed progress');

  // 1b. Same-element recovery at 42.5/60 with end sleep timer: late ended is ignored, real 60/60 end triggers sleep pause.
  await e.start('book','first');
  e.setSleep('end');
  a.currentTime=42.5;a.dispatchEvent(new Event('timeupdate'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first');assert.equal(e.state.phase,'playing');assert.equal(a.currentTime,42.5);
  const writesBefore=writes.length;
  a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first','late ended at 42.5/60 must not advance section');
  assert.equal(e.state.phase,'playing','late ended at 42.5/60 must keep playing');
  assert.deepEqual(e.state.sleep,{kind:'end',rendition:'first'},'late ended must not consume end sleep timer');
  assert.equal(writes.length,writesBefore,'late ended at 42.5/60 must not write completed progress');

  // Real end at 60/60 still triggers end sleep timer normally.
  a.currentTime=60;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.equal(e.state.sleep,null);
  assert.equal(writes.at(-1).completed,true);assert.equal(writes.at(-1).position_ms,60000);

  // 2. Non-native browser script ended at 60/60 with audio.ended === false (and seeking === true) still completes and auto-advances.
  await e.start('book','first');
  Object.defineProperty(a,'ended',{configurable:true,get:()=>false});
  a.currentTime=42.5;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'first','non-terminal ended with audio.ended=false must be ignored');
  a.currentTime=60;a.seeking=true;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'last','non-native terminal ended at 60/60 must still auto-advance');
  assert.equal(e.state.phase,'playing');
  assert.equal(writes.some(w=>w.rendition_id==='first'&&w.completed&&w.position_ms===60000),true);
  a.seeking=false;

  // 3. Native ended (audio.ended === true even if currentTime is slightly under VBR header duration) still completes and auto-advances.
  await e.start('book','first');
  Object.defineProperty(a,'ended',{configurable:true,get:()=>true});
  a.currentTime=59.2;a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'last','native audio.ended=true must still auto-advance');
  assert.equal(e.state.phase,'playing');

  // 4. Failed media element (explicit rendition error at 60s) must not advance on late ended.
  delete a.ended;
  await e.start('book','first','alternate');
  a.currentTime=60;a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  const failedWrites=writes.length;
  a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
  assert.equal(e.state.rendition?.id,'alternate','errored element must not advance on late ended');
  assert.equal(writes.length,failedWrites,'errored element must not write completed on late ended');
 }finally{e.dispose();}
});

function replacementFixture(){
 const writes=[],failures=[];
 const versions=['first','alternate','third'];
 const progress=new Map(versions.slice(1).map(id=>[id,{rendition_id:id,position_ms:60000,duration_ms:60000,completed:true,client_ts_ms:10}]));
 const {engine:e,audio:a}=fixture((path,opt)=>{
  if(path==='/sections/{id}/audio'&&opt.pathParams.id==='first')return {...view('first'),effective_rendition_id:versions[0],items:versions.map(rendition)};
  if(path!=='/playback/progress')return;
  if(opt.method){
   const update=JSON.parse(opt.body);writes.push(update);progress.set(update.rendition_id,update);
   return Promise.resolve();
  }
  const id=opt.query.rendition_ids;
  if(id==='alternate'&&failures.length)return Promise.reject(failures.shift());
  return {items:progress.has(id)?[progress.get(id)]:[]};
 });
 return {e,a,versions,writes,failures};
}

for(const failure of ['network','404','metadata'])test('TTS-20 interleaving unseen substitution after '+failure,async()=>{
 const {e,a,versions,writes,failures}=replacementFixture();
 try{
  await e.start('book','first');versions.shift();
  const load=a.load.bind(a);
  if(failure==='metadata')a.load=()=>{if(a.src)a.dispatchEvent(new Event('error'));};
  else failures.push(failure==='404'?new ApiError('http','missing',404):Error('offline'));
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.doesNotMatch(e.state.error,/已更换/);
  if(failure!=='metadata')assert.equal(e.state.rendition,null);
  a.load=load;
  if(failure==='metadata'){
   a.dispatchEvent(new Event('loadedmetadata'));e.seek(22);
   assert.doesNotMatch(e.state.error,/已更换/);assert.equal(writes.length,0);
  }
  if(failure==='404'){
   failures.push(new ApiError('http','missing',404),Error('offline'));
   e.retry();await new Promise(setImmediate);
   assert.equal(e.state.rendition,null);
   e.toggle();
  }else e.retry();
  await new Promise(setImmediate);
  assert.equal(e.state.rendition.id,'alternate');assert.match(e.state.error,/已更换/);
  assert.equal(a.paused,true);assert.equal(writes.length,0);
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'playing');assert.equal(writes.length,1);
 }finally{e.dispose();}
});

for(const action of ['retry','toggle','fault','removed'])test('TTS-20 interleaving rejected substitution seek then '+action,async()=>{
 const {e,a,versions,writes}=replacementFixture();
 try{
  await e.start('book','first');versions.shift();
  a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.match(e.state.error,/已更换/);
  const play=a.play.bind(a);
  a.play=async()=>{throw Error('denied');};
  e.retry();await new Promise(setImmediate);
  assert.equal(e.state.phase,'paused');assert.ok(e.state.error);
  e.seek(22);assert.equal(writes.at(-1).position_ms,22000);
  if(action==='toggle'){e.toggle();await new Promise(setImmediate);}
  if(action==='removed')versions.shift();
  else if(action!=='retry')versions.reverse();
  if(action==='fault'){
   a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
   assert.equal(e.state.rendition.id,'alternate');assert.equal(a.currentTime,22);assert.equal(a.paused,true);
  }
  a.play=play;e.retry();await new Promise(setImmediate);
  assert.equal(writes.some(w=>w.rendition_id==='third'),false);
  if(action==='removed'){
   assert.equal(e.state.phase,'paused');assert.match(e.state.error,/已更换/);
  }else{
   assert.equal(e.state.rendition.id,'alternate');assert.equal(a.currentTime,22);assert.equal(e.state.phase,'playing');
  }
 }finally{e.dispose();}
});

test('TTS-20 interleaving fast seek timeout preserves target through error and fences late settlement',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});
 const writes=[],{engine:e,audio:a}=fixture((p,o)=>p==='/playback/progress'&&o.method?(writes.push(JSON.parse(o.body)),Promise.resolve()):undefined);
 try{
  await e.start('book','first');a.currentTime=42.5;a.fastSeek=()=>{a.seeking=true;};
  e.seek(12,{fast:true});t.mock.timers.tick(1501);assert.equal(e.state.position,42.5);
  a.dataset.rendition='old';a.dispatchEvent(new Event('error'));a.dataset.rendition='first';
  for(const event of ['abort','emptied','seeked'])a.dispatchEvent(new Event(event));
  a.dispatchEvent(new Event('timeupdate'));a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(a.currentTime,12);assert.equal(e.state.phase,'playing');
  a.seeking=false;a.dispatchEvent(new Event('seeked'));e.report('hidden');assert.equal(writes.at(-1).position_ms,12000);
  e.seek(8,{fast:true});t.mock.timers.tick(1501);e.seek(20);a.seeking=false;a.dispatchEvent(new Event('seeked'));
  a.dispatchEvent(new Event('error'));e.retry();await new Promise(setImmediate);assert.equal(a.currentTime,20);
 }finally{e.dispose();}
});

for(const cause of ['native','sleep','sleepWithoutPause','fault','stale','advance'])test('TTS-20 interleaving pause before error '+cause,async()=>{
 const {engine:e,audio:a}=fixture();
 try{
  await e.start('book','first');a.currentTime=42.5;
  const sleep=cause.startsWith('sleep');
  if(sleep)e.setSleep('end');
  if(sleep||cause==='advance')a.currentTime=60;
  if(cause==='fault')a.error={code:3};
  if(cause==='stale')a.dispatchEvent(new Event('pause'));else if(cause!=='sleepWithoutPause')a.pause();
  if(a.ended){a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);}
  if(cause==='advance'){assert.equal(e.state.rendition.id,'last');assert.equal(e.state.phase,'playing');return;}
  a.error=null;a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  const stopped=cause==='native'||sleep;
  assert.equal(e.state.phase,stopped?'paused':'playing');assert.equal(a.paused,stopped);
  assert.equal(e.state.rendition.id,'first');assert.equal(e.state.sleep,null);
  if(!sleep)assert.equal(a.currentTime,42.5);
  else{
   a.dispatchEvent(new Event('ended'));await new Promise(setImmediate);
   assert.equal(e.state.rendition.id,'first');assert.equal(e.state.phase,'paused');
  }
 }finally{e.dispose();}
});

test('TTS-20 interleaving native pause during prepared play cancels the pending success and later autoplay',async()=>{
 const {engine:e,audio:a}=fixture();
 try{
  await e.prepare('book','first');
  const play=a.play.bind(a);
  let resolve;
  a.play=()=>{void play();return new Promise(done=>{resolve=done;});};
  const attempt=e.play();a.pause();resolve();await attempt;
  assert.equal(e.state.phase,'ready');assert.equal(a.paused,true);
  a.play=play;a.dispatchEvent(new Event('error'));await new Promise(setImmediate);
  assert.equal(e.state.phase,'ready');assert.equal(a.paused,true);
 }finally{e.dispose();}
});
