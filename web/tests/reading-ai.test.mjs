import {test} from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import {register} from 'node:module';
import {create,act} from 'react-test-renderer';
import {fixture} from './quality-fixture.mjs';
import {ApiError,createApiClient} from '../src/api/client.ts';
import {measurements,readingModel,readingPolicy,readingResult,toneLabel} from '../src/features/tts/reading-ai.ts';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
globalThis.document={addEventListener(){},removeEventListener(){},activeElement:null,body:null};
globalThis.requestAnimationFrame=fn=>fn();
register('./tsx-hooks.mjs',import.meta.url);
const {DemoProvider}=await import('../src/features/tts/DemoProvider.tsx');
const {GenerateSheet}=await import('../src/features/tts/GenerateSheet.tsx');
const {ReadingModelsCard}=await import('../src/pages/admin/ReadingModelsCard.tsx');
const h=React.createElement,noop=()=>{};
const saved={service:'openai',base_url:'https://api.openai.com/v1',id:'p',name:'OpenAI',model:'gpt-5.4-mini',max_output_tokens:1024,timeout_seconds:45,version:3,shared:false,enabled:true,has_api_key:true};
const choice={name:saved.name,model:saved.model,id:'p',version:3,max_output_tokens:1024,recipient:'https://api.openai.com'};
const policy={items:[choice],revision_id:'r',characters:78,max_characters:12160};
const result={revision_id:'r',profile_id:'p',profile_version:3,latency_ms:325,skipped:1,
  usage:{prompt_tokens:389,completion_tokens:42,total_tokens:431},checks:[],
  items:[{phrase:'银行',line:'银行 - hang2',occurrences:2},{phrase:'重新',line:'重新 chong2 -',occurrences:1}]};
const probe={...result,revision_id:null,checks:['银行','行李','重新','重量','长大','音乐'].map((phrase,i)=>({phrase,character:'行行重重长乐'[i],expected:'hang2',actual:i?'hang2':'xing2'}))};
const collect=n=>typeof n==='string'?n:n.children?.map(collect).join('')??'';
async function mount(t,el){
  let tree;
  await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},el));});
  t.after(async()=>act(()=>tree.unmount()));
  const all=type=>tree.root.findAllByType(type);
  const button=label=>all('button').find(b=>collect(b).trim()===label);
  const click=(label,twice=false)=>act(async()=>{
    const b=button(label);assert.ok(b,label);assert.ok(!b.props.disabled,label);
    b.props.onClick();if(twice)b.props.onClick();
  });
  const change=(control,value)=>act(async()=>control.props.onChange({target:{value,checked:value}}));
  return {tree,button,click,all,change,text:()=>collect(tree.root)};
}
const consent='同意发送本节正文并获取建议';
const workflow=(limit=3)=>({mode:'standard',ready:true,version:9,steps:['语义分句 · qwen · http://local.invalid','音频转写 · cohere · http://local.invalid','最后兜底 · gpt-6.3-astra · https://api.openai.com'],limit,listen:'fallback',sends_data:true});
async function panel(t,answer=async()=>result,view=policy,flow=workflow(),selectLocal=true){
  const {api,calls}=fixture(),request=api.request;
  const reading=[];
  api.request=async(path,options={})=>{
    if(path==='/speech-workflow')return flow;
    if(path==='/sections/{id}/reading-advice'){
      reading.push(options);
      return options.method==='POST'?answer(options):view;
    }
    const value=await request(path,options);
    if(path==='/tts/presets')Object.assign(value.items.at(-1),{provider_kind:'voicestudio',model_key:'cosyvoice',options:{language:'zh'}});
    return value;
  };
  const ui=await mount(t,h(GenerateSheet,{api,onQueued:noop,onClose:noop,bookId:'book',sectionId:'s',title:'示例'}));
  const required=flow.mode==='required';
  const planner=ui.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value===(required?'smart':'cosy-zh-v2')));
  if(!required&&selectLocal){
    assert.equal(ui.button('AI 辅助注音'),undefined);
    await ui.change(planner,'cosy-zh-v2');
  }
  const manual=()=>ui.all('textarea').find(n=>n.props.placeholder?.includes('chong2'));
  return {...ui,manual,calls,reading,planner};
}

test('display tones follow Mandarin vowel order and neutral tones',()=>{
  assert.deepEqual(['jiang4','xiang2','lv4','nv3','kou3','hui2','qiu1','ma5'].map(toneLabel),
    ['jiàng','xiáng','lǜ','nǚ','kǒu','huí','qiū','ma']);
});
test('untrusted views, stale advice and malformed phonemes are rejected',()=>{
  assert.deepEqual(readingPolicy(policy),policy);
  assert.deepEqual(readingModel(saved),saved);
  assert.deepEqual(readingResult(result,choice,'r'),result);
  assert.match(measurements(result),/389.*42.*431/);
  assert.match(measurements({...result,usage:{prompt_tokens:null,completion_tokens:null,total_tokens:null}}),/未报告/);
  for(const bad of [{api_key:'unsafe'},{secret_envelope:[]},{version:0},{enabled:false,shared:true},{has_api_key:false},
    {endpoint_url:'https://x:pw@unsafe.invalid/v1/chat/completions'}])assert.throws(()=>readingModel({...saved,...bad}));
  for(const bad of [{items:[choice,choice]},{characters:-1},{items:[{...choice,recipient:'http://host/path'}]}])assert.throws(()=>readingPolicy({...policy,...bad}));
  for(const bad of [{profile_version:4},{profile_id:'x'},{revision_id:'other'},{usage:{}},{checks:[{}]},
    {items:[{...result.items[0],line:'银行 - hang2\n另一 - -'}]},{items:[{...result.items[0],line:'行李 xing2 -'}]}])
    assert.throws(()=>readingResult({...result,...bad},choice,'r'));
});

test('preview, explicit consent, manual precedence, undo and revision-bound generation',async t=>{
  const ui=await panel(t);
  await ui.change(ui.manual(),'重阳 chong2 -');
  assert.equal(ui.reading.length,0);
  await ui.click('AI 辅助注音');
  assert.equal(ui.reading.length,1);assert.equal(ui.reading[0].body,undefined);
  assert.match(ui.text(),/https:\/\/api.openai.com.*78 字.*1024 tokens/);
  await ui.click(consent,true);
  assert.equal(ui.reading.length,2);
  assert.deepEqual(JSON.parse(ui.reading[1].body),{profile_id:'p',profile_version:3,revision_id:'r',consent:true,cosy_readings:'重阳 chong2 -'});
  assert.equal(ui.manual().props.value,'重阳 chong2 -');
  assert.match(ui.text(),/银行行 háng.*2 处/);
  await ui.click('采用所选读音（2）');
  assert.equal(ui.manual().props.value,'重阳 chong2 -\n银行 - hang2\n重新 chong2 -');
  await ui.click('撤销本次采用');
  assert.equal(ui.manual().props.value,'重阳 chong2 -');
  await ui.click(consent);
  const last=ui.all('input').find(i=>i.props.type==='checkbox'&&collect(i.parent).includes('重 chóng'));
  await ui.change(last,false);
  await ui.click('采用所选读音（1）');
  await ui.click('加入生成队列');
  const write=ui.calls.find(c=>c.path.endsWith('/generate'));
  assert.equal(write.body.cosy_readings,'重阳 chong2 -\n银行 - hang2');
  assert.equal(write.body.cosy_readings_revision_id,'r');
  assert.equal(write.headers['X-TTS-Planner'],'cosy-zh-v2');
  assert.equal(write.body.profile_id,undefined);
  assert.ok(!ui.calls.some(c=>c.path.endsWith('/tts-defaults')&&c.body?.cosy_readings));
});

test('stale response leaves manual readings available and no additional request is made',async t=>{
  const ui=await panel(t,async()=>{throw new ApiError('http','stale',412,'VERSION_MISMATCH');});
  await ui.change(ui.manual(),'重阳 chong2 -');
  await ui.click('AI 辅助注音');
  await ui.click(consent);
  assert.match(ui.text(),/正文或可用模型已变化/);
  assert.equal(ui.button(consent),undefined);
  await ui.click('加入生成队列');
  assert.equal(ui.reading.length,2);
  const payload=ui.calls.find(c=>c.path.endsWith('/generate')).body;
  assert.equal(payload.cosy_readings,'重阳 chong2 -');
  assert.ok(!('cosy_readings_revision_id' in payload));
});

test('sending locks generation, changing selection discards unaccepted advice',async t=>{
  let resolve;
  const ui=await panel(t,()=>new Promise(done=>{resolve=done;}));
  await ui.click('AI 辅助注音');await ui.click(consent);
  assert.equal(ui.button('加入生成队列').props.disabled,true);
  assert.equal(ui.manual().props.disabled,true);
  await act(async()=>resolve(result));
  assert.equal(ui.button('加入生成队列').props.disabled,false);
  await ui.change(ui.manual(),'手写 - xie3');
  assert.equal(ui.button('采用所选读音（2）'),undefined);
  assert.equal(ui.reading.length,2);
});

test('no automatic recipient with multiple services and no request for oversized input',async t=>{
  const ui=await panel(t,undefined,{...policy,characters:30000,items:[choice,{...choice,id:'p2'}]});
  await ui.click('AI 辅助注音');
  const selector=ui.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value==='p2'));
  assert.equal(selector.props.value,'');assert.equal(ui.button(consent),undefined);
  await ui.change(selector,'p2');
  assert.match(ui.text(),/超过 12160 字/);
  assert.equal(ui.button(consent),undefined);assert.equal(ui.reading.length,1);
});

test('admin sees the example before testing, verifies the saved key by version, and confirms deletion',async t=>{
  const calls=[];
  const api={async request(path,o={}){
    calls.push([path,o]);
    if(path.endsWith('/test'))return probe;
    if(path.endsWith('/verify'))return {models:['gpt-test'],latency_ms:123};
    if(o.method==='DELETE')return;
    return {items:[saved]};
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  await ui.click('测试六词');
  assert.equal(calls.length,1);assert.match(ui.text(),/银行门口.*可能计费/);
  await ui.click('确认发送测试',true);
  assert.equal(calls.length,2);
  assert.deepEqual(JSON.parse(calls[1][1].body),{consent:true});
  assert.equal(calls[1][1].headers['If-Match'],'"3"');
  assert.match(ui.text(),/答对 5 \/ 6.*431 tokens.*应读 háng/);
  await ui.click('编辑');
  const key=()=>ui.all('input').find(i=>i.props.type==='password');
  assert.equal(key().props.value,'');
  await ui.click('验证密钥并获取模型',true);
  assert.equal(calls.length,3);
  assert.deepEqual(JSON.parse(calls[2][1].body),{profile_id:'p',profile_version:3});
  assert.match(ui.text(),/验证通过.*当前模型不在候选列表/);
  await ui.click('清除已保存密钥');
  assert.equal(ui.button('验证密钥并获取模型').props.disabled,true);
  const scope=ui.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value==='off'));
  assert.equal(scope.props.value,'off');
  await ui.click('取消');
  await ui.click('删除');
  assert.equal(calls.length,3);
  await ui.click('确认删除');
  assert.equal(calls[3][1].method,'DELETE');
  assert.equal(ui.button('测试六词'),undefined);
});

