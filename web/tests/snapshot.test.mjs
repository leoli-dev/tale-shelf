import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readSnapshot,reconcile,normalizeRevisionText} from '../src/features/history/snapshot.ts';
const target={bookId:'b',chapterId:'c',id:'s'};
function fixture(){
 const revision={id:'r2',number:2,char_count:3};
 const section={id:'s',title:'节',book_id:'b',book_title:'书',chapter_id:'c',chapter_title:'章',position:0,version:2,current_revision:revision,prev:null,next:null};
 const directory={id:'b',title:'书',author:'',version:1,chapters:[{id:'c',title:'章',version:2,sections:[{id:'s',title:'节',version:2,position:0,revision_number:2,char_count:3}]}]};
 const texts={r2:{text:'后😀文',revision_id:'r2',number:2,char_count:3},r1:{text:'原文',revision_id:'r1',number:1,char_count:2}};
 const calls=[];const api={async request(path,options){calls.push({path,...options});if(path==='/books/{id}')return structuredClone(directory);if(path==='/sections/{id}')return structuredClone(section);if(path==='/sections/{id}/text')return texts[options.query.revision_id];if(path==='/sections/{id}/revisions')return{items:[{id:'r2',number:2,origin:'restore',restored_from_number:1}],next_cursor:null};throw Error(path);}};
 return{api,section,directory,texts,calls};
}
test('reader pins text to the checked revision and rejects a deleted containing chapter',async()=>{
 const f=fixture();assert.equal((await readSnapshot(f.api,target)).body.text,'后😀文');assert.equal(f.calls.find(c=>c.path.endsWith('/text')).query.revision_id,'r2');
 f.directory.chapters=[];await assert.rejects(readSnapshot(f.api,target),e=>e.status===404);
});
test('reader retries concurrent directory/revision changes and fails closed without a coherent body',async()=>{
 const f=fixture();f.directory.chapters[0].sections[0].revision_number=1;
 await assert.rejects(readSnapshot(f.api,target),/更新/);assert.equal(f.calls.filter(c=>c.path==='/books/{id}').length,3);
});
test('stable section reads cannot publish pager links inconsistent with the directory snapshot',async()=>{
 const f=fixture();f.directory.chapters[0].sections.push({id:'next',title:'下一节',version:1,position:1,revision_number:1,char_count:1});await assert.rejects(readSnapshot(f.api,target),/更新/);
});
test('uncertain restore checks the submitted content and restore origin, never issues another write',async()=>{
 const f=fixture(),submitted={kind:'restore',baseId:'r1',baseNumber:1,text:'后😀文',sourceId:'source',sourceNumber:1};
 assert.equal((await reconcile(f.api,target,submitted)).state,'saved');
 assert.ok(f.calls.every(c=>!c.method));
 assert.equal((await reconcile(f.api,target,{...submitted,sourceNumber:5})).state,'conflict');
 assert.equal((await reconcile(f.api,target,{...submitted,text:'之后修改的草稿'})).state,'conflict');
});
test('an unchanged base leaves the uncertain write locked and does not replay it',async()=>{
 const f=fixture();const result=await reconcile(f.api,target,{kind:'edit',baseId:'r2',baseNumber:2,text:'草稿'});assert.equal(result.state,'unknown');assert.ok(!f.calls.some(c=>c.path.endsWith('/revisions')));
});
test('reconciliation follows revision cursors to the possible committed revision',async()=>{
 const f=fixture();f.section.version=3;f.section.current_revision={id:'r3',number:3,char_count:1};Object.assign(f.directory.chapters[0].sections[0],{version:3,revision_number:3});f.texts.r3={revision_id:'r3',number:3,char_count:1,text:'新'};
 const request=f.api.request;f.api.request=async(path,options)=>{if(path!=='/sections/{id}/revisions')return request(path,options);f.calls.push({path,...options});return options.query.cursor?{items:[{id:'r2',number:2,origin:'restore',restored_from_number:1}],next_cursor:null}:{items:[{id:'r3',number:3,origin:'edit',restored_from_number:null}],next_cursor:'older'};};
 const result=await reconcile(f.api,target,{kind:'restore',baseId:'r1',baseNumber:1,text:'后😀文',sourceId:'r1',sourceNumber:1});assert.equal(result.state,'saved');assert.equal(result.candidate.id,'r2');assert.deepEqual(f.calls.filter(c=>c.path.endsWith('/revisions')).map(c=>c.query.cursor),[undefined,'older']);assert.ok(f.calls.every(c=>!c.method));
});
test('revision normalization strips exactly one BOM and canonicalizes CRLF and CR',()=>{
 assert.equal(normalizeRevisionText('\uFEFF\uFEFF甲\r\n乙\r丙'),'\uFEFF甲\n乙\n丙');
});
test('a matched edit exposes its immutable candidate body separately from a concurrent successor',async()=>{
 const f=fixture();f.section.version=3;f.section.current_revision={id:'r3',number:3,char_count:1};Object.assign(f.directory.chapters[0].sections[0],{version:3,revision_number:3});f.texts.r3={revision_id:'r3',number:3,char_count:1,text:'新'};
 const request=f.api.request;f.api.request=async(path,options)=>path==='/sections/{id}/revisions'?{items:[{id:'r3',number:3,origin:'edit'},{id:'r2',number:2,origin:'edit'}],next_cursor:null}:request(path,options);
 const result=await reconcile(f.api,target,{kind:'edit',baseId:'r1',baseNumber:1,text:'后😀文',draftText:'后😀文'});assert.equal(result.state,'saved');assert.equal(result.candidateBody.revision_id,'r2');assert.equal(result.current.body.revision_id,'r3');
});
