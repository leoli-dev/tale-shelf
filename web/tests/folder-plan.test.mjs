import test from 'node:test';
import assert from 'node:assert/strict';
import { folderPlan,naturalCompare,stripOrdinal,moveItem } from '../src/features/import/folder-plan.ts';
const file=(path,size=8)=>({name:path.split('/').at(-1),webkitRelativePath:path,size});
test('each skip rule is listed and uppercase TXT is retained',()=>{
 const paths=['书/.hidden.txt','书/.secret/a.txt','书/__MACOSX/a.txt','书/Thumbs.db','书/desktop.ini','书/a.txt:Zone.Identifier','书/cover.jpg','书/empty.txt','书/kept.TXT'];
 const plan=folderPlan(paths.map(p=>file(p,p.endsWith('empty.txt')?0:8)));
 assert.equal(plan.skipped.length,8);assert.equal(plan.chapters[0].files[0].title,'kept');
 assert.deepEqual(plan.skipped.map(s=>s.reason),['隐藏文件','隐藏文件','隐藏文件','系统文件','系统文件','系统文件','不是 TXT','0 字节']);
});
test('root TXT first, one chapter per directory and nested path titles',()=>{
 const plan=folderPlan(['书/卷一/第三章/a.txt','书/序章.txt','书/卷一/b.txt','书/卷一/第三章/c.txt'].map(p=>file(p)));
 assert.equal(plan.book_title,'书');assert.deepEqual(plan.chapters.map(c=>c.title),['未分章','卷一','卷一 / 第三章']);assert.equal(plan.chapters[2].files.length,2);
});
test('natural sort uses integers and Unicode code points without locale',()=>{
 const plan=folderPlan(['书/10章/第10节.txt','书/2章/第10节.txt','书/2章/第9节.txt'].map(p=>file(p)));
 assert.deepEqual(plan.chapters.map(c=>c.path),['2章','10章']);assert.deepEqual(plan.chapters[0].files.map(f=>f.title),['第9节','第10节']);
 assert.ok(naturalCompare('9999999999999999999999','10000000000000000000000')<0);assert.ok(naturalCompare('','😀')<0);
});
test('strip exactly one ordinal, preserve all-empty name and defaults',()=>{
 assert.equal(stripOrdinal('01_02_标题'),'02_标题');assert.equal(stripOrdinal('01_'),'01_');assert.equal(stripOrdinal('第1章'),'第1章');
 const files=[file('书/01_章/02_子目录/003_节.txt')];assert.equal(folderPlan(files).chapters[0].title,'01_章 / 02_子目录');
 const plan=folderPlan(files,{stripChapters:true,stripSections:true});assert.equal(plan.chapters[0].title,'章 / 02_子目录');assert.equal(plan.chapters[0].files[0].title,'节');
});
test('exclude and reorder keep source paths and edited titles',()=>{
 const plan=folderPlan(['书/章/1.txt','书/章/2.txt','书/章/3.txt'].map(p=>file(p)));
 const edited={...plan.chapters[0],title:'改章名',files:moveItem(plan.chapters[0].files.filter(f=>f.title!=='2'),0,1).map(f=>f.title==='1'?{...f,title:'改节名'}:f)};
 assert.equal(edited.title,'改章名');assert.deepEqual(edited.files.map(f=>[f.rel_path,f.title]),[['章/3.txt','3'],['章/1.txt','改节名']]);
});