test('draft key verification, selection and save are separate and never invoke generation',async t=>{
  const calls=[];
  const api={async request(path,o={}){
    calls.push([path,o]);
    if(path.endsWith('/verify'))return {models:['gpt-test','gpt-5.4-mini'],latency_ms:324};
    assert.equal(path,'/admin/reading-models');
    if(!o.body)return {items:[]};
    return {...saved,model:'gpt-test',enabled:true,version:1};
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  assert.match(ui.text(),/连接 OpenAI 官方 API/);
  await ui.click('连接 OpenAI 官方 API');
  assert.equal(ui.all('select')[0].props.value,'gpt-6-luna');
  assert.equal(ui.button('保存连接').props.disabled,true);
  assert.equal(ui.all('input').find(i=>i.props.type==='url').props.readOnly,true);
  const key=ui.all('input').find(i=>i.props.type==='password');
  await ui.change(key,'temporary');
  await ui.click('验证密钥并获取模型');
  assert.match(ui.text(),/2 个候选模型/);
  assert.deepEqual(JSON.parse(calls[1][1].body),{api_key:'temporary',service:'openai',base_url:saved.base_url});
  await ui.change(ui.all('select')[0],'gpt-test');
  await act(async()=>ui.all('form')[0].props.onSubmit({preventDefault:noop}));
  assert.equal(calls.length,3);
  const body=JSON.parse(calls[2][1].body);
  assert.equal(body.api_key,'temporary');assert.equal(body.api_key_action,'replace');
  assert.equal(body.enabled,true);assert.equal(body.shared,false);
  assert.equal(body.model,'gpt-test');assert.equal(body.endpoint_url,undefined);
  assert.equal(ui.all('input').some(i=>i.props.type==='password'),false);
  assert.doesNotMatch(ui.text(),/temporary/);
});

test('an admin can disable shared use without reentering or disclosing the key',async t=>{
  let body;
  const api={async request(path,o={}){
    if(!o.body)return {items:[{...saved,shared:true}]};
    assert.equal(o.method,'PUT');assert.equal(o.headers['If-Match'],'"3"');
    body=JSON.parse(o.body);return {...saved,version:4,enabled:false};
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  await ui.click('停用');
  assert.equal(body.enabled,false);assert.equal(body.shared,false);assert.equal(body.api_key_action,'keep');
  assert.equal(body.api_key,undefined);assert.equal(ui.button('停用'),undefined);
});

test('cancelling verification aborts the old request and does not expose its results to the next form',async t=>{
  let signal,resolve;
  const api={async request(path,o={}){
    if(!path.endsWith('/verify'))return {items:[saved]};
    signal=o.signal;
    return new Promise(done=>{resolve=done;});
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  await ui.click('编辑');await ui.click('验证密钥并获取模型');await ui.click('取消');
  assert.equal(signal.aborted,true);
  await ui.click('连接 DeepSeek');
  await act(async()=>resolve({models:['gpt-test'],latency_ms:10}));
  assert.doesNotMatch(ui.text(),/验证通过|gpt-test/);
});

const autoChoice=choice;
const check=(ui,label)=>ui.all('input').find(i=>i.props.type==='checkbox'&&collect(i.parent).includes(label));
test('automatic mode requires audio consent for the current voice and scope, separately from text and STT',async t=>{
  const ui=await panel(t,undefined,{...policy,items:[autoChoice]});
  const generate=()=>ui.button('加入智能优化队列');
  const agree=()=>check(ui,'同意按上列步骤');
  await ui.change(check(ui,'同意将本节'),true);
  await ui.change(ui.planner,'smart');
  assert.equal(check(ui,'同意将本节'),undefined);
  assert.equal(generate().props.disabled,true);
  assert.match(ui.text(),/cohere.*gpt-6.3-astra.*非常昂贵.*最多重读两轮.*额外合成 3 次/);
  assert.match(collect(agree().parent),/仅限本次任务/);
  assert.equal(ui.reading.length,1);
  assert.equal(ui.reading[0].body,undefined);
  await ui.change(agree(),true);
  assert.ok(!generate().props.disabled);
  await ui.change(ui.manual(),'重阳 chong2 -');
  assert.equal(agree().props.checked,false);
  assert.equal(generate().props.disabled,true);
  await ui.change(agree(),true);
  await ui.click('加入智能优化队列');
  const write=ui.calls.find(c=>c.path.endsWith('/generate'));
  assert.deepEqual(write.body.cosy_auto,{profile_id:'site-workflow',profile_version:9,scope_token:'r',consent:true});
  assert.equal(write.body.cosy_readings,'重阳 chong2 -');
  assert.equal(write.headers['X-Quality-External-STT-And-Charges-Consent'],undefined);
  assert.equal(ui.reading.length,1);
  assert.ok(!ui.calls.some(c=>c.path.endsWith('/tts-defaults')&&c.body?.cosy_auto));
});
test('a single additional send permits only one retake round per passage',async t=>{
  const ui=await panel(t,undefined,policy,workflow(1));
  await ui.change(ui.planner,'smart');
  assert.match(ui.text(),/首读含故障重试最多发送 3 次，质检重读另计/);
  assert.match(ui.text(),/最多重读一轮.*额外合成 1 次/);
  assert.doesNotMatch(ui.text(),/最多 2 轮/);
  assert.equal(check(ui,'同意按上列步骤').props.checked,false);
});
test('a text-only key cannot authorize automatic audio export',async t=>{
  const ui=await panel(t,undefined,policy,{...workflow(),ready:false,steps:[]});
  await ui.change(ui.planner,'smart');
  assert.match(ui.text(),/暂不可用/);
  assert.equal(ui.button('加入智能优化队列'),undefined);
  assert.equal(check(ui,'同意按上列步骤'),undefined);
  await ui.change(ui.planner,'');
  assert.ok(!ui.button('加入生成队列').props.disabled);
  assert.equal(check(ui,'同意将本节').props.checked,false);
  for(const n of [7,-1,'3',2.5])assert.throws(()=>readingPolicy({...policy,items:[{...choice,repair_limit:n}]}));
});

for(const [model_key,repair_limit=3] of [['qwen3-tts'],['qwen3-tts',1],['moss-tts-nano'],['indextts2'],['third-party-engine']])
test(model_key+' with limit '+repair_limit+' only shows applicable controls and requires consent',async t=>{
  const {api,calls}=fixture(),request=api.request;
  let grants=0;
  api.request=async(path,options)=>{
    if(path==='/speech-workflow')return workflow(repair_limit);
    if(path==='/sections/{id}/reading-advice'){
      assert.equal(options.body,undefined);
      grants++; return {...policy,items:[{...autoChoice,repair_limit}]};
    }
    const answer=await request(path,options);
    if(path==='/tts/presets')Object.assign(answer.items.at(-1),{provider_kind:'voicestudio',model_key,options:{language:'zh'}});
    return answer;
  };
  const ui=await mount(t,h(GenerateSheet,{api,onQueued:noop,onClose:noop,sectionId:'s',bookId:'book',title:'示例'}));
  const options=()=>ui.all('option').map(o=>o.props.value);
  const version='vs-zh-v2';
  const planner=ui.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value===version));
  assert.equal(planner.props.value,'');
  assert.ok(!options().includes('cosy-zh-v2'));
  assert.equal(options().includes('vs-zh-v1'),['qwen3-tts','moss-tts-nano'].includes(model_key));
  await ui.change(planner,version);
  assert.equal(grants,0);
  assert.equal(ui.text().includes('在合成副本中转为简体'),model_key==='qwen3-tts');
  assert.equal(ui.text().includes('早上六点零五分'),model_key==='qwen3-tts');
  assert.doesNotMatch(ui.text(),/本次注音|固定种子|AI 辅助注音/);
  await ui.change(planner,'smart');
  assert.equal(grants,1);
  assert.match(ui.text(),/语义分句.*qwen/);
  assert.equal(ui.text().includes('带调拼音'),model_key==='qwen3-tts');
  assert.equal(ui.text().includes('两处同音字修正'),model_key==='qwen3-tts'&&repair_limit>1);
  assert.equal(ui.text().includes('轻声 de'),model_key==='qwen3-tts'&&repair_limit>1);
  assert.equal(ui.button('加入智能优化队列').props.disabled,true);
  await ui.change(check(ui,'同意按上列步骤'),true);
  await ui.change(planner,'');
  assert.equal(check(ui,'同意按上列步骤'),undefined);
  await ui.change(planner,version);
  assert.equal(check(ui,'同意按上列步骤'),undefined);
  await ui.change(planner,'smart');
  assert.equal(check(ui,'同意按上列步骤').props.checked,false);
  await ui.change(check(ui,'同意按上列步骤'),true);
  await ui.click('加入智能优化队列');
  const write=calls.find(c=>c.path.endsWith('/generate'));
  assert.equal(write.headers['X-TTS-Planner'],version);
  assert.deepEqual(write.body.narration_auto,{profile_id:'site-workflow',profile_version:9,scope_token:'r',consent:true});
  assert.equal(Object.keys(write.body).filter(k=>k.startsWith('cosy_')).length,0);
});

for(const [model_key,version,field] of [['cosyvoice','cosy-zh-v2','cosy_auto'],['qwen3-tts','vs-zh-v2','narration_auto']])
test(model_key+' batch consent is bound to the preview, without sending a grant during preview',async t=>{
  const {book}=await import('./quality-fixture.mjs');
  const {BatchGenerateSheet}=await import('../src/features/tts/BatchGenerateSheet.tsx');
  const {api,calls}=fixture(),request=api.request;
  api.request=async(path,options)=>{
    if(path==='/speech-workflow')return workflow();
    const value=await request(path,options);
    if(path==='/tts/presets')Object.assign(value.items.at(-1),{provider_kind:'voicestudio',model_key,options:{language:'zh'}});
    if(path.endsWith('/generate-batch/preview'))value.automatic={items:[],scope_token:'digest'};
    return value;
  };
  const ui=await mount(t,h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:['s'],onClose:noop,onQueued:noop,onReselect:noop}));
  const planner=ui.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value===version));
  await ui.change(planner,version);
  await ui.change(planner,'smart');
  await act(async()=>new Promise(resolve=>setTimeout(resolve,385)));
  assert.match(ui.text(),/最多重读两轮.*额外合成 6 次.*这 2 节/);
  assert.equal(ui.button('加入智能优化队列').props.disabled,true);
  await ui.change(check(ui,'同意按上列步骤'),true);
  await ui.click('加入智能优化队列');
  const submitted=calls.filter(c=>c.path.endsWith('/generate-batch'));
  assert.equal(submitted.length,1);
  assert.equal(submitted[0].headers['X-TTS-Planner'],version);
  assert.deepEqual(submitted[0].body[field],{profile_id:'site-workflow',profile_version:9,scope_token:'digest',consent:true});
  assert.ok(!calls.some(c=>c.path.endsWith('/preview')&&(c.body?.cosy_auto||c.body?.narration_auto)));
});
test('a held clip can be accepted once after playback ends, with the exact audio digest',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const digest='a'.repeat(64),calls=[];
  const report={summary:{checked:0,phase:'review',issue:'missing',current_part:1,extra_tts:2,repair_limit:2,readings:1,replaced:0,requests:9},
    total:1,review:{passage:'测试用短句',digest,part:1},choices:[]};
  const api={async request(path,o){
    assert.equal(path,'/jobs/{id}/narration');
    if(!o.body)return report;
    calls.push(JSON.parse(o.body));return {status:'queued'};
  }};
  let refreshed=0;
  const ui=await mount(t,h(NarrationReport,{api,id:'j',title:'测试',refresh:()=>refreshed++,close:noop}));
  assert.match(ui.text(),/第 1 段.*疑似漏读/);
  const ok='保留这段原音并继续',clip=ui.all('audio')[0];
  assert.equal(ui.button(ok).props.disabled,true);
  assert.equal(clip.props.src,'/api/v1/jobs/j/narration/'+digest+'/preview');
  assert.equal(clip.props.preload,'none');
  assert.equal(clip.props.onPlaying,undefined);
  await act(async()=>clip.props.onEnded());
  await ui.click(ok,true);
  assert.deepEqual(calls,[{digest,part:1,accept_original:true}]);
  assert.equal(refreshed,1);
});

