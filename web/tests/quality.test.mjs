import {test} from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import {register} from 'node:module';
import {create,act} from 'react-test-renderer';
import {book,fixture,header,reference} from './quality-fixture.mjs';
import {qualityBlocked,qualityLabel,repairAction,reportView} from '../src/features/tts/quality.ts';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
globalThis.document={addEventListener(){},removeEventListener(){},activeElement:null,body:null};
globalThis.requestAnimationFrame=fn=>fn();
register('./tsx-hooks.mjs',import.meta.url);
const {QualityHost,QualityLink}=await import('../src/features/tts/QualityReport.tsx');
const {DemoProvider}=await import('../src/features/tts/DemoProvider.tsx');
const {GenerateSheet}=await import('../src/features/tts/GenerateSheet.tsx');
const {BatchGenerateSheet}=await import('../src/features/tts/BatchGenerateSheet.tsx');
const {SttSettingsCard}=await import('../src/pages/admin/SttSettingsCard.tsx');
const h=React.createElement,noop=()=>{};
async function mount(t,el){
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},el));});
 t.after(async()=>act(()=>tree.unmount()));
 const all=type=>tree.root.findAllByType(type).filter(n=>type==='audio'?!n.props.hidden:type==='input'?n.props.type==='checkbox':true);
 const button=label=>all('button').find(b=>React.Children.toArray(b.props.children).some(c=>typeof c==='string'&&c.trim()===label));
 const click=async(label,twice=false)=>act(async()=>{
  const b=button(label);assert.ok(b,label);assert.ok(!b.props.disabled,label);
  b.props.onClick();if(twice)b.props.onClick();
 });
 const change=(control,value)=>act(async()=>control.props.onChange({target:{value,checked:value}}));
 const check=i=>change(all('input').filter(n=>n.props.type==='checkbox')[i],true);
 return {tree,button,click,all,check,change};
}
async function report(t,id,fixtureData=fixture()){
 const {api,calls,jobs}=fixtureData;
 const job=jobs.find(j=>j.id===id);
 function Host(){
  const [,refresh]=React.useReducer(n=>n+1,0);
  return h(QualityHost,{api,refresh},h(QualityLink,{job}));
 }
 const view=await mount(t,h(Host));
 assert.equal(calls.length,0);
 await act(async()=>view.all('button')[0].props.onClick());
 return {...view,calls,posts:()=>calls.filter(c=>c.body)};
}

test('repair binds original scalar interval and retry binds the current round, not the candidate',()=>{
 const {reports:{review,repair,old},jobs}=fixture();
 assert.ok(jobs.filter(j=>['paused','failed'].includes(j.status)).every(qualityBlocked));
 assert.ok(jobs.filter(j=>j.status==='running').every(j=>!qualityBlocked(j)));
 assert.equal(repairAction(review,{start_char:48,end_char:50},'missing'),null);
 assert.equal(repairAction(old,old.recovery.segments[1],'repeat'),null);
 const {action,approval}=repairAction(reportView(repair));
 assert.equal(action,'retry_repair');
 assert.deepEqual(approval,{start_char:40,end_char:120,defect:'repeat',digest:'b'.repeat(64),generation:1,requests:5,extra_tts:2,provider_version:3,section_revision_id:'rev-repair',confirm_tts_charges:true});
 repair.recovery.generation++;
 assert.equal(repairAction(repair),null);
 assert.doesNotMatch(qualityLabel({...old.recovery,replacement:'new'},'failed'),/建议/);
 assert.throws(()=>reportView({...review,recovery:{}}));
});

