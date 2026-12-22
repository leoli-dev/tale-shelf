import {test} from 'node:test';
import assert from 'node:assert/strict';
import {paragraphDiff} from '../src/features/history/section-diff.ts';
const row=(number,text)=>({number,text});
for(const c of [
 {name:'replacement',before:'甲\n乙\n丙',after:'甲\n乙改\n丙',leading:[row(1,'甲')],removed:[row(2,'乙')],added:[row(2,'乙改')],trailing:[row(3,'丙')],count:1},
 {name:'insertion',before:'甲\n丙',after:'甲\n乙\n丙',leading:[row(1,'甲')],removed:[],added:[row(2,'乙')],trailing:[row(3,'丙')],count:1},
 {name:'append without terminal newline',before:'甲\n乙',after:'甲\n乙\n丙',leading:[row(1,'甲'),row(2,'乙')],removed:[],added:[row(3,'丙')],trailing:[],count:1},
 {name:'deletion',before:'甲\n乙\n丙',after:'甲\n丙',leading:[row(1,'甲')],removed:[row(2,'乙')],added:[],trailing:[row(2,'丙')],count:1},
 {name:'empty unchanged',before:'',after:'',leading:[row(1,'')],removed:[],added:[],trailing:[],count:0},
 {name:'blank insertion',before:'甲\n乙',after:'甲\n\n乙',leading:[row(1,'甲')],removed:[],added:[row(2,'')],trailing:[row(3,'乙')],count:1},
 {name:'trailing blank insertion',before:'甲',after:'甲\n',leading:[row(1,'甲')],removed:[],added:[row(2,'')],trailing:[],count:1},
 {name:'blank deletion',before:'\n\n',after:'\n',leading:[row(1,''),row(2,'')],removed:[row(3,'')],added:[],trailing:[],count:1},
 {name:'empty replacement',before:'甲',after:'',leading:[],removed:[row(1,'甲')],added:[row(1,'')],trailing:[],count:1},
])test(`bounded diff ${c.name} uses old deletion and new addition/suffix positions`,()=>{
 assert.deepEqual(paragraphDiff(c.before,c.after),{leading:c.leading,removed:c.removed,added:c.added,trailing:c.trailing,changedCount:c.count});
});
