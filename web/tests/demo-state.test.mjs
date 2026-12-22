import {test} from 'node:test';
import assert from 'node:assert/strict';
import {acceptDemoSnapshot,createModelDemoState,pendingDemoProvenance,createDemoGenerationState,nextDemoSequence} from '../src/features/tts/demo-state.ts';

const clip=(id,status='pending')=>({id,model_id:'model',voice_key:'voice',status,duration_ms:status==='ready'?1000:null,error_message:null,file_url:status==='ready'?`/api/v1/tts/demos/${id}/file`:null});
const model=(demo,extra={})=>({id:'model',enabled:true,present:true,voice:'voice',options:1,model_demo:demo,...extra});
const state=()=>createModelDemoState(m=>JSON.stringify([m.id,m.voice,m.options]));

test('equivalent refresh and same pending clip preserve owner; every replacement revokes synchronously',()=>{
 const accepted=state(),pending=clip('first');accepted.publish([model(pending)]);
 const owner=accepted.scope('model');let stops=0;owner.own(()=>stops++);
 accepted.publish([model({...pending})]);assert.equal(accepted.scope('model'),owner);assert.equal(stops,0);
 accepted.publish([model(clip('second'))]);assert.equal(owner.current(),false);assert.equal(stops,1);
 assert.notEqual(accepted.scope('model'),owner);
});

test('accepted terminal snapshots survive late pending while genuine failures and new generations publish',()=>{
 const accepted=state(),pending=clip('first'),ready=clip('first','ready');
 accepted.publish([model(pending)]);const owner=accepted.scope('model');
 accepted.publish([model(ready)]);accepted.publish([model(pending)]);
 assert.equal(accepted.models[0].model_demo,ready);assert.equal(accepted.scope('model'),owner);
 const failed={...clip('first','failed'),error_message:'Source returned invalid audio'};accepted.publish([model(failed)]);
 assert.equal(accepted.models[0].model_demo,failed);
 accepted.publish([model(pending)]);
 assert.equal(accepted.models[0].model_demo,failed);
 assert.equal(accepted.models[0].model_demo.error_message,'Source returned invalid audio');
 assert.equal(accepted.scope('model'),owner);
 accepted.publish([model(clip('second'))]);assert.equal(accepted.models[0].model_demo.status,'pending');
 assert.equal(owner.current(),false);
 assert.equal(acceptDemoSnapshot(failed,pending),failed);
 assert.equal(acceptDemoSnapshot(pending,failed),failed);
 for(const status of ['pending','ready','failed']){
  const replacement=clip('replacement',status);
  assert.equal(acceptDemoSnapshot(failed,replacement),replacement);
  assert.equal(acceptDemoSnapshot(ready,replacement),replacement);
 }
});

for(const change of [{voice:'other'},{options:2},{enabled:false},{present:false}])test(`model change ${JSON.stringify(change)} revokes before publication returns`,()=>{
 const accepted=state();accepted.publish([model(clip('first'))]);const owner=accepted.scope('model');
 let revoked=false;owner.own(()=>revoked=true);accepted.publish([model(clip('first'),change)]);
 assert.equal(revoked,true);assert.equal(owner.current(),false);
});

test('removal and disposal revoke reservations',()=>{
 const accepted=state();accepted.publish([model(clip('first'))]);const first=accepted.scope('model');
 accepted.publish([]);assert.equal(first.current(),false);
 accepted.publish([model(clip('second'))]);const second=accepted.scope('model');accepted.dispose();assert.equal(second.current(),false);
});

test('pending provenance is scoped to the clip ID, including replacement while blocked',()=>{
 let p={id:null,observed:false};
 p=pendingDemoProvenance(p,'first',true,true,false);assert.equal(p.observed,false);
 p=pendingDemoProvenance(p,'first',true,false,false);assert.equal(p.observed,true);
 p=pendingDemoProvenance(p,'first',true,true,false);assert.equal(p.observed,true);
 p=pendingDemoProvenance(p,'replacement',true,true,false);assert.equal(p.observed,false);
 p=pendingDemoProvenance(p,null,false,true,false);assert.equal(p.observed,false);
 p=pendingDemoProvenance(p,'requested',true,true,true);assert.equal(p.observed,true);
 p=pendingDemoProvenance(p,'requested',false,true,false);assert.equal(p.observed,false);
});