test('private review sends direct repair only after two independent consents',async t=>{
 const v=await report(t,'review');
 assert.equal(v.all('audio')[0].props.preload,'none');
 await v.change(v.all('select')[1],'1');
 await v.change(v.all('select')[2],'missing');
 await v.check(0);assert.ok(v.button('修复原段并复检整节').props.disabled);
 await v.check(1);await v.click('修复原段并复检整节',true);
 assert.equal(v.posts().length,1);
 const {body,headers}=v.posts()[0];
 assert.equal(body.action,'repair');assert.equal(body.approval.start_char,40);
 assert.equal(headers[header],'7');
 assert.equal(v.all('audio').length,0);
});
for(const verdict of ['approve','missing','repeat'])test('review decision '+verdict+' never grants more requests',async t=>{
 const v=await report(t,'review');
 await v.change(v.all('select')[0],verdict);
 await v.click(verdict==='approve'?'确认放行':'确认裁决');
 assert.deepEqual(v.posts()[0].body,{action:verdict,digest:'a'.repeat(64),requests:5});
 assert.equal(v.posts()[0].headers[header],undefined);
});
test('STT fault, protected batch and old revision expose distinct actions',async t=>{
 const v=await report(t,'retry');
 assert.equal(v.all('audio').length,0);
 assert.ok(v.button('授权并重试识别').props.disabled);await v.check(0);await v.click('授权并重试识别');
 assert.equal(v.posts()[0].body.action,'retry');assert.equal(v.posts()[0].headers[header],'7');
 const held=await report(t,'hold');await held.click('仅解除本节暂停');
 assert.deepEqual(held.posts()[0].body,{action:'release',batch_id:'batch-a'});
 assert.equal(held.posts()[0].headers[header],undefined);
 const old=await report(t,'old');assert.equal(old.all('audio').length,0);assert.equal(old.all('select').length,0);
});
test('replacement has no preset fallback, filters same model, can show no choices',async t=>{
 const v=await report(t,'exhausted');
 const rows=v.tree.root.findAll(n=>n.props['data-preset']);
 assert.equal(rows.length,1);assert.equal(rows[0].props['aria-checked'],false);
 assert.ok(v.button('核对整节范围与费用').props.disabled);
 await act(async()=>rows[0].props.onClick());
 await v.click('核对整节范围与费用');
 assert.deepEqual(v.posts()[0].body.choice,{preset_id:'p',selection_version:3,section_revision_id:'rev-exhausted'});
 const empty=await report(t,'exhausted',fixture(true));
 assert.ok(empty.button('核对整节范围与费用').props.disabled);
 assert.match(JSON.stringify(empty.tree.toJSON()),/没有其他已开放/);
});
test('old quality replacement excludes Speech Factory models from the quote flow',async t=>{
 const f=fixture();
 const request=f.api.request;
 f.api.request=async(path,opts={})=>{
  const value=await request(path,opts);
  if(path==='/tts/clone-models'){
   return {items:[...value.items,{...f.model,provider_label:'Speech Factory',provider_kind:'factory',model_id:'factory-q',model_key:'qwen3-tts',model_display_name:'Qwen3-TTS'}]};
  }
  return value;
 };
 const v=await report(t,'personal',f);
 assert.ok(!v.all('option').map(n=>n.props.value).includes('factory-q'),'Factory cannot be chosen by legacy recovery');
 assert.match(rendered(v),/不支持 Speech Factory/);
});
test('cross-provider personal quote needs upload, full section and STT approvals',async t=>{
 const v=await report(t,'personal');
 assert.deepEqual(v.all('option').map(n=>n.props.value),['','new-id']);
 await v.change(v.all('select')[0],'new-id');
 await v.click('核对整节范围与费用',true);
 assert.equal(v.posts().length,1);assert.equal(v.posts()[0].headers[header],undefined);
 assert.deepEqual(v.posts()[0].body.choice,{model_id:'new-id',reference_voice_id:reference,selection_version:4,section_revision_id:'rev-personal'});
 await v.check(1);await v.check(2);assert.ok(v.button('独立生成这一节').props.disabled);
 await v.check(0);await v.click('独立生成这一节',true);
 assert.equal(v.posts().length,2);assert.equal(v.posts()[1].body.quote,'c'.repeat(64));
 assert.equal(v.posts()[1].headers[header],'7');assert.equal(v.posts()[1].body.confirm_reference_upload,true);
 assert.ok(!v.calls.some(c=>c.path.includes('tts-defaults')));
});

