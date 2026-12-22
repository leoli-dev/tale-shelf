import {test} from 'node:test';
import assert from 'node:assert/strict';
import {ProgressReporter} from '../src/features/player/progress-reporter.ts';
const position={rendition_id:'synthetic',position_ms:100,duration_ms:1000,completed:false};
test('ten-second throttle; every explicit trigger; strictly newer timestamps even at same or earlier wall time',()=>{let now=10000;const calls=[];const r=new ProgressReporter(async(p,k)=>calls.push([p,k]),()=>now);r.report(position,'tick');now=19999;r.report(position,'tick');assert.equal(calls.length,1);now=20000;r.report(position,'tick');for(const reason of ['pause','seek','switch','hidden','pagehide','ended'])r.report({...position,completed:reason==='ended'},reason);assert.equal(calls.length,8);assert.deepEqual(calls.map(c=>c[1]),[false,false,false,false,false,true,true,false]);assert.equal(calls.at(-1)[0].completed,true);for(let i=1;i<calls.length;i++)assert.ok(calls[i][0].client_ts_ms>calls[i-1][0].client_ts_ms);now=1;r.report(position,'pause');assert.ok(calls.at(-1)[0].client_ts_ms>calls.at(-2)[0].client_ts_ms);r.stop();r.report(position,'pause');assert.equal(calls.length,9);});
test('a rejected old scope report cannot surface feedback after disposal',async()=>{let reject,errors=0;const r=new ProgressReporter(()=>new Promise((_,r)=>reject=r),()=>1,()=>errors++);r.report(position,'pause');r.stop();reject(Error('offline'));await Promise.resolve();await Promise.resolve();assert.equal(errors,0);});
test('read fence retains a pending checkpoint when its acknowledgement arrives before the stale read',async()=>{
 let acknowledge;const r=new ProgressReporter(()=>new Promise(resolve=>acknowledge=resolve),()=>100);
 r.report({...position,position_ms:400},'seek');const fence=r.fence('synthetic');acknowledge();await Promise.resolve();
 assert.equal(r.reconcile('synthetic',{...position,position_ms:100,completed:false,client_ts_ms:99},fence).position_ms,400);
 assert.equal(r.reconcile('synthetic',{...position,position_ms:50,completed:false,client_ts_ms:101},r.fence('synthetic')).position_ms,50,'a fresh post-ack read can reflect another client');r.stop();
});
test('late older acknowledgements never clear a newer pending checkpoint; stop clears session data',async()=>{
 const acknowledgements=[];const r=new ProgressReporter(()=>new Promise(resolve=>acknowledgements.push(resolve)),()=>100);
 r.report({...position,position_ms:300},'seek');r.report({...position,position_ms:400},'seek');acknowledgements[0]();await Promise.resolve();
 assert.equal(r.local('synthetic').position_ms,400);r.stop();acknowledgements[1]();await Promise.resolve();assert.equal(r.local('synthetic'),undefined);
});
test('acknowledged checkpoints survive older reads; authoritative server wins equal and newer timestamps',async()=>{
 const r=new ProgressReporter(async()=>{},()=>100);r.report({...position,position_ms:400},'seek');await Promise.resolve();
 assert.equal(r.reconcile('synthetic',{...position,position_ms:100,client_ts_ms:99},r.fence('synthetic')).position_ms,400);
 assert.equal(r.reconcile('synthetic',{...position,position_ms:200,client_ts_ms:100},r.fence('synthetic')).position_ms,200,'server owns ties');
 assert.equal(r.reconcile('synthetic',{...position,position_ms:500,client_ts_ms:200},r.fence('synthetic')).position_ms,500);
 r.report({...position,position_ms:10},'seek');assert.equal(r.checkpoint('synthetic').position_ms,500,'a lower-timestamp write cannot replace a known newer peer');r.stop();
});
test('a server checkpoint is retained even before any local write',()=>{
 const r=new ProgressReporter(async()=>{},()=>100);const fence=r.fence('synthetic');
 assert.equal(r.reconcile('synthetic',{...position,position_ms:500,client_ts_ms:20},fence).position_ms,500);
 assert.equal(r.reconcile('synthetic',{...position,position_ms:100,client_ts_ms:10},fence).position_ms,500);
 assert.equal(r.reconcile('synthetic',undefined,fence).position_ms,500);r.stop();assert.equal(r.checkpoint('synthetic'),undefined);
});