test('the administrator caps extra synthesis on the workflow without calling a provider or exposing a key',async t=>{
  const {WorkflowEditor}=await import('../src/pages/admin/WorkflowEditor.tsx');
  const {api}=fixture(),request=api.request,writes=[];
  const settings={mode:'standard',segment:null,annotate:null,analyze:null,transcribe:false,tones:false,acoustic:true,listen:'off',limit:3,retake:true};
  const local={service:'local',model:''};
  const input={version:11,settings,stt:{alignment:local,manual:local,automatic:local}};
  api.request=async(path,o={})=>{
    if(path==='/admin/stt')return request(path,o);
    if(path==='/admin/reading-models')return {items:[saved]};
    assert.equal(path,'/admin/speech-workflow');
    if(!o.body)return input;
    assert.equal(o.method,'PUT');
    assert.equal(o.headers['If-Match'],'"11"');
    const next=JSON.parse(o.body);writes.push(next);
    return {...next,version:12};
  };
  const ui=await mount(t,h(WorkflowEditor,{api,onRevoke:noop,onDirty:noop,go:noop}));
  const selector=ui.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value===6));
  assert.equal(selector.props.value,3);
  assert.match(ui.text(),/费用非常高，仅限 OpenAI 官方 API/);
  await ui.change(selector,'2');
  assert.equal(writes.length,0);
  await ui.click('保存工作流');
  assert.deepEqual(writes,[{settings:{...settings,limit:2},stt:input.stt}]);
  assert.match(ui.text(),/工作流已保存/);
});
test('automatic jobs accept long sections only with informed approval',async t=>{
  const ui=await panel(t,undefined,{...policy,characters:12161,items:[autoChoice]});
  await ui.change(ui.planner,'smart');
  assert.match(ui.text(),/长节自动分段.*多次计费/);
  assert.equal(ui.button('加入智能优化队列').props.disabled,true);
  await ui.change(check(ui,'同意按上列步骤'),true);
  assert.equal(ui.button('加入智能优化队列').props.disabled,false);
});
test('retake reports label applicable pronunciation methods and hide unsupported seeds',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const api={async request(){return {
    summary:{checked:4,phase:'complete',issue:'pronunciation',current_part:null,extra_tts:6,repair_limit:6,readings:0,replaced:4,requests:29},
    total:4,review:null,choices:[
      {part:1,issue:'pronunciation',manual:false,split:false,seed:110,attempt:1,reading_method:'qwen_retake'},
      {part:2,issue:'pronunciation',manual:false,split:false,seed:256,attempt:2,reading_method:'qwen_homophone'},
      {part:3,issue:'phrasing',manual:false,split:true,seed:null,attempt:1,reading_method:null},
      {part:4,issue:'pronunciation',manual:false,split:false,seed:512,attempt:2,reading_method:'qwen_particle'}
    ]};}};
  const ui=await mount(t,h(NarrationReport,{api,id:'r',title:'样例',close:noop,refresh:noop}));
  assert.match(ui.text(),/带调拼音.*110.*同音同调字.*256.*第 1 轮分句.*轻声替读.*512/);
  assert.doesNotMatch(ui.text(),/种子 null|自动注音 0|不完整/);
});
test('a CosyVoice phrasing retake identifies when only AI readings were removed',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const api={async request(){return {
    summary:{checked:1,phase:'complete',issue:'phrasing',current_part:null,extra_tts:1,repair_limit:3,readings:2,replaced:1,requests:7},
    total:1,review:null,choices:[
      {part:1,issue:'phrasing',manual:false,split:false,seed:579,attempt:1,reading_method:'cosy_without_hints'}
    ]};}};
  const ui=await mount(t,h(NarrationReport,{api,id:'r',title:'样例',close:noop,refresh:noop}));
  assert.match(ui.text(),/第 1 轮重读.*未用 AI 注音.*579/);
  assert.doesNotMatch(ui.text(),/手动保留原段|不完整/);
});
test('a completed recording opens its own narration report independently from any subsequent STT checks',async t=>{
  const {QualityHost,QualityLink}=await import('../src/features/tts/QualityReport.tsx');
  const api={async request(path,o){
    assert.equal(path,'/jobs/{id}/narration');assert.equal(o.pathParams.id,'id');
    return {summary:{checked:1,phase:'complete',issue:'phrasing',current_part:null,extra_tts:3,repair_limit:4,readings:3,replaced:1,requests:11},
      total:1,review:null,choices:[{part:1,issue:'phrasing',manual:false,split:true,seed:550,attempt:2}]};
  }};
  const ui=await mount(t,h(QualityHost,{api,refresh:noop},h(QualityLink,{id:'id',title:'样例',narration:true})));
  await ui.click('自动朗读报告 ›');
  assert.match(ui.text(),/第 1 段.*断句存疑.*第 2 轮分句.*550/);
  assert.ok(!ui.all('audio').some(el=>el.props['data-review-audio']));
  assert.equal(ui.button('保留这段原音并继续'),undefined);
});

test('review evidence distinguishes incomplete tones from a confirmed omission, and pins the selected recording',async t=>{
  const {Reviews,reviewPage}=await import('../src/pages/reviews/Reviews.tsx');
  const previous=globalThis.location;
  globalThis.location={search:'?job=abc'};
  t.after(()=>{globalThis.location=previous;});
  const evidence={transcript:'exact',tones:{aligned:false,partial:true,compared:3,
    issues:[{offset:1,expected:'hang2',heard:'xing2',explicit:true}]}};
  const take={attempt:0,digest:'a'.repeat(64),issue:'uncertain',score:90,seed:null,manual:false,split:false,reading_method:null,duration_ms:2200,evidence};
  const second={...take,attempt:2,digest:'b'.repeat(64),issue:'pronunciation',seed:55};
  const part={job_id:'abc',part:2,before:'刚才，',passage:'银行开门。',after:'她走进去。',book:'书名',chapter:'章名',section:'节名',
    model:'cosyvoice',current:true,remaining:3,takes:[take,second]};
  const list={items:[part],next:null};
  assert.throws(()=>reviewPage(list,'other'));
  assert.throws(()=>reviewPage({...list,items:[part,part]},''));
  for(const bad of [{transcript:'bogus'},{tones:{...evidence.tones,aligned:true}},{tones:{...evidence.tones,issues:[{...evidence.tones.issues[0],offset:9}]}}]){
    assert.throws(()=>reviewPage({items:[{...part,takes:[{...take,evidence:bad}]}],next:null},'abc'));
  }
  const writes=[];
  const api={async request(path,o){
    if(!o.body){assert.deepEqual(o.query,{job:'abc'});return list;}
    assert.equal(path,'/narration-reviews/{id}/{part}');assert.deepEqual(o.pathParams,{id:'abc',part:'2'});
    writes.push(JSON.parse(o.body));return {status:'queued'};
  }};
  const ui=await mount(t,h(Reviews,{api}));
  assert.match(ui.text(),/读音存疑.*转写与原文相符.*仅部分对齐.*「行」注音 háng，识别为 xíng/);
  const audio=ui.all('audio')[1];
  assert.equal(audio.props.src,'/api/v1/narration-reviews/abc/2/2/'+second.digest);
  assert.equal(ui.button('采用自动重读 2').props.disabled,false);
  await act(async()=>audio.props.onEnded());
  assert.equal(ui.button('采用原版').props.disabled,false);
  await ui.click('采用自动重读 2',true);
  assert.deepEqual(writes,[{action:'accept',attempt:2,digest:second.digest}]);
  assert.match(ui.text(),/复核完毕，已排队拼接/);
});
test('manual regeneration needs a fresh explicit confirmation and the current remaining count',async t=>{
  const {Reviews}=await import('../src/pages/reviews/Reviews.tsx');
  const previous=globalThis.location,oldWindow=globalThis.window;
  let confirm=false;
  globalThis.location={search:''};
  globalThis.window={confirm:()=>confirm};
  t.after(()=>{globalThis.location=previous;globalThis.window=oldWindow;});
  const take={attempt:0,digest:'f'.repeat(64),issue:'uncertain',score:90,seed:null,manual:false,split:false,reading_method:null,duration_ms:2200};
  const part={job_id:'abc',part:2,before:'',passage:'银行开门。',after:'',book:'书名',chapter:'章名',section:'节名',
    model:'cosyvoice',current:true,remaining:2,takes:[take]};
  const writes=[];
  const api={async request(path,o){
    if(!o.body)return {items:[part],next:null};
    writes.push(JSON.parse(o.body));return {status:'queued'};
  }};
  const ui=await mount(t,h(Reviews,{api}));
  await ui.change(ui.all('input').find(el=>el.props.placeholder==='银行 - hang2'),' 银行 - hang2 ');
  await ui.click('生成新候选');
  assert.equal(writes.length,0);
  confirm=true;
  await ui.click('生成新候选',true);
  assert.deepEqual(writes,[{action:'regenerate',attempt:0,digest:take.digest,remaining:2,rule:'银行 - hang2',confirm_synthesis:true}]);
});

