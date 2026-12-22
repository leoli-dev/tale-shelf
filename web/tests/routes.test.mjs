import {test} from 'node:test';
import assert from 'node:assert/strict';
import {patterns,matchPattern} from '../src/route-patterns.ts';
test('every declared route matches, parameters decode, unknown and malformed routes show 404',()=>{
 for(const route of patterns){const path=route.pattern.replace(/:[^/]+/g,'00000000-0000-4000-8000-000000000001');assert.equal(matchPattern(path)?.key,route.key,path);}
 const id='00000000-0000-4000-8000-000000000001';
 assert.deepEqual(matchPattern(`/books/${id}/chapters/${id}/sections/${id}`).params,{bookId:id,chapterId:id,sectionId:id});
 assert.equal(matchPattern('/books/%300000000-0000-4000-8000-000000000001').params.bookId,id);
 for(const path of ['/missing','/books','/books/a/extra','/books/%ZZ','/books/not-a-uuid'])assert.equal(matchPattern(path),null);
});
