import test from 'node:test';
import assert from 'node:assert/strict';
import {codepointOffset,paragraphOffset,proportionalOffset} from '../src/features/reading/offset-mapping.ts';
import {paragraphs} from '../src/features/history/paragraph-offsets.ts';
test('paragraph and selection UTF-16 offsets map to revision codepoints',()=>{assert.equal(codepointOffset('甲😀乙',3),2);assert.equal(paragraphOffset(5,'😀乙',2),6);assert.deepEqual(paragraphs('甲😀\n\n乙'),[{text:'甲😀',start:0},{text:'',start:3},{text:'乙',start:4}]);});
test('old revision positions scale, floor and clamp including empty revisions',()=>{assert.equal(proportionalOffset(3,7,12),5);assert.equal(proportionalOffset(0,0,12),0);assert.equal(proportionalOffset(10,5,3),3);assert.equal(proportionalOffset(-2,5,3),0);assert.equal(proportionalOffset(5,5,0),0);});