test('single generation double click and uncertain replay freeze both versions and key',async t=>{
 const {api,calls}=fixture(),request=api.request;
 api.request=async(path,opts)=>{const result=await request(path,opts);if(path.endsWith('/generate'))throw Error();return result;};
 const v=await mount(t,h(GenerateSheet,{api,sectionId:'s',bookId:'book',title:'测试',onClose:noop,onQueued:noop}));
 assert.equal(v.all('input')[0].props.checked,false);
 await v.check(0);await v.click('加入生成队列',true);
 await v.click('重试确认入队');
 const writes=calls.filter(c=>c.body);
 assert.equal(writes.length,2);assert.deepEqual(writes[0],writes[1]);
 assert.equal(writes[0].headers[header],'7');assert.equal(writes[0].headers['X-Preset-Version'],'3');
});
test('batch preview omits consent and a scope change clears it',async t=>{
 const {api,calls}=fixture();
 const v=await mount(t,h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:['s'],onClose:noop,onQueued:noop,onReselect:noop}));
 const wait=()=>act(async()=>new Promise(resolve=>setTimeout(resolve,380)));
 await wait();await v.check(1);
 await v.change(v.all('input')[0],false);await wait();
 assert.equal(v.all('input')[1].props.checked,false);
 await v.check(1);await v.click('加入生成队列',true);
 const writes=calls.filter(c=>c.body);
 assert.equal(writes.length,3);
 assert.deepEqual(writes.map(c=>c.headers[header]),[undefined,undefined,'7']);
});
test('admin edits retain generation quality and can explicitly turn it off',async t=>{
 const {api,calls}=fixture();
 const v=await mount(t,h(SttSettingsCard,{api,onChange:noop}));
 await v.click('编辑配置');
 assert.equal(v.button('启用外部语音识别').props.role,'switch');
 const sw=v.button('允许生成音频质检');
 assert.equal(sw.props['aria-checked'],true);
 await act(async()=>sw.props.onClick());
 await act(async()=>v.all('form')[0].props.onSubmit({preventDefault:noop}));
 assert.equal(calls.at(-1).body.generation_quality,false);
 assert.equal(calls.at(-1).headers['If-Match'],'"7"');
});

test('reauthorization replay freezes the current round, header and idempotency key',async t=>{
 const f=fixture(),request=f.api.request;
 f.api.request=async(path,opts)=>{
  const result=await request(path,opts);
  if(opts?.method==='POST')throw Error('uncertain');
  return result;
 };
 const v=await report(t,'repair',f);
 await v.check(0);await v.check(1);
 await v.click('继续本轮修复',true);await v.click('重试确认');
 const [first,second]=v.posts();
 assert.equal(v.posts().length,2);assert.deepEqual(first,second);
 assert.equal(first.body.action,'retry_repair');assert.equal(first.headers[header],'7');
 assert.ok(first.headers['Idempotency-Key']);
});

