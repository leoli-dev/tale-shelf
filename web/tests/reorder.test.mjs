import {test} from 'node:test';
import assert from 'node:assert/strict';
import {reorder,move,step} from '../src/features/reorder/order.ts';
const groups=[{id:'first',items:['a','b','c']},{id:'empty',items:[]},{id:'last',items:['d','e']}];
test('pointer destinations preserve all stable IDs, with forward/backward and unchanged positions',()=>{
 assert.deepEqual(reorder(['a','b','c'],'a',2),['b','c','a']);
 assert.deepEqual(reorder(['a','b','c'],'c',0),['c','a','b']);
 assert.deepEqual(reorder(['a','b','c'],'b',1),['a','b','c']);
 assert.deepEqual(reorder(['a','b'],'missing',1),['a','b']);
 assert.deepEqual(move(groups,'b','last',1),[{id:'first',items:['a','c']},{id:'empty',items:[]},{id:'last',items:['d','b','e']}]);
 assert.deepEqual(groups[0].items,['a','b','c']);
});
test('keyboard crosses chapter boundaries and can enter an empty chapter in both directions',()=>{
 const down=step(groups,'c',1);assert.deepEqual(down[1].items,['c']);
 const further=step(down,'c',1);assert.deepEqual(further[2].items,['c','d','e']);
 const up=step(groups,'d',-1);assert.deepEqual(up[1].items,['d']);
 assert.deepEqual(step(groups,'a',-1),groups);
 assert.deepEqual(step(groups,'e',1),groups);
});