function pendingPart(part,extra={}){
  const take={attempt:0,digest:String(part%10).repeat(64),issue:'uncertain',score:90,seed:null,manual:false,split:false,reading_method:null,duration_ms:2400,
    evidence:{transcript:'exact',tones:{aligned:false,partial:false,compared:0,issues:[]},signal:{duration_ms:2400,longest_gap_ms:80,characters_per_second:4.2,suspicious:false}}};
  return {part,job_id:'abc',before:'',passage:'银行开门。',after:'',book:'书名',chapter:'章名',section:'节名',
    model:'cosyvoice',current:true,remaining:3,takes:[take],...extra};
}

async function queueReview(t,jobs,request){
  const {QualityHost,QualityLink}=await import('../src/features/tts/QualityReport.tsx');
  const calls=[];
  let refreshes=0;
  const api={async request(path,o){
    calls.push({path,query:o.query,id:o.pathParams?.id,body:o.body&&JSON.parse(o.body)});
    return request(path,o);
  }};
  const ui=await mount(t,h(QualityHost,{api,refresh:()=>refreshes++},jobs.map(job=>h(QualityLink,{key:job.id,job}))));
  return {...ui,calls,refreshes:()=>refreshes};
}
const heldJob=(id,pending,astra=pending)=>({
  id,section_title:'序章',model_display_name:id==='cosy'?'CosyVoice 3':'Qwen3-TTS',status:'paused',control:null,
  chunks_done:pending+1,chunks_total:pending+1,
  automatic:{phase:'review',current_part:1,checked:pending+1,review_counts:{pending,astra}},
});

test('queue opens the exact held job, reads all pages on demand and never bills on preview or cancel',async t=>{
  const jobs=[heldJob('cosy',56),heldJob('qwen',53)];
  const ui=await queueReview(t,jobs,async(path,o)=>{
    if(o.body)return {status:'queued'};
    const id=o.query.job,start=Number(o.query.after??0),n=id==='cosy'?56:53;
    const items=Array.from({length:n},(_,i)=>pendingPart(i+1,{job_id:id,model:id==='cosy'?'cosyvoice':'qwen3-tts',listen_version:9}));
    items[0].takes.push(...[1,2].map(attempt=>({...items[0].takes[0],attempt})));
    return {items:items.slice(start,start+20),next:start+20<n?start+20:null};
  });
  assert.deepEqual(ui.calls,[]);
  assert.deepEqual(ui.all('a').map(a=>a.props.href),['/reviews?job=cosy','/reviews?job=qwen']);
  assert.doesNotMatch(ui.text(),/待复核 · 第 1 段/);
  await ui.click('Astra 自动选择（56）');
  assert.deepEqual(ui.calls.map(c=>c.query),[{job:'cosy'},{job:'cosy',after:'20'},{job:'cosy',after:'40'}]);
  assert.match(ui.text(),/CosyVoice 3 · 共 56 段，58 份录音.*费用非常高.*low.*最多 59 次/);
  await ui.click('取消');
  assert.ok(ui.calls.every(c=>c.path==='/narration-reviews'&&!c.body));
  await ui.click('Astra 自动选择（53）');
  assert.match(ui.text(),/Qwen3-TTS · 共 53 段/);
  await ui.click('确认发送并自动选择',true);
  assert.equal(ui.calls.length,7);
  const write=ui.calls.at(-1);
  assert.equal(write.path,'/narration-reviews/{id}/listen');
  assert.equal(write.id,'qwen');
  assert.equal(write.body.selections.length,53);
  assert.equal(write.body.selections[0].last_attempt,2);
  assert.equal(write.body.workflow_version,9);
  assert.equal(write.body.confirm_openai_audio,true);
  assert.equal(ui.refreshes(),1);
  assert.equal(ui.all('dialog').length,0);
});

test('queue keeps manual access when listening is off and distinguishes legacy review and completed jobs',async t=>{
  const legacy=heldJob('old',1),done={...heldJob('done',3),status:'completed'};
  delete legacy.automatic.review_counts;
  const ui=await queueReview(t,[heldJob('cosy',56,0),legacy,done],async()=>{throw Error('unexpected read');});
  assert.doesNotMatch(ui.text(),/Astra 自动选择/);
  assert.deepEqual(ui.all('a').map(a=>a.props.href),['/reviews?job=cosy']);
  assert.match(ui.text(),/待复核 56 段.*报告.*待复核 · 第 1 段.*优化完成/);
  assert.deepEqual(ui.calls,[]);
});

test('queue never submits partially read, changed, revoked, mixed-version or foreign selections',async t=>{
  const take=(part,extra={})=>pendingPart(part,{job_id:'cosy',listen_version:11,...extra});
  for(const last of [null,take(2,{listen_version:null}),take(2,{listen_version:12}),take(1),take(2,{job_id:'other'}),take(2,{model:'qwen3-tts'})]){
    const ui=await queueReview(t,[heldJob('cosy',2)],async()=>({items:last?[take(1),last]:[take(1)],next:null}));
    await ui.click('Astra 自动选择（2）');
    assert.equal(ui.button('确认发送并自动选择'),undefined);
    assert.match(ui.text(),/权限已变化|无法读取最新候选/);
    assert.equal(ui.calls.length,1);
  }
});

test('only eligible takes are offered and an unknown submission result cannot be resent in place',async t=>{
  const items=[pendingPart(2,{job_id:'qwen',model:'qwen3-tts',listen_outcome:'undecided'}),
    pendingPart(4,{job_id:'qwen',model:'qwen3-tts',listen_version:11,current:false})];
  const ui=await queueReview(t,[heldJob('qwen',2,1)],async(path,o)=>{
    if(o.body)throw new Error('lost response');
    return {items,next:null};
  });
  await ui.click('Astra 自动选择（1）');
  assert.match(ui.text(),/共 1 段，1 份录音.*第 4 段/);
  await ui.click('确认发送并自动选择',true);
  assert.equal(ui.calls.length,2);
  assert.deepEqual(ui.calls[1].body.selections.map(t=>t.part),[4]);
  assert.match(ui.text(),/不会自动重发/);
  assert.equal(ui.button('确认发送并自动选择'),undefined);
});

test('queue progress can replace the live summary before the listening request resolves',async t=>{
  const job=heldJob('cosy',1);
  const {jobPresentation}=await import('../src/features/queue/data.ts');
  let resolve;
  const answer=new Promise(done=>{resolve=done;});
  const ui=await queueReview(t,[job],async(path,o)=>{
    if(!o.body)return {items:[pendingPart(1,{job_id:job.id,listen_version:7})],next:null};
    job.automatic={phase:'listen',checked:2,current_part:1};
    job.status='queued';
    return answer;
  });
  await ui.click('Astra 自动选择（1）');
  await ui.click('确认发送并自动选择',true);
  assert.equal(ui.button('正在提交…').props.disabled,true);
  assert.equal(jobPresentation(job).title,'Astra 排队中');
  assert.equal(jobPresentation({...job,status:'running'}).title,'Astra 听审中');
  assert.equal(jobPresentation({...job,status:'running',control:'cancel'}).title,'正在取消');
  await act(async()=>resolve({status:'queued'}));
  assert.equal(ui.all('dialog').length,0);
  assert.equal(ui.refreshes(),1);
  assert.equal(ui.calls.length,2);
});

test('a changed workflow after preview requires a fresh approval and preflight cancellation stops pagination',async t=>{
  const item=pendingPart(1,{job_id:'cosy',listen_version:15});
  const ui=await queueReview(t,[heldJob('cosy',1)],async(path,o)=>{
    if(o.body)throw new ApiError('http','changed',412);
    return {items:[item],next:null};
  });
  await ui.click('Astra 自动选择（1）');
  await ui.click('确认发送并自动选择');
  assert.match(ui.text(),/权限已变化/);
  assert.equal(ui.button('确认发送并自动选择'),undefined);
  let resolve;
  const pending=await queueReview(t,[heldJob('cosy',2)],()=>new Promise(done=>{resolve=done;}));
  await pending.click('Astra 自动选择（2）');
  assert.equal(pending.button('确认发送并自动选择'),undefined);
  await pending.click('取消');
  await act(async()=>resolve({items:[item],next:1}));
  assert.equal(pending.calls.length,1);
  assert.equal(pending.all('dialog').length,0);
});

test('when a submitted queue button disappears focus follows its report without overriding a new target',async t=>{
  const {ConfirmBatch}=await import('../src/features/tts/ReviewConfirmation.tsx');
  const previous=globalThis.document,element=globalThis.HTMLElement;
  t.after(()=>{globalThis.document=previous;globalThis.HTMLElement=element;});
  globalThis.HTMLElement=class {};
  for(const moved of [false,true]){
    const trigger=Object.assign(new HTMLElement(),{isConnected:true});
    const body={},other={},report={focus(){document.activeElement=report;}};
    globalThis.document={body,activeElement:trigger,querySelector:()=>null};
    const dialog={
      contains:()=>false,querySelector:()=>null,
      showModal(){document.activeElement=this;},
      close(){
        document.activeElement=trigger;
        queueMicrotask(()=>{trigger.isConnected=false;document.activeElement=moved?other:body;});
      },
    };
    let tree;
    await act(async()=>{tree=create(h(ConfirmBatch,{cancel:noop,commit:noop,fallbackFocus:()=>report}),
      {createNodeMock:el=>el.type==='dialog'?dialog:null});});
    await act(async()=>tree.unmount());
    assert.equal(document.activeElement,moved?other:report);
  }
});
async function pendingUI(t,items,search='?job=abc',request){
  const {Reviews}=await import('../src/pages/reviews/Reviews.tsx');
  const previous=globalThis.location,oldWindow=globalThis.window;
  let confirm=false;
  const prompts=[],writes=[],reads=[];
  globalThis.location={search};
  globalThis.window={confirm:message=>{prompts.push(message);return confirm;}};
  t.after(()=>{globalThis.location=previous;globalThis.window=oldWindow;});
  const api={async request(path,o){
    if(o.body){
      const body=JSON.parse(o.body);writes.push({path,id:o.pathParams.id,body});
      if(request)return request();
      return {status:path.endsWith('/listen')?'queued':'paused'};
    }
    reads.push(o.query);
    const start=Number(o.query.after??0);
    return {items:items.slice(start,start+20),next:start+20<items.length?start+20:null};
  }};
  return {...await mount(t,h(Reviews,{api})),reads,writes,prompts,approve:()=>{confirm=true;}};
}