const {diagnosticLocation}=await import('../src/features/tts/quality.ts');
const {JobCard}=await import('../src/features/tts/JobCard.tsx');
const {installJobCommand}=await import('../src/features/queue/data.ts');
const rendered=v=>JSON.stringify(v.tree.toJSON());
async function chooseRepair(v){
 await v.change(v.all('select')[1],'1');
 await v.change(v.all('select')[2],'missing');
 await v.check(0);await v.check(1);
 await v.click('修复原段并复检整节',true);
}
test('original revision maps only exact single-segment gaps and never preselects',async t=>{
 const f=fixture(),r=f.reports.review;
 const v=await report(t,'review',f);
 assert.match(rendered(v),/第 2 段 · 原稿第 48–49 字/);
 assert.equal(v.all('select')[1].props.value,'');
 for(const [start_char,end_char] of [[39,41],[40,40],[undefined,undefined]]){
  Object.assign(r.diagnostic,{start_char,end_char});
  assert.doesNotMatch(diagnosticLocation(r),/第 .* 段/);
 }
});
test('422 unmounts private review, preserves rejection and refreshes the invalidated job',async t=>{
 const v=await report(t,'review',fixture(false,'422'));
 await chooseRepair(v);
 assert.equal(v.all('audio').length+v.all('input').length+v.all('select').length,0);
 assert.equal(v.calls.filter(c=>c.path.endsWith('/quality')&&!c.body).length,2);
 assert.match(rendered(v),/已清除上次选择/);
 assert.match(rendered(v),/授权或修订已失效/);
 assert.equal(v.button('重试确认'),undefined);
});
test('rejected repair reloads actionable report with fresh inputs',async t=>{
 const v=await report(t,'review',fixture(false,'denied'));
 await chooseRepair(v);
 assert.deepEqual(v.all('select').map(s=>s.props.value),['','','']);
 assert.equal(v.all('input').length,0);
 await v.change(v.all('select')[1],'1');await v.change(v.all('select')[2],'missing');
 assert.deepEqual(v.all('input').map(s=>s.props.checked),[false,false]);
});
for(const scenario of ['quote412','412','unknown'])test('personal replacement '+scenario,async t=>{
 const v=await report(t,'personal',fixture(false,scenario));
 await v.change(v.all('select')[0],'new-id');
 await v.click('核对整节范围与费用');
 if(scenario!=='quote412'){
  await v.check(0);await v.check(1);await v.check(2);
  await v.click('独立生成这一节',true);
 }
 assert.equal(v.button('独立生成这一节'),undefined);
 assert.equal(v.all('input').length,0);
 if(scenario==='unknown'){
  await v.click('重试确认',true);
  assert.equal(v.posts().length,3);
  assert.deepEqual(v.posts()[1],v.posts()[2]);
  assert.match(rendered(v),/已另建任务/);
  assert.doesNotMatch(rendered(v),/建议更换模型/);
 }else{
  assert.equal(v.all('select')[0].props.value,'');
  assert.ok(v.button('核对整节范围与费用').props.disabled);
  assert.match(rendered(v),/已清除上次选择/);
  assert.equal(v.calls.filter(c=>c.path.endsWith('/quality')&&!c.body).length,2);
 }
});
test('exhausted repair receives status only and offers a new independent job',async t=>{
 const v=await report(t,'review',fixture(false,'exhaust'));
 await chooseRepair(v);
 assert.equal(v.all('audio').length,0);
 assert.match(rendered(v),/预算已耗尽，任务停止/);
 assert.ok(v.button('核对整节范围与费用').props.disabled);
});
test('old revision and private rendition links are read only',async t=>{
 const v=await report(t,'old');
 assert.doesNotMatch(rendered(v),/建议更换模型|换模型重新生成|仅本人试听/);
 const {api}=fixture();
 const old=await mount(t,h(QualityHost,{api,refresh:noop},h(QualityLink,{id:'passed'})));
 await act(async()=>old.all('button')[0].props.onClick());
 assert.match(rendered(old),/此版本对应旧正文/);
 assert.equal(old.all('audio').length+old.all('select').length,0);
});
test('running reserved card permits pause, committed paused job blocks ordinary resume',async t=>{
 const job=fixture().jobs.find(j=>j.id==='reserved'),actions=[];
 const card=await mount(t,h(JobCard,{job,busy:false,act:a=>actions.push(a)}));
 await card.click('暂停');assert.deepEqual(actions,['pause']);
 const committed={...job,status:'paused',quality:{...job.quality,state:'unavailable'}};
 const view=installJobCommand({active:[job],recent:[],batch_history:[],batches:[]},committed,false);
 assert.deepEqual(view.active[0].quality,committed.quality);
 const paused=await mount(t,h(JobCard,{job:view.active[0],busy:false,act:noop}));
 assert.equal(paused.button('继续'),undefined);
});
test('missing transcript disallows recovery and Cantonese uses VoiceStudio zh hint',async t=>{
 const empty=fixture();Object.assign(empty.voice,{transcript:'',has_transcript:false});
 assert.match(rendered(await report(t,'personal',empty)),/没有其他兼容/);
 const f=fixture();f.voice.language='yue';f.model.provider_kind='voicestudio';
 const v=await report(t,'personal',f);
 await v.change(v.all('select')[0],'new-id');
 assert.match(rendered(v),/参考录音保留粤语/);
});
test('unconsented batch and single generation omit quality grant',async t=>{
 const {api,calls}=fixture();
 const v=await mount(t,h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:['s'],onClose:noop,onQueued:noop,onReselect:noop}));
 await act(async()=>new Promise(resolve=>setTimeout(resolve,380)));
 await v.click('加入生成队列');
 const single=await mount(t,h(GenerateSheet,{api,sectionId:'s',bookId:'book',title:'测试',onClose:noop,onQueued:noop}));
 await single.click('加入生成队列');
 const writes=calls.filter(c=>c.body);
 assert.deepEqual(writes.map(c=>c.path),['/books/{id}/generate-batch/preview','/books/{id}/generate-batch','/sections/{id}/generate','/books/{id}/tts-defaults']);
 assert.ok(writes.every(c=>c.headers[header]===undefined));
});

