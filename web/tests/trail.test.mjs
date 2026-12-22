import {test} from 'node:test';
import assert from 'node:assert/strict';
import {buildTrail,mobileTrail} from '../src/features/navigation/trail.ts';
import {patterns} from '../src/route-patterns.ts';
const b='00000000-0000-4000-8000-000000000001',c='00000000-0000-4000-8000-000000000002',s='00000000-0000-4000-8000-000000000003';
const data={bookTitle:'长书名',chapterTitle:'第一章',sectionTitle:'第一节',providerName:'合成来源'};
const labels=path=>buildTrail(path,data).map(item=>item.label);
test('every route has a useful loading trail without leaking IDs',()=>{
 for(const route of patterns){const items=buildTrail(route.pattern.replace(/:[^/]+/g,b));assert.ok(items.length);assert.equal(items.at(-1).href,undefined);for(const item of items){assert.ok(item.label);assert.ok(!item.label.includes(b));}}
 assert.deepEqual(labels('/missing'),['找不到这个页面']);
});
test('library, book, chapter, reader and add-section ancestors link to their own levels',()=>{
 assert.deepEqual(labels('/library'),['书库']);
 const base=`/books/${b}`,chapter=`${base}/chapters/${c}`;
 assert.deepEqual(labels(base),['书库','长书名']);
 assert.deepEqual(labels(chapter),['书库','长书名','第一章']);
 const items=buildTrail(`${chapter}/sections/${s}`,data);
 assert.deepEqual(items.map(i=>i.label),['书库','长书名','第一章','第一节']);
 assert.deepEqual(items.map(i=>i.href),['/library',base,chapter,undefined]);
 assert.deepEqual(labels(`${chapter}/add`),['书库','长书名','第一章','添加一节']);
 assert.deepEqual(buildTrail(chapter).map(i=>i.label),['书库','书页','章']);
});
test('flat routes, management grouping and provider detail use one trail contract',()=>{
 for(const [path,label] of [['bookmarks','书签'],['queue','生成队列'],['trash','回收站'],['settings','设置']])assert.deepEqual(labels('/'+path),[label]);
 for(const [path,label] of [['users','用户'],['backups','备份'],['providers','语音与 AI']])assert.deepEqual(labels('/admin/'+path),['管理',label]);
 const items=buildTrail(`/admin/providers/${b}`,data);
 assert.deepEqual(items.map(i=>i.label),['管理','语音合成','合成来源']);
 assert.equal(items[0].href,undefined);assert.equal(items[1].href,'/admin/providers#synthesis');
});
test('import context follows a selected existing book and survives review loading',()=>{
 for(const path of ['/import/new',`/import/${s}`]){
  assert.deepEqual(labels(path),['书库','导入文件夹']);
  const items=buildTrail(path,{targetBookId:b,bookTitle:'目标书'});
  assert.deepEqual(items.map(i=>i.label),['书库','目标书','导入文件夹']);
  assert.equal(items[1].href,`/books/${b}`);
 }
});
test('mobile collapse returns to nearest linked ancestor, with reader book-return exception',()=>{
 assert.equal(mobileTrail(buildTrail('/library')).back,undefined);
 assert.equal(mobileTrail(buildTrail('/admin/users')).back,undefined);
 const items=buildTrail(`/books/${b}/chapters/${c}/sections/${s}`,data);
 assert.equal(mobileTrail(items).back,`/books/${b}/chapters/${c}`);
 assert.equal(mobileTrail(items,`/books/${b}`).back,`/books/${b}`);
 assert.equal(mobileTrail(items).current.label,'第一节');
});
