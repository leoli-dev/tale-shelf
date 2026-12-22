import {test} from 'node:test';
import assert from 'node:assert/strict';
import {paragraphs} from '../src/features/history/paragraph-offsets.ts';
import {paragraphDiff} from '../src/features/history/section-diff.ts';
test('paragraph anchors use Unicode code points and preserve empty paragraphs and trailing LF',()=>{
 assert.deepEqual(paragraphs('中文😀\n\n下一行\n'),[{text:'中文😀',start:0},{text:'',start:4},{text:'下一行',start:5},{text:'',start:9}]);
 assert.deepEqual(paragraphs(''),[{text:'',start:0}]);
 assert.deepEqual(paragraphs('😀😀\n甲'),[{text:'😀😀',start:0},{text:'甲',start:3}]);
});
test('history retains the established paragraph difference algorithm',()=>{
 assert.deepEqual(paragraphDiff('首段\n旧段\n尾段','首段\n新段\n尾段'),{leading:[{text:'首段',number:1}],removed:[{text:'旧段',number:2}],added:[{text:'新段',number:2}],trailing:[{text:'尾段',number:3}],changedCount:1});
});