test('published audio remains local until explicit revision and recipient consent',async t=>{
 const {CheckRecording}=await import('../src/features/tts/CheckRecording.tsx');
 const {api,calls}=fixture(false,'local');
 const item={id:'original',revision_id:'rev-review',revision_number:2,voice_display_name:'测试音色',provider_label:'测试来源',model_display_name:'测试模型'};
 const ui=await mount(t,h(CheckRecording,{api,item,refresh:noop,canCheck:true,close:noop}));

 assert.deepEqual(calls.map(c=>c.path),['/jobs/quality-policy']);
 assert.ok(ui.button('授权并检查').props.disabled);
 await ui.check(0);
 await ui.click('授权并检查',true);
 const writes=calls.filter(c=>c.body);
 assert.equal(writes.length,1);
 assert.equal(writes[0].id,'original');
 assert.equal(writes[0].headers[header],'7');
 assert.deepEqual(writes[0].body,{revision_id:'rev-review',confirm_audio_and_charges:true});
});

test('local repair requires preview and a trusted whole segment',async t=>{
 const data=fixture(false,'local');
 const v=await report(t,'review',data);
 assert.equal(v.all('select').length,1);
 await act(async()=>v.all('audio')[0].props.onPlaying());
 const r=data.reports.review;
 assert.equal(repairAction(r,r.recovery.segments[0],'missing'),null);
 await v.change(v.all('select')[1],'2');
 await v.change(v.all('select')[2],'missing');
 await v.check(0);
 assert.ok(v.button('修复原段并复检整节').props.disabled);
 await v.check(1);
 await v.click('修复原段并复检整节',true);
 assert.equal(v.posts().length,1);
 assert.equal(v.posts()[0].body.approval.start_char,40);
});

test('check-only recordings disclose limits and reuse the original grant after an unknown write',async t=>{
 const {CheckRecording}=await import('../src/features/tts/CheckRecording.tsx');
 const {api,calls}=fixture(false,'local-unknown');
 const item={id:'original',revision_id:'rev-review',revision_number:2,voice_display_name:'测试音色',provider_label:'测试来源',model_display_name:'测试模型',check_only:true};
 const ui=await mount(t,h(CheckRecording,{api,item,refresh:noop,canCheck:true,close:noop}));
 assert.match(rendered(ui),/检查漏读和复读/);
 assert.match(rendered(ui),/仅可检查/);
 await ui.check(0);await ui.click('授权并检查');
 await ui.click('重试确认');
 const writes=calls.filter(c=>c.body);
 assert.equal(writes.length,2);
 assert.deepEqual(writes[0],writes[1]);
});

test('local eligibility rejects absent scalar bounds and excludes touching intervals',()=>{
 const {reports:{review:v}}=fixture(false,'local');
 const s=v.recovery.segments[2];
 for(const [start_char,end_char] of [[undefined,undefined],[39,40],[120,121],[41,39]]){
  Object.assign(v.diagnostic,{start_char,end_char});
  assert.equal(repairAction(v,s,'missing'),null);
 }
 Object.assign(v.diagnostic,{start_char:40,end_char:40});
 assert.ok(repairAction(v,s,'repeat'));
});

