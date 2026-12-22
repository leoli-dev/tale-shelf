import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {audioTimingsView, revisionIndex} from '../src/features/reading/word-timings.ts';
import {cueAt, paragraphCue} from '../src/features/reading/read-along-data.ts';
const text='中😀Á\n  尾文。\n';
const index=revisionIndex(text);
const headers=new Headers({'x-rendition-id':'a','x-revision-id':'r','x-current-revision-id':'r','x-section-id':'s','x-alignment-status':'done'});
const payload={version:1,granularity:'word',chunks:[{range:[0,text.length],start:0,end:4}],words:[{range:[0,1],start:.1,end:.2},{range:[1,3],start:.2,end:.3},{range:[3,5],start:.2,end:.2},{range:[8,9],start:2,end:3},{range:[9,10],start:3,end:4}]};
test('UTF-16 revision map preserves exact newlines, whitespace, emoji and combining marks and codepoint anchors',()=>{
 assert.deepEqual(index.paragraphs.map(p=>p.text),['中😀Á','  尾文。','']);
 assert.equal(index.codepointToUtf16[2],3);assert.equal(index.utf16ToCodepoint.has(2),false);
 const value=audioTimingsView(payload,headers,'a',index),words=value.chunks;
 assert.equal(value.quality,'word');assert.equal(cueAt(words,0),-1);
 assert.equal(cueAt(words,200),2,'last lexical tie includes zero-duration unit');
 assert.equal(cueAt(words,99999),4,'last-started unit persists through EOF');
 assert.equal(text.slice(...words[2].range),'Á');
 assert.equal(paragraphCue(words,5,'  尾文。'),3);
 assert.equal(words[3].start_char,7,'bookmark and reading anchors stay codepoints');
});
test('v1 rejects incomplete, invalid, truncated and identity-less payloads without inventing timing',()=>{
 for(const bad of [null,{}, {...payload,version:2},{...payload,words:[]},
  {...payload,chunks:[{range:[0,10],start:0,end:4}]}, {...payload,words:[{range:[2,3],start:0,end:1}]},
  {...payload,words:[{range:[0,1],start:NaN,end:1}]}, {...payload,words:[{range:[0,1],start:1,end:0}]}, {...payload,words:[{range:[0,1],start:1e308,end:1e308}]}])
  assert.throws(()=>audioTimingsView(bad,headers,'a',index));
 assert.throws(()=>audioTimingsView(payload,new Headers(),'a',index));
 assert.throws(()=>audioTimingsView(payload,headers,'other',index));
 assert.throws(()=>audioTimingsView(payload,headers,'a',index,{section:'other',revision:'r',current:'r'}));
 assert.throws(()=>audioTimingsView(payload,headers,'a',index,{section:'s',revision:'other',current:'r'}));
});

test('word paragraph seek uses the source start, while chunks retain whole-block overlap',()=>{
 const text='甲。\n  乙',view=audioTimingsView({version:1,granularity:'word',chunks:[{range:[0,6],start:0,end:2}],words:[{range:[0,5],start:0,end:1},{range:[5,6],start:1,end:2}]},headers,'a',revisionIndex(text));
 assert.equal(paragraphCue(view.chunks,3,'  乙'),1);
 assert.equal(view.chunks[0].range[1],5,'raw ABM identity remains intact');
});

test('actual Worker full windows may bisect a trailing surrogate and words may exist without fallback chunks',()=>{
 const cases=JSON.parse(readFileSync(new URL('../../tests/fixtures/fe-17-producer-edges.json',import.meta.url)));
 assert.equal(cases.length,2);
 for(const {name,text,timings} of cases){
  const index=revisionIndex(text),view=audioTimingsView(timings,headers,'a',index);
  assert.equal(view.quality,'word',name);assert.equal(paragraphCue(view.chunks,0,text),0);
  if(name==='window-split'){
   assert.deepEqual(view.chunks[0].range,[0,4000]);assert.equal(index.floorUtf16(4000),3999);
   assert.equal(text.slice(0,index.floorUtf16(4000)).isWellFormed(),true);
   assert.throws(()=>audioTimingsView({...timings,words:[{range:[4,5],start:0,end:1}]},headers,'a',index),'invalid start still rejects');
  }else{assert.deepEqual(view.fallbackChunks,[]);assert.equal(view.chunks.length,2);}
 }
});

test('all nonempty ABM golden word sidecars preserve Foundation grapheme/normalization gaps',()=>{
 const inputs=JSON.parse(readFileSync(new URL('../../tests/fixtures/alignment/input.json',import.meta.url)));
 const golden=JSON.parse(readFileSync(new URL('../../tests/fixtures/alignment/golden.json',import.meta.url)));
 let count=0;
 for(let i=0;i<inputs.length;i++){
  const source=inputs[i],expected=golden[i],words=expected.spans;
  if(!words?.length||!source.text.length)continue;
  const body={version:1,granularity:'word',chunks:[{range:[0,source.text.length],start:0,end:Math.max(source.duration,...words.map(w=>w.end))}],words};
  let result;try{result=audioTimingsView(body,headers,'a',revisionIndex(source.text));}catch(error){assert.fail(`${source.name}: ${error.message}`);}
  assert.equal(result.quality,'word',source.name);assert.deepEqual(result.chunks.map(w=>w.range),words.map(w=>w.range),source.name);count++;
 }
 assert.ok(count>10);
 const source='A\u200d甲';
 const result=audioTimingsView({version:1,granularity:'word',chunks:[{range:[0,3],start:0,end:1}],words:[{range:[2,3],start:.5,end:1}]},headers,'a',revisionIndex(source));
 assert.equal(source.slice(...result.chunks[0].range),'甲');
});
test('TTS-14b carries the audio completeness verdict from fixed headers only',()=>{
 const base=new Headers({'x-rendition-id':'a','x-revision-id':'r','x-current-revision-id':'r','x-section-id':'s','x-alignment-status':'done'});
 assert.equal(audioTimingsView(payload,base,'a',index).audioIncomplete,undefined);
 const withHeader=(value)=>audioTimingsView(payload,new Headers({...Object.fromEntries(base),'x-audio-incomplete':value}),'a',index);
 assert.equal(withHeader('reject').audioIncomplete,'reject');
 assert.equal(withHeader('warning').audioIncomplete,'warning');
 assert.throws(()=>withHeader('13%'));
});
