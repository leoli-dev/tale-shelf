import {test} from 'node:test';
import assert from 'node:assert/strict';
import {libraryPage,mergeBooks} from '../src/features/library/library-page.ts';
test('matching total is independent of the loaded page and a mutable cursor identity appears once',()=>{
 const first={id:'a',title:'A'},second={id:'b',title:'B'};
 assert.equal(libraryPage({items:[first],next_cursor:'next',total:31}).total,31);
 const merged=mergeBooks([first,second],[{...first,title:'Z'},{id:'c',title:'C'}]);
 assert.deepEqual(merged.map(b=>b.id),['a','b','c']);assert.equal(merged[0].title,'Z');
 assert.throws(()=>libraryPage({items:[first],next_cursor:null,total:0}),/列表读取失败/);
});
