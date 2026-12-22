import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createApiClient} from '../src/api/client.ts';
import {SessionContext} from '../src/api/session.ts';
test('baseline nested errors remain Chinese and writes bind CSRF',async()=>{const session=new SessionContext();session.setCsrf('synthetic-token');const api=createApiClient(session,'https://localhost',async(url,options)=>{assert.equal(url.pathname,'/api/v1/admin/users');assert.equal(options.headers.get('X-CSRF-Token'),'synthetic-token');return new Response(JSON.stringify({error:{code:'LAST_ADMIN',message:'必须保留一个启用的管理员'}}),{status:422,headers:{'content-type':'application/json'}});});await assert.rejects(api.request('/admin/users',{method:'POST'}),error=>error.status===422&&error.code==='LAST_ADMIN'&&error.message==='必须保留一个启用的管理员。');});
test('missing CSRF and invalid paths never reach transport',async()=>{let calls=0;const api=createApiClient(new SessionContext(),'https://localhost',async()=>{calls++;});await assert.rejects(api.request('/admin/users',{method:'POST'}));await assert.rejects(api.request('//evil.invalid'));assert.equal(calls,0);});

test('caller authorization feedback suppresses only ordinary operation denials',async()=>{
 const session=new SessionContext();session.setCsrf('synthetic-token');let denied=0,expired=0,rechecked=0,code='FORBIDDEN';
 const api=createApiClient(session,'https://localhost',async()=>new Response(JSON.stringify({error:{code}}),{status:403,headers:{'content-type':'application/json'}}),{current:()=>true,expire:()=>expired++,denied:()=>denied++,recheck:async()=>{rechecked++;}});
 for(const [path,method] of [['/admin/users','POST'],['/admin/users/{id}','PATCH'],['/admin/users/{id}/reset-password','POST']])await assert.rejects(api.request(path,{method,pathParams:{id:'synthetic'},authorizationFeedback:'caller'}));
 assert.equal(denied,0);assert.equal(expired,0);
 await assert.rejects(api.request('/admin/users'));assert.equal(denied,1);
 await assert.rejects(api.request('/admin/users',{method:'HEAD'}));assert.equal(denied,2);assert.equal(rechecked,1);
 for(code of ['CSRF_INVALID','PASSWORD_CHANGE_REQUIRED'])await assert.rejects(api.request('/admin/users',{method:'POST',authorizationFeedback:'caller'}));
 assert.equal(expired,2);assert.equal(denied,2);
});