test('local acoustic analysis is opt-in, single-shot and abortable without a quality grant',async t=>{
 const {AcousticCheck}=await import('../src/features/tts/AcousticCheck.tsx');
 const calls=[];
 const api={request(path,options){
  calls.push({path,...options});
  return new Promise((_,reject)=>options.signal.addEventListener('abort',()=>reject(Error('cancel'))));
 }};
 const item={id:'audio',revision_id:'revision',duration_ms:12000,revision_number:1,voice_display_name:'测试'};
 const ui=await mount(t,h(AcousticCheck,{api,item,close:noop}));
 assert.equal(calls.length,0);
 await ui.click('开始分析',true);
 assert.equal(calls.length,1);
 assert.equal(calls[0].path,'/audio/{id}/acoustics');
 assert.deepEqual(calls[0].pathParams,{id:'audio'});
 assert.deepEqual(JSON.parse(calls[0].body),{revision_id:'revision'});
 assert.equal(calls[0].headers[header],undefined);
 await ui.click('取消分析');
 assert.equal(calls[0].signal.aborted,true);
 assert.equal(ui.all('audio').length,0);
});

for(const [model_key,version] of [['omnivoice','vs-zh-v1'],['cosyvoice','cosy-zh-v2']])
for(const batch of [false,true])test(version+' opt-in is scoped to '+(batch?'preview and batch':'one generation')+' and frozen across replay',async t=>{
 const {api,calls}=fixture(),request=api.request;
 const suffix=batch?'/generate-batch':'/generate';
 api.request=async(path,opts)=>{
   const result=await request(path,opts);
   if(path==='/tts/presets')Object.assign(result.items.at(-1),{provider_kind:'voicestudio',model_key,options:{language:'zh'}});
   if(path.endsWith(suffix))throw Error();
   return result;
 };
 const props={api,onClose:noop,onQueued:noop};
 const v=await mount(t,batch?h(BatchGenerateSheet,{...props,book,initialScope:{kind:'book'},selectedIds:['s'],onReselect:noop}):h(GenerateSheet,{...props,sectionId:'s',bookId:'book',title:'分句'}));
 const wait=()=>act(async()=>new Promise(resolve=>setTimeout(resolve,380)));
 if(batch)await wait();
 const selector=()=>v.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value===version));
 if(model_key==='cosyvoice'){
   assert.equal(selector().props.value,'');
   await v.change(selector(),version);
   assert.match(rendered(v),/换段停顿/);
   const hints=v.all('textarea').find(n=>n.props.placeholder?.includes('chong2'));
   assert.ok(hints);
   await v.change(hints,'  重阳 chong2 -  ');
   const seed=v.tree.root.findByProps({inputMode:'numeric'});
   assert.ok(seed);
   await v.change(seed,'2147483648');
   assert.match(rendered(v),/2147483647/);
   assert.equal(v.button('加入生成队列').props.disabled,true);
   await v.change(seed,'0');
   const phrases=v.all('textarea').find(n=>n.props.placeholder?.includes('渔船'));
   if(batch)assert.equal(phrases,undefined);
   else {
     assert.ok(phrases);
     for(const bad of ['7','7 ！','-2 原句','2147483648 原句','7 句子\n'.repeat(33)]){
       await v.change(phrases,bad);
       assert.equal(v.button('加入生成队列').props.disabled,true);
     }
     await v.change(phrases,'  7 远处的渔船\n42 另一段  ');
   }
 }else{
   assert.equal(selector().props.value,'');
   await v.change(selector(),version);
 }
 if(batch)await wait();
 await v.click('加入生成队列');
 assert.equal(selector().props.disabled,true);
 await v.click('重试确认入队');
 const writes=calls.filter(c=>c.path.endsWith(suffix));
 assert.equal(writes.length,2);
 assert.deepEqual(writes[0],writes[1]);
 assert.equal(writes[0].headers['X-TTS-Planner'],version);
 assert.equal(writes[0].headers[header],undefined);
 assert.equal(writes[0].body.planner,undefined);
 assert.equal(writes[0].body.cosy_readings,model_key==='cosyvoice'?'重阳 chong2 -':undefined);
 assert.equal(writes[0].body.cosy_seed,model_key==='cosyvoice'?0:undefined);
 assert.equal(writes[0].body.cosy_seed_phrases,!batch&&model_key==='cosyvoice'?'7 远处的渔船\n42 另一段':undefined);
 if(batch)assert.equal(calls.filter(c=>c.path.endsWith('/preview')).at(-1).body.cosy_seed,writes[0].body.cosy_seed);
 if(batch)assert.equal(calls.filter(c=>c.path.endsWith('/preview')).at(-1).body.cosy_readings,writes[0].body.cosy_readings);
 if(batch)assert.deepEqual(calls.filter(c=>c.path.endsWith('/preview')).map(c=>c.headers['X-TTS-Planner']),[undefined,version]);
});

