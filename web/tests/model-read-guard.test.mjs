import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createModelReadGuard} from '../src/features/tts/model-read-guard.ts';
test('held refresh/initial metadata cannot revert a successful model save',()=>{
 const guard=createModelReadGuard(),held=guard.begin();
 guard.saved();assert.equal(guard.accepts(held),false);
 const afterSave=guard.begin();assert.equal(guard.accepts(afterSave),true);
});
test('reverse read completion keeps the newest metadata and excludes a later save',()=>{
 const guard=createModelReadGuard(),older=guard.begin(),newer=guard.begin();
 assert.equal(guard.accepts(newer),true);assert.equal(guard.accepts(older),false);
 guard.saved();assert.equal(guard.accepts(newer),false);
});
test('metadata applied before a save allows that save and subsequent reads',()=>{
 const guard=createModelReadGuard(),beforeSave=guard.begin();
 assert.equal(guard.accepts(beforeSave),true);guard.saved();
 assert.equal(guard.accepts(beforeSave),false);assert.equal(guard.accepts(guard.begin()),true);
});
