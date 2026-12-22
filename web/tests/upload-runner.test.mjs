const configured=new WeakMap();function bind(runner,api,actor){runner.configure(api,actor);configured.set(runner,runner.scope(api));}
import test from 'node:test';
import assert from 'node:assert/strict';
import { UploadRunner,resumeMatches } from '../src/features/import/upload-runner.ts';
import { ApiError } from '../src/api/client.ts';
import { ResumeSelection } from '../src/features/import/resume-selection.ts';
const file=idx=>({idx,chapter_idx:0,position:idx,rel_path:`${idx}.txt`,title:String(idx),byte_size:1,sha256:'a'.repeat(64),status:'pending',encoding:null,char_count:null,error_code:null,candidates:[]});
const value={id:'synthetic',status:'uploading',book_title:'合成书',book_author:'',target_book_id:null,committed_book_id:null,created_at_ms:1,chapters:[{idx:0,title:'章'}],files:Array.from({length:6},(_,i)=>file(i)),counts:{pending:6,ready:0,needs_encoding:0,failed:0}};
const sources=new Map(value.files.map(f=>[f.idx,new File(['a'],`${f.idx}.txt`)]));
async function until(predicate){for(let i=0;i<100;i++){if(predicate())return;await new Promise(r=>setTimeout(r,10));}assert.fail('runner did not settle');}
test('application runner uses 3 concurrent uploads, deduplicates and drops selected bytes on account replacement',async()=>{
 const runner=new UploadRunner();let inFlight=0,peak=0;const releases=[];const signals=[];
 const api={request:async(path,options)=>{if(path==='/imports/{id}')return value;inFlight++;peak=Math.max(peak,inFlight);signals.push(options.signal);await new Promise(resolve=>releases.push(resolve));inFlight--;return {...file(Number(options.pathParams.idx)),status:'ready',encoding:'utf-8',char_count:1};}};
 bind(runner,api,'first');runner.start(value,sources,configured.get(runner));runner.start(value,sources,configured.get(runner));assert.equal(releases.length,3);assert.equal(peak,3);
 bind(runner,{request:async()=>value},'second');assert.ok(signals.every(s=>s.aborted));for(const release of releases)release();await new Promise(r=>setTimeout(r,10));assert.equal(releases.length,3);assert.equal(runner.getSnapshot().active,0);assert.equal(runner.getSnapshot().imports.size,0);
});
test('runner retries transient failures three times and does not retry content validation',async()=>{
 const runner=new UploadRunner();let attempts=0;bind(runner,{request:async path=>{if(path==='/imports/{id}')return {...value,files:[file(0)],counts:{pending:1,ready:0,needs_encoding:0,failed:0}};attempts++;throw new ApiError('http','合成失败',503);}},'first');runner.start({...value,files:[file(0)]},sources,configured.get(runner));await new Promise(r=>setTimeout(r,1900));assert.equal(attempts,4);assert.equal(runner.getSnapshot().active,0);assert.equal(runner.getSnapshot().errors.size,1);
 runner.reset();attempts=0;bind(runner,{request:async path=>{if(path==='/imports/{id}')return value;attempts++;throw new ApiError('http','内容与选择的文件不一致',422);}},'first');runner.start({...value,files:[file(0)]},sources,configured.get(runner));await until(()=>runner.getSnapshot().active===0);assert.equal(attempts,1);runner.reset();
});
test('resume requires relative path, exact byte size and SHA-256, skips ready files',()=>{
 const current={...value,files:[{...file(0),status:'ready'},file(1),file(2),file(3)]};
 const plan={book_title:'书',skipped:[],chapters:[{title:'章',path:'',files:[{rel_path:'1.txt',byte_size:1,sha256:'a'.repeat(64),source:sources.get(1)},{rel_path:'2.txt',byte_size:2,sha256:'a'.repeat(64),source:sources.get(2)},{rel_path:'3.txt',byte_size:1,sha256:'b'.repeat(64),source:sources.get(3)}]}]};
 const result=resumeMatches(current,plan);assert.deepEqual([...result.matches.keys()],[1]);assert.deepEqual(result.mismatches.map(f=>f.idx),[2,3]);
});
test('an uploaded file awaiting encoding uses its retained raw bytes instead of uploading again',()=>{
 const runner=new UploadRunner();let calls=0;bind(runner,{request:async()=>{calls++;throw Error('unexpected upload');}},'first');runner.start({...value,files:[{...file(0),status:'needs_encoding'}]},sources,configured.get(runner));assert.equal(calls,0);assert.equal(runner.getSnapshot().active,0);runner.reset();
});
test('a same-owner session recheck rebinds the client without cancelling application uploads',async()=>{
 const runner=new UploadRunner();const releases=[],signals=[];const api={request:async(path,options)=>{if(path==='/imports/{id}')return value;signals.push(options.signal);await new Promise(resolve=>releases.push(resolve));return {...file(Number(options.pathParams.idx)),status:'ready',encoding:'utf-8',char_count:1};}};
 bind(runner,api,'first');runner.start(value,sources,configured.get(runner));const rebound={request:api.request};bind(runner,rebound,'first');assert.equal(runner.current(rebound),true);assert.equal(runner.getSnapshot().active,3);assert.ok(signals.every(s=>!s.aborted));runner.reset();for(const release of releases)release();await new Promise(r=>setTimeout(r,0));
});
test('late folder preparation cannot publish a prior owner title or bytes after replacement, reset or unmount',async()=>{
 for(const cancel of ['owner','reset','unmount','reselect']){
  const runner=new UploadRunner();let puts=0;const api={request:async()=>{puts++;return value;}};bind(runner,api,'first');const selection=new ResumeSelection(runner);let release;const hashed={book_title:'旧账号私有书',skipped:[],chapters:[{title:'章',path:'',files:[{rel_path:'0.txt',byte_size:1,sha256:'a'.repeat(64),source:sources.get(0)}]}]};
  const pending=selection.prepare({...value,book_title:'旧账号私有书'},[],api,()=>new Promise(r=>release=r));
  if(cancel==='owner')bind(runner,api,'second');if(cancel==='reset')runner.reset();if(cancel==='unmount')selection.cancel();if(cancel==='reselect')await selection.prepare(value,[],api,async()=>({...hashed,chapters:[]}));
  release(hashed);assert.equal(await pending,false);assert.equal(puts,0);assert.ok([...runner.getSnapshot().imports.values()].every(i=>i.book_title!=='旧账号私有书'));runner.reset();
 }
});
test('row and bulk uploads share confirmation, and replacement matching invalidates old sources',async()=>{
 const runner=new UploadRunner();let puts=0;const api={request:async(path)=>{if(path==='/imports/{id}')return value;puts++;return {...file(0),status:'ready',encoding:'utf-8',char_count:1};}};bind(runner,api,'first');const selection=new ResumeSelection(runner);const plan={book_title:'书',skipped:[],chapters:[{title:'章',path:'',files:[{rel_path:'0.txt',byte_size:1,sha256:'a'.repeat(64),source:sources.get(0)}]}]};await selection.prepare(value,[],api,async()=>plan);assert.equal(selection.awaitingConfirmation,true);assert.equal(selection.canSend(0),false);assert.equal(selection.send(value,0),false);assert.equal(puts,0);selection.confirm(value);await until(()=>runner.getSnapshot().active===0);assert.equal(puts,1);
 let release;const pending=selection.prepare(value,[],api,()=>new Promise(r=>release=r));assert.equal(selection.matches.size,0);assert.equal(selection.canSend(0),false);selection.cancel();release(plan);assert.equal(await pending,false);runner.reset();
});
test('an older read cannot overwrite a later mutation or later read',async()=>{
 const runner=new UploadRunner();const releases=[];const api={request:async()=>new Promise(r=>releases.push(r))};bind(runner,api,'first');const scope=configured.get(runner);const first=runner.refresh(value.id,scope);const second=runner.refresh(value.id,scope);releases[1]({...value,book_title:'较新'});await second;releases[0](value);await first;assert.equal(runner.getSnapshot().imports.get(value.id).book_title,'较新');const old=runner.refresh(value.id,scope);runner.set({...value,status:'committed'},scope);releases[2](value);await old;assert.equal(runner.getSnapshot().imports.get(value.id).status,'committed');assert.equal(runner.start(value,new Map([[0,new File(['x'],'0.txt')]]),scope),false);runner.reset();
});