test('direct adoption is available even after a playback error and requires confirmation if unheard',async t=>{
  const ui=await pendingUI(t,[pendingPart(1)]);
  const audio=ui.all('audio')[0];
  assert.equal(audio.props.preload,'none');
  assert.ok(ui.button('试听'));
  assert.equal(ui.button('Astra 自动选择（1）'),undefined);
  await act(async()=>audio.props.onError());
  assert.ok(ui.button('重试'));
  await ui.click('采用原版');
  assert.match(ui.prompts[0],/第 1 段.*原版.*尚未听完/);
  assert.equal(ui.writes.length,0);
  ui.approve();
  await ui.click('采用原版',true);
  assert.equal(ui.writes.length,1);
  assert.deepEqual(ui.writes[0].body,{action:'accept',attempt:0,digest:'1'.repeat(64)});
});

test('job-scoped filtering loads every page and an explicit batch excludes higher-risk originals',async t=>{
  const items=Array.from({length:56},(_,i)=>pendingPart(i+1));
  for(const [i,item] of items.entries())if(i%3!==0)item.takes[0].evidence.transcript='missing';
  items[3].takes[0].evidence.signal.suspicious=true;
  items[6].takes[0].evidence.tones={partial:true,aligned:false,compared:1,issues:[{offset:1,heard:'xing2',expected:'hang2',explicit:true}]};
  delete items[9].takes[0].evidence.signal;
  const ui=await pendingUI(t,items);
  assert.deepEqual(ui.reads,[{job:'abc'},{job:'abc',after:'20'},{job:'abc',after:'40'}]);
  await ui.click('全选当前 56 段');
  const filter=ui.all('select')[0];
  await ui.change(filter,'tones');
  assert.equal(ui.button('批量采用原版（56）'),undefined);
  await ui.click('全选当前 16 段');
  await ui.click('批量采用原版（16）');
  await ui.click('取消');
  assert.equal(ui.writes.length,0);
  await ui.click('批量采用原版（16）');
  await ui.click('确认采用原版',true);
  assert.equal(ui.writes.length,1);
  const {path,body,id}=ui.writes[0];
  assert.equal(path,'/narration-reviews/{id}/originals');
  assert.equal(id,'abc');
  assert.equal(body.confirm_originals,true);
  assert.deepEqual(body.selections.map(x=>x.part),[1,13,16,19,22,25,28,31,34,37,40,43,46,49,52,55]);
  assert.match(ui.text(),/40 段待复核/);
});

test('existing Astra review is version-bound, opt-in and limited to eligible selected takes',async t=>{
  const one=pendingPart(1,{listen_version:9,current:false});
  one.takes.push({...one.takes[0],attempt:3,manual:true,digest:'c'.repeat(64)});
  const ui=await pendingUI(t,[one,pendingPart(2,{listen_version:9}),pendingPart(3,{listen_outcome:'undecided'})]);
  assert.ok(ui.button('Astra 自动选择（2）'));
  await ui.change(ui.all('input').find(n=>n.props['aria-label']==='选择第 1 段'),true);
  await ui.click('Astra 自动选择（1）');
  assert.match(ui.text(),/共 1 段，2 份录音.*GPT-6.3 Astra.*费用非常高.*OpenAI 官方 API.*low.*最多 2 次/);
  await ui.click('取消');
  assert.equal(ui.writes.length,0);
  await ui.click('Astra 自动选择（1）');
  await ui.click('确认发送并自动选择',true);
  assert.deepEqual(ui.writes,[{path:'/narration-reviews/{id}/listen',id:'abc',body:{
    workflow_version:9,confirm_openai_audio:true,selections:[{part:1,digest:'1'.repeat(64),last_attempt:3}]}}]);
  assert.match(ui.text(),/已提交 1 段给 Astra/);
});

test('all-jobs inbox never offers cross-job batch actions, even for a shared workflow',async t=>{
  const ui=await pendingUI(t,[pendingPart(1,{listen_version:7}),pendingPart(1,{listen_version:7,job_id:'second'})],'');
  assert.ok(!ui.text().includes('Astra 自动选择')&&!ui.text().includes('全选当前'));
  assert.equal(ui.all('input').filter(el=>el.props.type==='checkbox').length,0);
  assert.ok(ui.all('a').some(n=>n.props.href==='/reviews?job=second'));
});

