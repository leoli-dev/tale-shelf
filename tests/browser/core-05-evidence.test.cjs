const test=require('node:test'),assert=require('node:assert/strict'),{EventEmitter}=require('node:events');
const {Evidence}=require('./core-01-evidence.cjs');
test('only GET absent progress is expected, including reopened pages',async()=>{
 const evidence=new Evidence(null),first=new EventEmitter(),reopened=new EventEmitter();
 evidence.observe(first);evidence.observe(first);evidence.observe(reopened);
 const url='https://gateway/api/v1/books/synthetic/reading-progress';
 function response(page,method,path=url){page.emit('response',{status:()=>404,url:()=>path,request:()=>({method:()=>method})});page.emit('console',{type:()=> 'error',text:()=> 'Failed to load resource: the server responded with a status of 404 ()',location:()=>({url:path})});}
 response(first,'GET');response(first,'PUT');response(reopened,'GET');response(reopened,'GET','https://gateway/api/v1/unrelated');reopened.emit('pageerror',new Error('reopened page failure'));
 await Promise.all(evidence.pendingConsole);
 assert.equal(evidence.expectedHttp.length,2);assert.equal(evidence.errors.length,3);assert.ok(evidence.errors.includes('reopened page failure'));
});
