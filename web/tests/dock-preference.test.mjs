import {test} from 'node:test';
import assert from 'node:assert/strict';

test('device dock preference persists and the latest in-memory choice wins after a failed write',async()=>{
 let stored='false',failRead=false,failWrite=false;
 globalThis.localStorage={getItem:()=>{if(failRead)throw Error('restricted');return stored;},setItem:(_key,value)=>{if(failWrite)throw Error('quota');stored=value;}};
 const {readDockMinimized,saveDockMinimized}=await import('../src/features/player/dock-preference.ts');
 assert.equal(readDockMinimized(),false);
 saveDockMinimized(true);assert.equal(stored,'true');assert.equal(readDockMinimized(),true);
 failWrite=true;saveDockMinimized(false);assert.equal(stored,'true');assert.equal(readDockMinimized(),false);
 failRead=true;assert.equal(readDockMinimized(),false);saveDockMinimized(true);assert.equal(readDockMinimized(),true);
 failRead=false;failWrite=false;saveDockMinimized(false);assert.equal(stored,'false');assert.equal(readDockMinimized(),false);
 // Working storage is re-read normally, including a change from another tab.
 stored='true';assert.equal(readDockMinimized(),true);
 delete globalThis.localStorage;
});