test('strict and lenient alignment are independent of low effort cloud review',async t=>{
  const {WorkflowSteps}=await import('../src/pages/admin/WorkflowSteps.tsx');
  const {workflowData}=await import('../src/pages/admin/workflow-data.ts');
  const settings={mode:'standard',segment:null,annotate:null,analyze:null,transcribe:false,tones:true,acoustic:true,listen:'fallback',limit:2,retake:true};
  const local={service:'local',model:''};
  const input={version:2,settings,stt:{alignment:local,manual:local,automatic:local}};
  for(const tone_policy of [null,'soft',false])assert.throws(()=>workflowData({...input,settings:{...settings,tone_policy}}));
  const patches=[];
  const ui=await mount(t,h(WorkflowSteps,{settings,services:[saved],catalog:{},go:noop,discover:noop,patch:p=>patches.push(p)}));
  const selector=ui.all('select').find(n=>n.props['aria-label']==='拼音未完整对齐时');
  assert.equal(selector.props.value,'lenient');
  assert.match(ui.text(),/同时开启.*否则仍按严格方式处理.*推理强度固定为低（low）/);
  await ui.change(selector,'strict');
  assert.deepEqual(patches,[{tone_policy:'strict'}]);
});
test('the STT editor routes three purposes separately and saving never tests the cloud',async t=>{
  const {WorkflowEditor}=await import('../src/pages/admin/WorkflowEditor.tsx');
  const {api}=fixture(),request=api.request,writes=[];
  const settings={mode:'standard',segment:null,annotate:null,analyze:null,transcribe:false,tones:false,acoustic:true,listen:'off',limit:3,retake:true};
  const local={service:'local',model:''};
  const input={version:11,settings,stt:{alignment:local,manual:local,automatic:local}};
  api.request=async(path,o={})=>{
    if(path==='/admin/stt')return request(path,o);
    if(path==='/admin/reading-models')return {items:[{...saved,shared:true}]};
    assert.equal(path,'/admin/speech-workflow');
    if(!o.body)return input;
    const next=JSON.parse(o.body);writes.push(next);
    return {settings:next.settings,stt:next.stt,version:12};
  };
  const ui=await mount(t,h(WorkflowEditor,{api,routing:true,onRevoke:noop,onDirty:noop,go:noop}));
  const byLabel=(tag,name)=>ui.all(tag).find(c=>c.props['aria-label']===name);
  await ui.change(byLabel('select','智能工作流服务'),'openai');
  assert.equal(byLabel('input','智能工作流模型').props.value,'gpt-transcribe');
  await ui.change(byLabel('input','智能工作流模型'),'selected-stt');
  await ui.change(byLabel('select','手动质检服务'),'openai');
  assert.equal(byLabel('input','手动质检模型').props.readOnly,true);
  assert.equal(byLabel('select','逐词跟读服务').props.value,'local');
  assert.equal(ui.button('编辑配置').props.disabled,true);
  const permission=byLabel('button','允许生成音频质检');
  assert.equal(permission.props['aria-checked'],true);
  await act(async()=>permission.props.onClick());
  assert.equal(writes.length,0);
  await ui.click('保存用途');
  assert.deepEqual(writes,[{settings,allow_quality:false,stt:{
    alignment:local,manual:{service:'openai',model:'whisper-1'},automatic:{service:'openai',model:'selected-stt'}}}]);
});
test('changing required to standard warns before save and ordinary generation omits the smart grant',async t=>{
  const {WorkflowEditor}=await import('../src/pages/admin/WorkflowEditor.tsx');
  const {api}=fixture(),request=api.request,writes=[];
  const settings={mode:'required',segment:null,annotate:null,analyze:null,transcribe:true,tones:false,acoustic:true,listen:'off',limit:1,retake:true};
  const local={service:'local',model:''},stt={alignment:local,manual:local,automatic:local};
  api.request=async(path,o={})=>{
    if(path==='/admin/stt')return request(path,o);
    if(path==='/admin/reading-models')return {items:[]};
    assert.equal(path,'/admin/speech-workflow');
    if(!o.body)return {version:12,settings,stt};
    const next=JSON.parse(o.body);writes.push(next);
    return {...next,version:13};
  };
  const editor=await mount(t,h(WorkflowEditor,{api,onRevoke:noop,onDirty:noop,go:noop}));
  const mode=editor.all('select').find(s=>s.props.value==='required');
  await editor.change(mode,'standard');
  assert.match(editor.text(),/保存生成方式会撤销.*资源管理/);
  assert.equal(writes.length,0);
  await editor.click('撤销');
  assert.doesNotMatch(editor.text(),/保存生成方式会撤销/);
  await editor.change(mode,'standard');
  await editor.click('保存工作流');
  assert.deepEqual(writes,[{settings:{...settings,mode:'standard'},stt}]);
  assert.doesNotMatch(editor.text(),/保存生成方式会撤销/);
  const flow={...workflow(1),mode:writes[0].settings.mode,version:13,listen:'off',finish:'local',
    steps:['语音合成','本地转写','文字分析'],quick_steps:['语音合成','本地转写'],text_judge:'local · fixture'};
  const ui=await panel(t,undefined,{...policy,characters:12398},flow,false);
  assert.equal(ui.planner.props.value,'');
  assert.equal(ui.planner.props.disabled,false);
  assert.ok(ui.planner.findAllByType('option').some(o=>o.props.value==='smart'));
  assert.equal(ui.button('加入智能优化队列'),undefined);
  await ui.click('加入生成队列');
  const [job]=ui.calls.filter(c=>c.path.endsWith('/generate'));
  assert.equal(job.body.cosy_auto,undefined);
  assert.equal(job.body.narration_auto,undefined);
  assert.equal(job.headers?.['X-TTS-Planner'],undefined);
  assert.equal(ui.reading.length,0);
});
test('a required workflow cannot be bypassed in the generator or approve an unavailable service',async t=>{
  const ui=await panel(t,undefined,policy,{...workflow(),mode:'required'});
  assert.equal(ui.planner.props.value,'smart');
  assert.equal(ui.planner.props.disabled,true);
  assert.equal(ui.button('加入智能优化队列').props.disabled,true);
  assert.match(ui.text(),/管理员要求.*GPT-6.3 Astra 听审非常昂贵/);
  await ui.change(check(ui,'同意按上列步骤'),true);
  assert.equal(ui.button('加入智能优化队列').props.disabled,false);
  const unavailable=await panel(t,undefined,policy,{...workflow(),mode:'required',ready:false,steps:[]});
  assert.match(unavailable.text(),/智能工作流暂不可用/);
  assert.equal(unavailable.button('加入智能优化队列').props.disabled,true);
  assert.equal(check(unavailable,'同意按上列步骤'),undefined);
});
test('switching a local provider address clears typed credentials and never redirects a saved key',async t=>{
  const service={...saved,service:'local',model:'qwen/local',base_url:'http://studio.invalid/v1'};
  const reads=[];
  const api={async request(path,o={}){
    reads.push([path,o.method]);assert.equal(path,'/admin/reading-models');return {items:[service]};
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  await ui.click('编辑');
  const field=type=>ui.all('input').find(i=>i.props.type===type);
  await ui.change(field('password'),'different-draft');
  await ui.change(field('url'),'http://other.invalid/v1');
  assert.equal(field('password').props.value,'');
  assert.match(ui.text(),/地址已更改/);
  assert.equal(ui.button('验证密钥并获取模型').props.disabled,true);
  assert.equal(ui.button('保存连接').props.disabled,true);
  assert.equal(reads.length,1);
});
const host='http://phonemes.invalid:3916';
const detector={...saved,service:'hanziflow',name:'HanziFlow',model:'hanziflow',has_api_key:false,shared:true,base_url:host};
test('a new HanziFlow connection previews the actual URL and saves the correct base without a key or a probe',async t=>{
  const writes=[];
  const api={async request(path,o={}){
    assert.equal(path,'/admin/reading-models');
    if(!o.body)return {items:[]};
    writes.push(JSON.parse(o.body));return {...detector,base_url:host+'/v1',version:1};
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  await ui.click('连接 HanziFlow');
  const url=()=>ui.all('input').find(i=>i.props.type==='url');
  for(const [input,expected] of [[host,host+'/v1'],[host+'/',host+'/v1'],[host+'/v1',host+'/v1'],
    [host+'/v1/pronunciations/',host+'/v1'],[host+'/custom/api',host+'/custom/api'],
    [host+'/pronunciations',host],['https://[fd00::1]:3916','https://[fd00::1]:3916/v1']]){
    await ui.change(url(),input);
    assert.ok(ui.text().includes('实际请求地址 '+expected+'/pronunciations'),input);
    assert.doesNotMatch(ui.text(),/pronunciations\/pronunciations|云端用量/);
  }
  await ui.change(url(),host+'/v1?key=private');
  assert.equal(ui.button('保存连接').props.disabled,true);
  assert.doesNotMatch(ui.text(),/实际请求地址|private/);
  await ui.change(url(),host);
  assert.equal(writes.length,0);
  assert.equal(ui.button('保存连接').props.disabled,false);
  await act(async()=>ui.all('form')[0].props.onSubmit({preventDefault:noop}));
  assert.equal(writes.length,1);
  assert.equal(writes[0].base_url,host+'/v1');
  assert.equal(writes[0].api_key,undefined);
});
test('a saved root-level detector keeps its route and requires explicit correction and a fresh key',async t=>{
  const api={async request(path,o={}){
    assert.ok(!o.body);return {items:[{...detector,has_api_key:true}]};
  }};
  const ui=await mount(t,h(ReadingModelsCard,{api,onRevoke:noop}));
  await ui.click('编辑');
  assert.ok(ui.text().includes(host+'/pronunciations'));
  assert.equal(ui.button('保存连接').props.disabled,false);
  await ui.change(ui.all('input').find(i=>i.props.type==='password'),'temporary');
  await ui.click('补上 /v1');
  assert.ok(ui.text().includes(host+'/v1/pronunciations'));
  assert.equal(ui.all('input').find(i=>i.props.type==='password').props.value,'');
  assert.equal(ui.button('保存连接').props.disabled,true);
  assert.match(ui.text(),/重新输入密钥/);
});
test('both HanziFlow test buttons show the destination, isolate probe failures and distinguish uncertain alignment from connectivity',async t=>{
  const {WorkflowEditor}=await import('../src/pages/admin/WorkflowEditor.tsx');
  const previous=globalThis.window,dialogs=[],sent=[];
  let consent=false,code='WORKFLOW_CONNECT';
  globalThis.window={confirm:message=>{dialogs.push(message);return consent;}};
  t.after(()=>{globalThis.window=previous;});
  const {api}=fixture(),request=api.request;
  const local={service:'local',model:''};
  const settings={mode:'standard',segment:null,annotate:null,analyze:null,transcribe:false,tones:true,acoustic:true,listen:'off',limit:2,retake:true};
  const client=createApiClient({getCsrf:()=> 'fixture'},'https://test.invalid',async(url,opts)=>{
    sent.push([url.pathname,opts.headers.get('If-Match'),JSON.parse(opts.body)]);
    return Response.json(code?{error:{code,message:'untrusted error detail'}}:
      {message:'服务已响应，测试音频未能可靠对齐',latency_ms:754},{status:code?502:200});
  });
  api.request=async(path,options)=>{
    if(path==='/admin/stt')return request(path,options);
    if(path==='/admin/speech-workflow')return {version:7,settings,stt:{alignment:local,manual:local,automatic:local}};
    if(path==='/admin/reading-models')return {items:[{...detector,base_url:host+'/v1'}]};
    return client.request(path,options);
  };
  for(const [component,button] of [[ReadingModelsCard,'测试发音检测'],[WorkflowEditor,'测试 HanziFlow']]){
    const ui=await mount(t,h(component,{api,onRevoke:noop,onDirty:noop,go:noop}));
    const before=sent.length;
    consent=false;await ui.click(button);
    assert.ok(dialogs.at(-1).includes(host+'/v1/pronunciations'));
    assert.equal(sent.length,before);
    consent=true;
    for(const [failure,expected] of [['WORKFLOW_CONNECT',/无法连接 HanziFlow.*出口 IP/],['READING_AI_REQUEST',/核对接口路径.*\/v1\/pronunciations/],
      ['READING_AI_AUTH',/拒绝访问.*白名单/],['READING_AI_TIMEOUT',/HanziFlow 响应超时/],[null,/HanziFlow 已连通.*未能可靠对齐.*754 毫秒/]]){
      code=failure;
      await ui.click(button);
      assert.match(ui.text(),expected);
      assert.doesNotMatch(ui.text(),/untrusted error detail|请求未完成|Chat Completions/);
      assert.deepEqual(sent.at(-1),['/api/v1/admin/speech-workflow/test/hanziflow','"7"',{consent:true}]);
    }
    assert.equal(sent.length,before+5);
  }
});
test('cloud listening has a separate official-only switch and never changes the chosen text model',async t=>{
  const {WorkflowEditor}=await import('../src/pages/admin/WorkflowEditor.tsx');
  const {api}=fixture(),request=api.request,writes=[];
  const text={service:'local',model:'example/text'};
  const settings={mode:'standard',segment:text,annotate:null,analyze:null,transcribe:false,tones:false,acoustic:true,listen:'off',limit:2,retake:true};
  const local={service:'local',model:''};
  const input={version:11,settings,stt:{alignment:local,manual:local,automatic:local}};
  const services=[{...saved,id:'l',service:'local',name:'Local',base_url:'http://speech.invalid/v1',model:text.model}];
  api.request=async(path,o={})=>{
    if(path==='/admin/stt')return request(path,o);
    if(path==='/admin/reading-models')return {items:services};
    assert.equal(path,'/admin/speech-workflow');
    if(!o.body)return input;
    const next=JSON.parse(o.body);writes.push(next);
    return {...next,version:12};
  };
  const element=()=>h(WorkflowEditor,{api,onRevoke:noop,onDirty:noop,go:noop});
  const sw=ui=>ui.all('button').find(b=>b.props['aria-label']==='额外听审 · GPT-6.3 Astra');
  const localOnly=await mount(t,element());
  assert.equal(sw(localOnly).props.disabled,true);
  assert.match(localOnly.text(),/云端听审已关闭/);
  services.push(saved);
  const ui=await mount(t,element());
  assert.equal(sw(ui).props['aria-checked'],false);
  await act(async()=>sw(ui).props.onClick());
  const timing=ui.all('select').find(s=>s.props.value==='fallback');
  assert.deepEqual(timing.findAllByType('option').map(n=>n.props.value),['fallback','suspect','always']);
  assert.match(ui.text(),/额外听审使用 GPT-6.3 Astra（最后兜底）.*仅限 OpenAI 官方 API.*费用非常高/);
  await ui.change(timing,'suspect');
  assert.match(ui.text(),/一旦检测到疑点/);
  await ui.change(timing,'always');
  assert.match(ui.text(),/每段都发送/);
  assert.equal(writes.length,0);
  await ui.click('保存工作流');
  assert.deepEqual(writes,[{settings:{...settings,listen:'always'},stt:input.stt}]);
});


const finishPart=(n,extra={})=>pendingPart(n,{finish:'local',finish_version:9,local_retries:2,...extra});
const finishSelect=ui=>ui.all('select').find(n=>n.props['aria-label']==='处理剩余疑点');

test('both paused jobs can finish across pages without new OpenAI consent or per-take votes',async t=>{
  const jobs=[heldJob('cosy',23,0),heldJob('qwen',14,0)];
  for(const job of jobs)job.automatic.review_counts.finish=true;
  const ui=await queueReview(t,jobs,async(path,o)=>{
    if(o.body)return {status:'queued'};
    const id=o.query.job,from=Number(o.query.after??0),n=id==='cosy'?23:14;
    const items=Array.from({length:n},(_,i)=>finishPart(i+4,{
      job_id:id,model:id==='cosy'?'cosyvoice':'qwen3-tts',
      listen_outcome:i<3?'blocked':'undecided',local_retries:id==='qwen'&&i===0?1:2,
    }));
    return {items:items.slice(from,from+20),next:from+20<n?from+20:null};
  });
  assert.doesNotMatch(ui.text(),/Astra 自动选择/);
  await ui.click('自动完成剩余（23）');
  assert.match(ui.text(),/Astra 未选定 20 段.*本地检查拦下 3 段.*本次不调用 OpenAI.*最多 46 次/);
  assert.equal(finishSelect(ui).props.value,'local');
  await ui.click('取消');
  assert.ok(ui.calls.every(c=>!c.body));
  for(const n of [23,14]){
    await ui.click('自动完成剩余（'+n+'）');
    if(n===14)assert.match(ui.text(),/最多 27 次/);
    await ui.click('确认自动完成',true);
    const posted=ui.calls.at(-1);
    assert.equal(posted.path,'/narration-reviews/{id}/finish');
    assert.equal(posted.id,n===23?'cosy':'qwen');
    assert.deepEqual(posted.body,{mode:'local',workflow_version:9,confirm_finish:true,
      selections:Array.from({length:n},(_,i)=>({part:i+4,digest:String((i+4)%10).repeat(64),last_attempt:0}))});
  }
  assert.equal(ui.calls.filter(c=>c.body).length,2);
  assert.equal(ui.refreshes(),2);
});

test('local completion cannot silently add a cloud recipient to any remaining part',async t=>{
  const items=[finishPart(1,{listen_outcome:'undecided'}),finishPart(3,{listen_version:9}),finishPart(4,{listen_outcome:'blocked'})];
  const ui=await pendingUI(t,items,'?job=abc',async()=>({status:'queued'}));
  await ui.click('仅本地完成（3）');
  await ui.click('确认自动完成',true);
  assert.equal(ui.writes.length,1);
  const {path,body}=ui.writes[0];
  assert.ok(path.endsWith('/finish'));
  assert.equal(body.mode,'local');
  assert.equal(body.confirm_openai_audio,undefined);
  assert.equal(body.listen_parts,undefined);
  assert.deepEqual(body.selections.map(p=>p.part),[1,3,4]);
});

test('optional Astra allow-list excludes every already reviewed or blocked part in the same batch',async t=>{
  const items=[finishPart(1,{listen_outcome:'undecided'}),finishPart(3,{listen_version:9}),finishPart(4,{listen_outcome:'blocked'})];
  const ui=await pendingUI(t,items,'?job=abc',async()=>({status:'queued'}));
  await ui.click('Astra 自动选择（1）');
  assert.match(ui.text(),/最多 1 次听审请求.*仅发送第 3 段/);
  await ui.click('确认发送并自动选择',true);
  assert.equal(ui.writes.length,1);
  const {path,body}=ui.writes[0];
  assert.ok(path.endsWith('/finish'));
  assert.equal(body.mode,'local');
  assert.deepEqual(body.listen_parts,[3]);
  assert.equal(body.confirm_openai_audio,true);
  assert.deepEqual(body.selections.map(p=>p.part),[1,3,4]);
});

test('manual hold preserves the original listen-only workflow and selection',async t=>{
  const ui=await pendingUI(t,[finishPart(1,{listen_version:9}),finishPart(2,{listen_outcome:'undecided'})]);
  await ui.click('Astra 自动选择（1）');
  await ui.change(finishSelect(ui),'manual');
  await ui.click('确认发送并自动选择',true);
  assert.deepEqual(ui.writes,[{path:'/narration-reviews/{id}/listen',id:'abc',body:{
    workflow_version:9,confirm_openai_audio:true,selections:[{part:1,digest:'1'.repeat(64),last_attempt:0}]}}]);
});

test('exhausted retry allowance restricts completion to existing recordings',async t=>{
  const ui=await pendingUI(t,[finishPart(1,{local_retries:0,listen_outcome:'undecided'})],'?job=abc',async()=>({status:'queued'}));
  await ui.click('自动完成剩余（1）');
  assert.equal(finishSelect(ui).props.value,'best');
  assert.doesNotMatch(ui.text(),/本地重读择优/);
  await ui.click('确认自动完成');
  assert.equal(ui.writes[0].body.mode,'best');
});

test('new-task automatic completion is tied to explicit scope consent and resets on any option change',async t=>{
  const ui=await panel(t,undefined,policy,{...workflow(),finish:'local'});
  await ui.change(ui.planner,'smart');
  const agree=()=>check(ui,'同意按上列步骤');
  assert.equal(finishSelect(ui).props.value,'local');
  await ui.change(agree(),true);
  await ui.change(finishSelect(ui),'manual');
  assert.equal(agree().props.checked,false);
  await ui.change(finishSelect(ui),'local');
  assert.equal(agree().props.checked,false);
  await ui.change(agree(),true);
  await ui.click('加入智能优化队列');
  assert.equal(ui.calls.find(c=>c.path.endsWith('/generate')).body.cosy_auto.finish,'local');
});

const textJudge='local · local-judge · http://fixture.invalid';
test('quick narration binds its smaller step list to a fresh consent and keeps full analysis optional',async t=>{
  const flow={...workflow(6),steps:['音频转写','正文及检测结果分析 · local-judge'],listen:'off',finish:'local',
    quick_steps:['音频转写','音频声调检测 · HanziFlow'],text_judge:textJudge};
  const ui=await panel(t,undefined,{...policy,characters:12398},flow);
  await ui.change(ui.planner,'smart');
  const agree=()=>check(ui,'同意按上列步骤');
  assert.equal(finishSelect(ui).props.value,'quick');
  assert.match(ui.text(),/每段最多重读一轮.*额外合成 6 次.*重读通过本地检查就直接采用/);
  assert.match(ui.text(),/HanziFlow.*不逐段调用文字模型.*不再补读/);
  assert.doesNotMatch(ui.text(),/local-judge|不受整节上限限制/);
  await ui.change(agree(),true);
  await ui.change(finishSelect(ui),'text');
  assert.equal(agree().props.checked,false);
  assert.match(ui.text(),/local-judge.*多版再比较一次/);
  await ui.change(agree(),true);
  await ui.change(finishSelect(ui),'quick');
  assert.equal(agree().props.checked,false);
  await ui.change(agree(),true);
  await ui.click('加入智能优化队列');
  assert.equal(ui.calls.find(c=>c.path.endsWith('/generate')).body.cosy_auto.finish,'quick');
});

function finishingReport(){
  return {total:469,choices:[],review:null,summary:{checked:469,phase:'finishing',current_part:235,issue:'uncertain',
    replaced:104,requests:2245,extra_tts:1,repair_limit:1,readings:24,finish_tts:239,finishing:{scheduled:282,remaining:143,held:143}},
    activity:{status:'running',control:null,paused_at_ms:null,elapsed_ms:6878000,parts_ms:2520000,audio_ms:null,
      remaining_max:{requests:990,tts:283},
      requests:{planning:2,asr:702,tone:702,analysis:702,comparison:137,listening:0}}};
}

test('the open narration report follows actual remaining choices and waits for pause before allowing review',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  t.mock.timers.enable({apis:['setTimeout']});
  const report=finishingReport(),writes=[];
  let reads=0;
  const api={async request(path,o){
    if(o.method!=='POST'){reads++;return structuredClone(report);}
    writes.push({path,body:o.body&&JSON.parse(o.body)});
    if(path.endsWith('/pause'))report.activity.control='pause';
    else{
      report.activity.paused_at_ms=null;
      report.summary.phase='review';
      delete report.summary.finishing;
      delete report.activity.remaining_max;
    }
  }};
  const ui=await mount(t,h(NarrationReport,{api,id:'abc',title:'样例',close:noop,refresh:noop}));
  assert.match(ui.text(),/已选 139 \/ 282 段.*第 235 段.*还需择优 143 段.*469 \/ 469.*首轮已检查/);
  assert.match(ui.text(),/合并前片段共 42:00.*2\.73 倍/);
  assert.match(ui.text(),/最多再增加 990 次.*不超过 3235 次.*补读至多 283 次/);
  assert.match(ui.text(),/转写702 次.*声调检测702 次.*文字分析702 次.*版本比较137 次.*音频听审0 次/);
  assert.equal(ui.button('转手动复核'),undefined);
  report.summary.finishing.remaining=report.summary.finishing.held=142;
  await act(async()=>t.mock.timers.tick(5000));
  assert.equal(reads,2);
  assert.match(ui.text(),/还需择优 142 段/);
  await ui.click('暂停自动择优',true);
  assert.equal(writes.length,1);
  assert.equal(writes[0].path,'/jobs/{id}/pause');
  assert.match(ui.text(),/正在暂停/);
  assert.equal(ui.button('转手动复核'),undefined);
  Object.assign(report.activity,{status:'paused',control:null,paused_at_ms:12345});
  await act(async()=>t.mock.timers.tick(1500));
  await ui.click('转手动复核');
  assert.equal(writes.length,1);
  await ui.click('确认转手动',true);
  assert.equal(writes.length,2);
  assert.deepEqual(writes[1],{path:'/jobs/{id}/narration/resolve',body:{action:'review',remaining:142,paused_at_ms:12345,confirm:true}});
  assert.equal(ui.all('a')[0].props.href,'/reviews?job=abc');
  const stopped=reads;
  await act(async()=>t.mock.timers.tick(15000));
  assert.equal(reads,stopped);
});

test('existing takes require confirmation and show the final time ratio without sending a review grant',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const report=finishingReport(),calls=[];
  Object.assign(report.activity,{status:'paused',paused_at_ms:12345});
  const api={async request(path,o){
    if(!o.body)return structuredClone(report);
    calls.push(JSON.parse(o.body));
    report.summary.phase='complete';
    delete report.summary.finishing;
    delete report.activity.remaining_max;
    Object.assign(report.activity,{status:'completed',paused_at_ms:null,audio_ms:2520000,elapsed_ms:3780000});
    return {status:'queued'};
  }};
  const ui=await mount(t,h(NarrationReport,{api,id:'j',title:'样例',close:noop,refresh:noop}));
  await ui.click('仅用已有录音完成');
  assert.match(ui.text(),/对剩余授权的 143 段.*不再补读或调用模型/);
  assert.doesNotMatch(ui.text(),/最多再增加/);
  await ui.click('返回');
  assert.match(ui.text(),/最多再增加/);
  assert.deepEqual(calls,[]);
  await ui.click('仅用已有录音完成');
  await ui.click('确认用已有录音完成',true);
  assert.deepEqual(calls,[{action:'existing',remaining:143,paused_at_ms:12345,confirm:true}]);
  assert.match(ui.text(),/音频已合并.*1:03:00.*42:00.*1\.50 倍/);
  assert.doesNotMatch(ui.text(),/合并前片段/);
});

test('an inconsistent or interrupted finish report never exposes the owner switch',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const report=finishingReport();
  report.activity.status='paused';
  const api={async request(){return structuredClone(report);}};
  const ui=await mount(t,h(NarrationReport,{api,id:'r',title:'样例',close:noop,refresh:noop}));
  assert.equal(ui.button('转手动复核'),undefined);
  report.activity.paused_at_ms=123;
  report.summary.finishing.remaining=500;
  await ui.click('刷新报告');
  assert.match(ui.text(),/不完整/);
  assert.equal(ui.button('仅用已有录音完成'),undefined);
});

test('queue and batch progress measure decisions instead of showing 100 percent at synthesis end',async()=>{
  const {jobPresentation,jobProgress}=await import('../src/features/queue/data.ts');
  const j={automatic:finishingReport().summary,status:'running',chunks_done:469,chunks_total:469};
  assert.equal(jobProgress(j),100*139/282);
  assert.equal(jobPresentation(j).right,'139 / 282 段');
  assert.match(jobPresentation(j).title,/剩余 143 段/);
  j.automatic.finishing.remaining=j.automatic.finishing.held=0;
  assert.equal(jobPresentation(j).title,'正在合并音频');
  assert.equal(jobPresentation(j).progress,false);
});
test('without advanced listening the configured text analyzer is the default for a new job',async t=>{
  const flow={...workflow(),steps:['本地检测','正文及检测结果分析 · local-judge'],listen:'off',finish:'local',text_judge:textJudge};
  const ui=await panel(t,undefined,policy,flow);
  await ui.change(ui.planner,'smart');
  assert.equal(finishSelect(ui).props.value,'text');
  assert.match(ui.text(),/文字模型择优.*本地转写.*综合分析.*local-judge.*多版再比较一次/);
  assert.doesNotMatch(ui.text(),/听审非常昂贵|云端文字请求会产生费用/);
  await ui.change(check(ui,'同意按上列步骤'),true);
  await ui.click('加入智能优化队列');
  assert.equal(ui.calls.find(c=>c.path.endsWith('/generate')).body.cosy_auto.finish,'text');
});

test('a single job may decline enabled Astra before consenting to cloud text charges',async t=>{
  const ui=await panel(t,undefined,policy,{...workflow(),finish:'local',text_judge:'openai · example · https://api.openai.com'});
  await ui.change(ui.planner,'smart');
  const agree=()=>check(ui,'同意按上列步骤');
  assert.match(ui.text(),/听审非常昂贵/);
  await ui.change(agree(),true);
  await ui.change(finishSelect(ui),'text');
  assert.equal(agree().props.checked,false);
  assert.doesNotMatch(ui.text(),/听审非常昂贵|最后兜底/);
  assert.match(ui.text(),/云端文字请求会产生费用/);
  await ui.change(agree(),true);
  await ui.click('加入智能优化队列');
  assert.equal(ui.calls.find(c=>c.path.endsWith('/generate')).body.cosy_auto.finish,'text');
});

test('one queue action selects evidence-only completion with no billable listening even when available',async t=>{
  const job=heldJob('cosy',2);
  job.automatic.review_counts.finish=true;
  const items=[1,2].map(i=>finishPart(i,{job_id:'cosy',listen_version:9,text_judge:textJudge}));
  const ui=await queueReview(t,[job],async(path,o)=>o.body?{status:'queued'}:{items,next:null});
  assert.ok(ui.button('Astra 自动选择（2）'));
  await ui.click('自动完成剩余（2）');
  assert.equal(finishSelect(ui).props.value,'text');
  assert.ok(!ui.button('确认发送并自动选择'));
  await ui.click('确认自动完成',true);
  const write=ui.calls.at(-1);
  assert.ok(write.path.endsWith('/finish'));
  assert.equal(write.body.mode,'text');
  assert.equal(write.body.confirm_openai_audio,undefined);
  assert.equal(write.body.listen_parts,undefined);
});

test('already listened parts stay local by default, with a separate opt-in to the text model',async t=>{
  const items=[finishPart(8,{listen_outcome:'undecided',text_judge:textJudge})];
  const ui=await pendingUI(t,items,'?job=abc',async()=>({status:'queued'}));
  await ui.click('自动完成剩余（1）');
  assert.equal(finishSelect(ui).props.value,'local');
  await ui.change(finishSelect(ui),'text');
  assert.match(ui.text(),/本次不调用 Astra.*复用已有分析/);
  await ui.click('确认自动完成',true);
  const {body}=ui.writes[0];
  assert.equal(body.mode,'text');
  assert.ok(!body.confirm_openai_audio&&!body.listen_parts);
});

test('switching the paid review dialog to text removes its audio grant',async t=>{
  const items=[finishPart(1,{listen_version:9,text_judge:textJudge})];
  const ui=await pendingUI(t,items,'?job=abc',async()=>({status:'queued'}));
  await ui.click('Astra 自动选择（1）');
  assert.match(ui.text(),/费用非常高/);
  await ui.change(finishSelect(ui),'text');
  assert.ok(!ui.button('确认发送并自动选择'));
  await ui.click('确认自动完成');
  assert.equal(ui.writes[0].body.mode,'text');
  assert.equal(ui.writes[0].body.confirm_openai_audio,undefined);
});

test('long review lists preserve late part numbers and bound each confirmation',async t=>{
  const ui=await pendingUI(t,Array.from({length:141},(_,i)=>pendingPart(i+385)));
  assert.equal(ui.reads.length,7);
  await ui.click('选择前 128 段');
  await ui.click('批量采用原版（128）');
  await ui.click('确认采用原版',true);
  assert.equal(ui.writes[0].body.selections.length,128);
  assert.match(ui.text(),/第 513 段/);
  assert.doesNotMatch(ui.text(),/第 525 段/);
  await ui.click('下一批待复核');
  assert.equal(ui.reads.at(-1).after,'140');
  assert.match(ui.text(),/第 525 段/);
  assert.doesNotMatch(ui.text(),/第 513 段/);
});

test('the queue can finish all 512 parts with one text grant and limits paid reviews to 128',async t=>{
  const job=heldJob('cosy',512);
  job.automatic.checked=job.chunks_total=job.chunks_done=512;
  job.automatic.review_counts.finish=true;
  const items=Array.from({length:512},(_,i)=>finishPart(i+1,{
    job_id:'cosy',listen_version:9,text_judge:textJudge
  }));
  const ui=await queueReview(t,[job],async(path,o)=>{
    if(o.body)return {status:'queued'};
    const from=Number(o.query.after??0);
    return {items:items.slice(from,from+20),next:from+20<items.length?from+20:null};
  });
  await ui.click('Astra 自动选择（前 128）');
  assert.match(ui.text(),/共 128 段.*最多 128 次听审请求/);
  await ui.click('取消');
  await ui.click('自动完成剩余（512）');
  assert.match(ui.text(),/共 512 段.*本次不调用 Astra.*最多 1024 次/);
  await ui.click('确认自动完成',true);
  const submitted=ui.calls.filter(c=>c.body);
  assert.equal(submitted.length,1);
  const body=submitted[0].body;
  assert.equal(body.mode,'text');
  assert.equal(body.selections.length,512);
  assert.equal(body.selections.at(-1).part,512);
  assert.equal(body.confirm_openai_audio,undefined);
  assert.equal(body.listen_parts,undefined);
  assert.ok(Buffer.byteLength(JSON.stringify(body))<64*1024);
});

test('queue scopes finishing and optional listening to separate confirmed groups beyond 512',async t=>{
  const job=heldJob('cosy',514,2);
  job.automatic.review_counts.finish=true;
  const items=Array.from({length:514},(_,i)=>finishPart(i+1,{
    job_id:'cosy',listen_version:i>=512?9:null
  }));
  const ui=await queueReview(t,[job],async(path,o)=>{
    if(o.body)return {status:'queued'};
    const from=Number(o.query.after??0);
    return {items:items.slice(from,from+20),next:from+20<items.length?from+20:null};
  });
  await ui.click('Astra 自动选择（2）');
  assert.match(ui.text(),/共 2 段.*513–514/);
  await ui.click('取消');
  await ui.click('自动完成剩余（前 512）');
  await ui.click('确认自动完成',true);
  const writes=ui.calls.filter(c=>c.body);
  assert.equal(writes.length,1);
  assert.deepEqual(writes[0].body.selections.map(s=>s.part),items.slice(0,512).map(p=>p.part));
  assert.equal(writes[0].body.confirm_openai_audio,undefined);
  assert.equal(writes[0].body.listen_parts,undefined);
});

test('reports render late decisions and planning and review counts above the old ceiling',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const reads=[];
  const api={async request(path,o){
    reads.push(o.query);
    const summary={checked:5350,phase:'complete',issue:null,current_part:null,extra_tts:0,repair_limit:0,readings:0,replaced:0,requests:20104,finish_tts:1050};
    if(!o.query.after)return {summary,total:5350,review:null,next:512,tone_notes:[512],choices:[]};
    return {summary,total:5350,review:null,next:null,astra_parts:[5350],choices:[
      {part:5350,issue:'uncertain',manual:false,split:false,seed:null,attempt:0,reading_method:null}
    ]};}};
  const ui=await mount(t,h(NarrationReport,{api,id:'r',title:'样例',close:noop,refresh:noop}));
  await ui.click('下一批记录');
  assert.equal(reads.at(-1).after,'512');
  assert.match(ui.text(),/5350 \/ 5350.*20104 次.*1050 次.*第 5350 段.*Astra 采用原版/);
  await ui.click('返回首批记录');
  assert.deepEqual(reads.at(-1),{});
  assert.doesNotMatch(ui.text(),/第 5350 段/);
});

test('reports include independently authorized local retakes',async t=>{
  const {NarrationReport}=await import('../src/features/tts/NarrationReport.tsx');
  const api={async request(){return {
    summary:{checked:350,phase:'complete',issue:null,current_part:null,extra_tts:0,repair_limit:2,readings:0,replaced:0,requests:5600,finish_tts:640},
    total:350,review:null,astra_parts:[350],choices:[
      {part:350,issue:'uncertain',manual:false,split:false,seed:null,attempt:0,reading_method:null}
    ]};}};
  const ui=await mount(t,h(NarrationReport,{api,id:'r',title:'样例',close:noop,refresh:noop}));
  assert.match(ui.text(),/350 \/ 350.*5600 次.*第 350 段.*Astra 采用原版/);
});
