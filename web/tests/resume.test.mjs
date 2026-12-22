import {test} from 'node:test';
import assert from 'node:assert/strict';
import {resumeView,readingResumeUrl} from '../src/features/library/resume-data.ts';
const base={book_id:'b',book_title:'书',chapter_id:'c',chapter_title:'章',section_id:'s',section_title:'节',cover_url:null,updated_at_ms:1};
test('resume accepts no-content and the two exclusive progress variants',()=>{
 assert.equal(resumeView(undefined),null);
 const read={...base,kind:'read',read:{revision_id:'r',char_offset:2,section_chars:5},listen:null};
 const listen={...base,kind:'listen',read:null,listen:{rendition_id:'a',position_ms:20,duration_ms:100}};
 assert.deepEqual(resumeView(read),read);assert.deepEqual(resumeView(listen),listen);
 for(const value of [null,{...read,listen:listen.listen},{...listen,listen:null},{...read,updated_at_ms:-1},{...read,read:{...read.read,char_offset:-1}},{...listen,listen:{...listen.listen,duration_ms:0}}])assert.throws(()=>resumeView(value),/继续位置读取失败/);
});
test('activation resolves a moved displayed reading entry to its canonical chapter and immutable revision/offset',async()=>{
 const calls=[];
 const api={request:async(path,options)=>{calls.push({path,options});return path==='/sections/{id}'?{id:'s',title:'节',version:1,book_id:'b',chapter_id:'moved',current_revision:{id:'new',number:2}}:{text:'正文',revision_id:'saved',number:1,char_count:9};}};
 const entry={...base,kind:'read',listen:null,read:{revision_id:'saved',char_offset:2,section_chars:9}};
 assert.equal(await readingResumeUrl(api,entry),'/books/b/chapters/moved/sections/s?revision=saved&offset=2');
 assert.equal(calls[1].options.query.revision_id,'saved');
 await assert.rejects(readingResumeUrl({request:async()=>({...await api.request('/sections/{id}'),book_id:'foreign'})},entry),/阅读位置已更新/);
 await assert.rejects(readingResumeUrl({request:async()=>{throw Object.assign(Error('已删除'),{status:404});}},entry),/已删除/);
});
