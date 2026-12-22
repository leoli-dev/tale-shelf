import {test} from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import {register} from 'node:module';
import {create,act} from 'react-test-renderer';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
globalThis.requestAnimationFrame=fn=>fn();
register('./tsx-hooks.mjs',import.meta.url);
const {SttSettingsCard,sttBlocked}=await import('../src/pages/admin/SttSettingsCard.tsx');
const {ApiError}=await import('../src/api/client.ts');
const saved={last_test_at_ms:null,last_test_result:null,enabled:true,endpoint_url:'http://stt.example.invalid:8877/v1/audio/transcriptions',model:'synthetic/model',has_api_key:true,segment_max_seconds:30,timeout_seconds:300,health_status:'ok',last_checked_at_ms:1,last_latency_ms:10,version:3};
const button=(tree,label)=>tree.root.findAllByType('button').find(b=>React.Children.toArray(b.props.children).filter(c=>typeof c==='string').join('').includes(label));
test('STT draft test carries version and explicit key action without saving; cancel clears the draft secret',async()=>{
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};let tree;
 await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:()=>{}}));});
 await act(async()=>calls[0].resolve(saved));
 assert.doesNotMatch(JSON.stringify(tree.toJSON()),/synthetic-secret/);
 await act(async()=>button(tree,'编辑配置').props.onClick());
 await act(async()=>tree.root.findByProps({id:'stt-key'}).props.onChange({target:{value:'synthetic-secret'}}));
 await act(async()=>{button(tree,'测试识别').props.onClick();button(tree,'测试识别').props.onClick();});
 assert.equal(calls.length,2);assert.equal(calls[1].path,'/admin/stt/test');assert.equal(calls[1].options.headers['If-Match'],'"3"');
 assert.equal(JSON.parse(calls[1].options.body).draft.api_key_action,'replace');
 await act(async()=>calls[1].resolve({ok:true,status:'ok',latency_ms:12,token_count:4,message:'识别测试通过'}));
 assert.equal(calls.filter(c=>c.options?.method==='PUT').length,0);
 await act(async()=>button(tree,'取消').props.onClick());
 await act(async()=>button(tree,'编辑配置').props.onClick());
 assert.equal(tree.root.findByProps({id:'stt-key'}).props.value,'');
 await act(async()=>tree.unmount());
});
test('a pending idle refresh cannot overwrite a newly edited STT draft',async()=>{
 const originalInterval=globalThis.setInterval,originalClear=globalThis.clearInterval;let tick;
 globalThis.setInterval=fn=>{tick=fn;return 1;};globalThis.clearInterval=()=>{};
 const calls=[];const api={request:(path,options)=>new Promise(resolve=>calls.push({path,options,resolve}))};let tree;
 try {
  await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:()=>{}}));});
  await act(async()=>calls[0].resolve(saved));
  await act(async()=>tick());assert.equal(calls.length,2);
  await act(async()=>button(tree,'编辑配置').props.onClick());
  await act(async()=>tree.root.findByProps({id:'stt-model'}).props.onChange({target:{value:'keep-this-draft'}}));
  await act(async()=>calls[1].resolve({...saved,model:'stale-refresh',version:4}));
  assert.equal(tree.root.findByProps({id:'stt-model'}).props.value,'keep-this-draft');
  await act(async()=>tree.unmount());
 }finally{globalThis.setInterval=originalInterval;globalThis.clearInterval=originalClear;}
});
test('STT maintenance gates distinguish disabled, offline and invalid authentication',()=>{
 assert.match(sttBlocked(null),/正在读取/);assert.match(sttBlocked({...saved,enabled:false}),/启用/);
 assert.match(sttBlocked({...saved,health_status:'offline'}),/离线/);assert.match(sttBlocked({...saved,health_status:'auth_failed'}),/密钥/);assert.equal(sttBlocked(saved),'');
});
test('STT polls coalesce slow reads and update health during editing without replacing the draft',async()=>{
 const oldInterval=globalThis.setInterval,oldClear=globalThis.clearInterval;let tick;
 globalThis.setInterval=fn=>{tick=fn;return 1;};globalThis.clearInterval=()=>{};
 const calls=[],published=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};let tree;
 try{
  await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:v=>published.push(v)}));});await act(async()=>calls[0].resolve(saved));
  await act(async()=>button(tree,'编辑配置').props.onClick());await act(async()=>tree.root.findByProps({id:'stt-model'}).props.onChange({target:{value:'private-draft'}}));
  await act(async()=>{tick();tick();tick();});assert.equal(calls.length,2,'timer ticks do not replace the request epoch or launch overlapping reads');
  await act(async()=>calls[1].resolve({...saved,health_status:'offline'}));
  assert.equal(published.at(-1).health_status,'offline');assert.equal(tree.root.findByProps({id:'stt-model'}).props.value,'private-draft');
  await act(async()=>tick());assert.equal(calls.length,3);await act(async()=>calls[2].resolve({...saved,health_status:'ok'}));assert.equal(published.at(-1).health_status,'ok');
  await act(async()=>tree.unmount());
 }finally{globalThis.setInterval=oldInterval;globalThis.clearInterval=oldClear;}
});
test('STT validation correction stays actionable and an arbitrary legal duration survives unrelated save',async()=>{
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};let tree;
 await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:()=>{}}));});await act(async()=>calls[0].resolve({...saved,segment_max_seconds:17}));
 await act(async()=>button(tree,'编辑配置').props.onClick());const select=tree.root.findByProps({id:'stt-seg'});assert.equal(select.props.value,17);assert.ok(select.findAllByType('option').some(o=>o.props.value===17));
 await act(async()=>tree.root.findByProps({id:'stt-model'}).props.onChange({target:{value:''}}));
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault(){}}));await act(async()=>calls[1].reject(new ApiError('http','请检查输入',422)));
 assert.equal(button(tree,'保存配置').props.disabled,false);assert.equal(button(tree,'测试识别').props.disabled,false);
 await act(async()=>tree.root.findByProps({id:'stt-model'}).props.onChange({target:{value:'corrected-model'}}));await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault(){}}));
 const sent=JSON.parse(calls[2].options.body);assert.equal(sent.segment_max_seconds,17);assert.equal(sent.model,'corrected-model');
 await act(async()=>calls[2].resolve({...saved,model:'corrected-model',segment_max_seconds:17,version:4}));await act(async()=>tree.unmount());
});
test('STT manual test feedback is discarded if its follow-up read belongs to a different configuration',async()=>{
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};let tree;
 await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:()=>{}}));});await act(async()=>calls[0].resolve(saved));
 await act(async()=>button(tree,'测试识别').props.onClick());await act(async()=>calls[1].resolve({ok:true,status:'ok',latency_ms:10,token_count:18,matched_anchor_count:16,sample_duration_ms:5098,message:'通过'}));
 await act(async()=>calls[2].resolve({...saved,version:4,model:'new-model',health_status:'unknown',last_checked_at_ms:null}));
 assert.doesNotMatch(JSON.stringify(tree.toJSON()),/最近一次测试通过|原文锚点/);assert.match(JSON.stringify(tree.toJSON()),/new-model/);await act(async()=>tree.unmount());
});
test('STT saved probe requires its own observation identity even within one config version',async()=>{
 for(const health of ['ok','auth_failed']){
  const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};let tree;
  await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:()=>{}}));});await act(async()=>calls[0].resolve(saved));
  await act(async()=>button(tree,'测试识别').props.onClick());
  await act(async()=>calls[1].resolve({ok:true,status:'ok',latency_ms:10,token_count:18,message:'通过',observation_id:'manual'}));
  await act(async()=>calls[2].resolve({...saved,health_status:health,last_observation_id:'other-worker'}));
  assert.doesNotMatch(JSON.stringify(tree.toJSON()),/最近一次测试通过|样本返回/);
  if(health==='auth_failed')assert.doesNotMatch(JSON.stringify(tree.toJSON()),/节点唤醒后将自动恢复/);
  await act(async()=>tree.unmount());
 }
});
test('STT failed probe during auth hold does not promise automatic recovery',async()=>{
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};let tree;
 await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:()=>{}}));});await act(async()=>calls[0].resolve({...saved,health_status:'auth_failed'}));
 await act(async()=>button(tree,'测试识别').props.onClick());await act(async()=>calls[1].resolve({ok:false,status:'offline',latency_ms:10,message:'离线',observation_id:'manual'}));
 await act(async()=>calls[2].resolve({...saved,health_status:'auth_failed',last_observation_id:'manual'}));
 assert.match(JSON.stringify(tree.toJSON()),/当前密钥仍被拒绝/);assert.doesNotMatch(JSON.stringify(tree.toJSON()),/连接恢复后自动继续|节点唤醒后将自动恢复/);await act(async()=>tree.unmount());
});
test('invalid saved test fields are rejected and revocation removes endpoint and draft',async t=>{
 const {sttSettings}=await import('../src/pages/admin/SttSettingsCard.tsx');
 for(const [last_test_at_ms,last_test_result] of [[0,'constructor'],[1,['ok']],[null,'error'],[-1,'ok'],[1,null],[{},'ok']])
  assert.throws(()=>sttSettings({...saved,last_test_at_ms,last_test_result}));
 t.mock.timers.enable({apis:['setInterval']});
 const calls=[],published=[];
 const api={request:()=>new Promise((resolve,reject)=>calls.push({resolve,reject}))};
 let tree,revoked=false;
 await act(async()=>{tree=create(React.createElement(SttSettingsCard,{api,onChange:v=>published.push(v),onRevoke:()=>{revoked=true;}}));});
 await act(async()=>calls[0].resolve(saved));
 await act(async()=>button(tree,'编辑配置').props.onClick());
 await act(async()=>tree.root.findByProps({id:'stt-key'}).props.onChange({target:{value:'synthetic-draft'}}));
 await act(async()=>t.mock.timers.tick(5000));
 await act(async()=>calls[1].reject(new ApiError('http','private',403)));
 assert.ok(revoked);assert.equal(published.at(-1),null);
 assert.doesNotMatch(JSON.stringify(tree.toJSON()),/synthetic-draft|stt.example.invalid|synthetic.model/);
 await act(async()=>tree.unmount());
});