test('Generate late POST and failure cannot replace newer catalog IDs after repeated snapshots',()=>{
 const s=createDemoGenerationState(clip('old','ready')),post=s.capture();
 s.observe(clip('new','pending'));s.observe(clip('new','ready'));
 const current=s.capture();s.observe({...clip('new','ready')});
 assert.equal(s.current(current),true);assert.equal(s.current(post),false);
 assert.equal(s.publish(post,clip('old','ready')),null);assert.equal(s.value.id,'new');
 assert.equal(s.publish(post,clip('old','failed')),null);
});
test('Generate legitimate retry wins over unchanged or retired catalog snapshots in either arrival order',()=>{
 const s=createDemoGenerationState(clip('old','failed')),oldRead=nextDemoSequence(),request=s.capture(true);
 assert.equal(s.publish(request,clip('owned','ready')).id,'owned');
 assert.equal(s.current(request),true);
 assert.equal(s.observe(clip('old','failed'),oldRead).changed,false);
 assert.equal(s.observe(clip('old','ready'),oldRead).changed,false);
 assert.equal(s.value.id,'owned');assert.equal(s.current(request),true);
 s.observe(clip('owned','ready'));const active=s.capture();
 s.observe(clip('old','failed'),oldRead);assert.equal(s.current(active),true);
 const coalesced=createDemoGenerationState(clip('previous','failed')),intent=coalesced.capture();
 coalesced.observe(clip('requested','pending'));
 assert.equal(coalesced.publish(intent,clip('requested','ready')).status,'ready');
});
test('Generate authoritative failed transitions preserve their details against old poll and POST completions',()=>{
 const s=createDemoGenerationState(clip('a')),poll=s.capture();
 const failed={...clip('a','failed'),error_message:'authoritative failure'};s.observe(failed);
 assert.equal(s.current(poll),false);assert.equal(s.publish(poll,clip('a','ready')),null);
 assert.equal(s.publish(poll,clip('a')),null);assert.equal(s.value.error_message,'authoritative failure');
 const ready=createDemoGenerationState(clip('a')),old=ready.capture();ready.observe(clip('a','ready'));
 assert.equal(ready.publish(old,clip('a','failed')),null);assert.equal(ready.value.status,'ready');
});
test('Generate same-generation snapshots compare semantic fields, not object property ordering',()=>{
 const c=clip('a','ready'),s=createDemoGenerationState(c),token=s.capture();
 const reordered=Object.fromEntries(Object.entries(c).reverse());
 assert.equal(s.observe(reordered).changed,false);assert.equal(s.current(token),true);
});

test('catalog issue order rejects an unseen B after requested C and allows fresh C and later replacements',()=>{
 const s=createDemoGenerationState(clip('a','ready')),readB=nextDemoSequence(),post=s.capture(true);
 s.publish(post,clip('c','ready'),true);
 assert.equal(s.observe(clip('b','ready'),readB).changed,false);assert.equal(s.value.id,'c');
 s.observe(clip('c','ready'),nextDemoSequence());assert.equal(s.value.id,'c');
 s.observe(clip('b','ready'),nextDemoSequence());assert.equal(s.value.id,'b');
 s.observe(clip('c','ready'),nextDemoSequence());assert.equal(s.value.id,'c');
});
test('identical pending polls do not fence a slower legitimate catalog replacement forever',()=>{
 const s=createDemoGenerationState(clip('a')),readB=nextDemoSequence();
 for(let i=0;i<8;i++)s.publish(s.capture(),{...clip('a')});
 assert.equal(s.observe(clip('b'),readB).changed,true);assert.equal(s.value.id,'b');
 const oldPoll=s.capture(),retry=s.capture(true);
 assert.equal(s.current(oldPoll),false);assert.equal(s.current(retry),true);
 assert.equal(s.publish(oldPoll,clip('old-poll','ready')),null);
 assert.equal(s.value.id,'b');
});

test('one shared Retry fences sibling dispatch and old results, notifying on unchanged pending settlement',()=>{
 const s=createDemoGenerationState(clip('a')),events=[];s.subscribe(kind=>events.push([kind,s.retrying]));
 const old=s.capture(),owner=Symbol(),request=s.beginRetry(owner,()=>{});
 assert.ok(request);assert.equal(s.retrying,true);assert.equal(s.beginRetry(Symbol(),()=>{}),null);
 assert.equal(s.current(old),false);assert.equal(s.publish(old,clip('a','failed')),null);
 assert.equal(s.publish(request.token,clip('a'),true).status,'pending');
 s.finishRetry(request);assert.equal(s.retrying,false);assert.deepEqual(events,[['retry',true],['retry',false]]);
 assert.equal(s.current(old),false);assert.equal(s.current(s.capture()),true);
});
test('Retry cancellation, failure settlement and preemption release only their own reservation',()=>{
 const s=createDemoGenerationState(clip('a'));let aborts=0;
 const unmounted=s.beginRetry(Symbol(),()=>aborts++);s.cancelRetry(unmounted);
 assert.equal(aborts,1);assert.equal(s.retrying,false);assert.equal(s.current(unmounted.token),false);
 assert.equal(s.publish(unmounted.token,clip('a','ready'),true),null);
 const failed=s.beginRetry(Symbol(),()=>{});s.finishRetry(failed);assert.equal(s.retrying,false);
 const preempted=s.beginRetry(Symbol(),()=>aborts++);s.observe(clip('b','ready'));
 assert.equal(s.retrying,false);assert.equal(s.publish(preempted.token,clip('a','ready'),true),null);
 const newer=s.beginRetry(Symbol(),()=>{});s.finishRetry(preempted);s.cancelRetry(preempted);
 assert.equal(s.retrying,true);assert.equal(s.current(newer.token),true);
 s.finishRetry(newer);assert.equal(s.retrying,false);
 const distinct=createDemoGenerationState(clip('other'));const a=s.beginRetry(Symbol(),()=>{}),b=distinct.beginRetry(Symbol(),()=>{});
 assert.ok(a);assert.ok(b);s.finishRetry(a);assert.equal(distinct.retrying,true);distinct.finishRetry(b);
});