test('changing the planner clears a previous single-section error',async t=>{
 const {api}=fixture(),request=api.request;
 const {ApiError}=await import('../src/api/client.ts');
 api.request=async(path,opts)=>{
   const result=await request(path,opts);
   if(path==='/tts/presets'){
     Object.assign(result.items.at(-1),{provider_kind:'voicestudio',model_key:'cosyvoice',options:{language:'zh'}});
   }
   if(path.endsWith('/generate'))throw new ApiError('http','合成夹具确认失败',422,'VALIDATION_FAILED');
   return result;
 };
 const v=await mount(t,h(GenerateSheet,{api,onClose:noop,onQueued:noop,sectionId:'s',bookId:'book',title:'分句'}));
 await v.click('加入生成队列');
 assert.match(rendered(v),/合成夹具确认失败/);
 const planner=v.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value==='cosy-zh-v2'));
 await v.change(planner,'vs-zh-v1');
 assert.doesNotMatch(rendered(v),/合成夹具确认失败/);
});

test('previous checks can be read without contacting a disabled recognition service',async t=>{
 const {CheckRecording}=await import('../src/features/tts/CheckRecording.tsx');
 const {api,calls}=fixture(false,'local');
 const item={id:'original',revision_number:2,media_check:{state:'missing'}};
 const ui=await mount(t,h(CheckRecording,{api,item,canCheck:false,refresh:noop,close:noop}));
 assert.match(rendered(ui),/已确认漏读/);
 assert.equal(ui.button('授权并检查'),undefined);
 assert.equal(calls.length,0);
});

test('Cosy pronunciation hints stay out of defaults and never carry over to v1',async t=>{
 const {api,calls}=fixture(),request=api.request;
 api.request=async(path,opts)=>{
   const result=await request(path,opts);
   if(path==='/tts/presets')Object.assign(result.items.at(-1),{provider_kind:'voicestudio',model_key:'cosyvoice',options:{language:'zh'}});
   return result;
 };
 const props={api,onClose:noop,onQueued:noop,sectionId:'s',bookId:'book',title:'群山'};
 for(const version of ['cosy-zh-v2','vs-zh-v1']){
   calls.length=0;
   const v=await mount(t,h(GenerateSheet,props));
   const select=v.all('select').find(s=>s.findAllByType('option').some(o=>o.props.value==='cosy-zh-v2'));
   await v.change(select,'cosy-zh-v2');
   await v.change(v.all('textarea').find(n=>n.props.placeholder?.includes('chong2')),'重阳 chong2 -');
   const seed=v.tree.root.findByProps({inputMode:'numeric'});
   for (const bad of ['-1','2e2','4.5','+42','一二']){
     await v.change(seed,bad);
     assert.equal(v.button('加入生成队列').props.disabled,true);
   }
   await v.change(seed,'1986');
   await v.change(v.all('textarea').find(n=>n.props.placeholder?.includes('渔船')),'0 渔船');
   if(version==='vs-zh-v1')await v.change(select,version);
   await v.click('加入生成队列');
   const job=calls.find(c=>c.path.endsWith('/generate'));
   assert.equal(job.headers['X-TTS-Planner'],version);
   assert.equal(job.body.cosy_readings,version==='cosy-zh-v2'?'重阳 chong2 -':undefined);
   assert.equal(job.body.cosy_seed,version==='cosy-zh-v2'?1986:undefined);
   assert.equal(job.body.cosy_seed_phrases,version==='cosy-zh-v2'?'0 渔船':undefined);
   const stored=calls.find(c=>c.path.endsWith('/tts-defaults')&&c.body);
   assert.ok(stored);
   assert.equal(stored.body.cosy_readings,undefined);
   assert.equal(stored.body.cosy_seed,undefined);
   assert.equal(stored.body.cosy_seed_phrases,undefined);
   assert.equal(stored.headers['X-TTS-Planner'],undefined);
 }
});
