import test from 'node:test';
import assert from 'node:assert/strict';
import {acousticView,comparisonCopy} from '../src/features/tts/acoustics.ts';
const report={duration_ms:12000,voiced_percent:0,comparisons:0,reference_comparisons:0,mode:'windows',reference:'unavailable',events:[],truncated:false};
test('silent audio and missing boundaries never imply a voice match',()=>{
 assert.match(comparisonCopy(acousticView(report)),/滑动窗口.*语音不足/);
 assert.match(comparisonCopy(acousticView({...report,mode:'chunks',comparisons:2})),/合成分块.*2 组/);
});
test('only known categories and bounded spans can render',()=>{
 const event={kind:'high_tone',start_ms:450,end_ms:750};
 assert.equal(acousticView({...report,events:[event]}).events.length,1);
 for(const bad of [{kind:'unknown'},{start_ms:-1},{end_ms:450},{end_ms:12001}]){
  assert.throws(()=>acousticView({...report,events:[{...event,...bad}]}));
 }
 assert.throws(()=>acousticView({...report,events:Array(33).fill(event)}));
});
