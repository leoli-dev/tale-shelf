import {test} from 'node:test';
import assert from 'node:assert/strict';
import {ApiError} from '../src/api/client.ts';
import {readSnapshot} from '../src/features/history/snapshot.ts';
import {readReaderSnapshot,readerReplacement,clearReaderRecovery,hasReaderRecovery} from '../src/features/reading/reader-route.ts';
const target={bookId:'b',chapterId:'a',id:'s'};
function fixture({moveDuringText=false,alwaysMove=false,foreign=false,removed=false}={}){
 let chapter='a',texts=0;
 const body='保存的正文。';
 const api={request:async path=>{
  if(path==='/sections/{id}'){
   if(removed)throw new ApiError('http','找不到',404);
   return {id:'s',title:'节',book_id:foreign?'foreign':'b',book_title:'书',chapter_id:chapter,chapter_title:'章'+chapter,version:1,position:0,current_revision:{id:'current',number:2,char_count:4},prev:null,next:null};
  }
  if(path==='/books/{id}')return {id:'b',title:'书',author:'',version:1,chapters:['a','b'].map(id=>({id,title:'章'+id,version:1,sections:id===chapter?[{id:'s',title:'节',version:1,position:0,revision_number:2,char_count:4}]:[]}))};
  if(path==='/sections/{id}/text'){texts++;if(alwaysMove||moveDuringText&&texts===1)chapter=chapter==='a'?'b':'a';return {text:body,revision_id:'saved',number:1,char_count:Array.from(body).length};}
  throw Error(path);
 }};
 return {api,texts:()=>texts};
}
test('read-only boundary recovers a same-book move after the immutable text read while strict snapshots still reject it',async()=>{
 const strict=fixture({moveDuringText:true});await assert.rejects(readSnapshot(strict.api,target,'saved'),e=>e.status===404);
 const f=fixture({moveDuringText:true}),snapshot=await readReaderSnapshot(f.api,target,'saved');
 assert.equal(snapshot.section.chapter_id,'b');assert.equal(snapshot.section.book_id,'b');assert.equal(snapshot.body.revision_id,'saved');assert.equal(snapshot.body.text,'保存的正文。');
 const search='?revision=saved&offset=5&bookmark=1&context=%E4%B9%A6';
 const replacement=readerReplacement({taleshelfPosition:7,other:'kept'},target,snapshot.section.chapter_id,search);
 assert.equal(replacement.url,'/books/b/chapters/b/sections/s'+search);assert.equal(replacement.state.taleshelfPosition,7);assert.equal(replacement.state.other,'kept');
});
test('removed or foreign targets retain not-found and continuous moves are bounded',async()=>{
 for(const options of [{removed:true},{foreign:true}])await assert.rejects(readReaderSnapshot(fixture(options).api,target,'saved'),e=>e.status===404);
 const moving=fixture({alwaysMove:true});await assert.rejects(readReaderSnapshot(moving.api,target,'saved'),/持续变化/);assert.equal(moving.texts(),3);
});
test('canonical replacements are bounded across route remounts, scoped per book/section and cleared after success',()=>{
 let state={taleshelfPosition:4};
 for(let n=0;n<3;n++)state=readerReplacement(state,target,'b','?revision=saved&offset=5').state;
 assert.throws(()=>readerReplacement(state,target,'b',''),/持续变化/);assert.equal(hasReaderRecovery(state),true);
 const cleared=clearReaderRecovery(state);assert.equal(hasReaderRecovery(cleared),false);assert.equal(cleared.taleshelfPosition,4);
 assert.ok(readerReplacement(state,{...target,id:'different'},'b',''));
 assert.equal(readerReplacement(state,target,'a','?offset=5'),null);
});
