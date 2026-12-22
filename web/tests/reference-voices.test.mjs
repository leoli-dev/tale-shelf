import {disabledFlow} from './quality-fixture.mjs';
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {create,act} from 'react-test-renderer';
import {defaultReferenceSelection,durationLabel,isReferenceVoice,languageLabel,referenceVoiceView,referenceVoicesView,sizeLabel,sttAvailabilityView,transcriptView} from '../src/features/voices/data.ts';
import {defaultsView} from '../src/features/tts/audio-data.ts';
import {ApiError,createApiClient} from '../src/api/client.ts';
import {SessionContext} from '../src/api/session.ts';
register('./tsx-hooks.mjs',import.meta.url);
const {DemoProvider}=await import('../src/features/tts/DemoProvider.tsx');
const {ReferenceVoicePicker}=await import('../src/features/voices/ReferenceVoicePicker.tsx');
const {GenerateSheet}=await import('../src/features/tts/GenerateSheet.tsx');
const {BatchGenerateSheet}=await import('../src/features/tts/BatchGenerateSheet.tsx');
const {ReferenceVoices}=await import('../src/pages/voices/ReferenceVoices.tsx');
const {Sheet}=await import('../src/ui/Sheet.tsx');
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
// Minimal DOM surface for effects that only register listeners.
globalThis.document??={addEventListener(){},removeEventListener(){},activeElement:null,body:null};

const id='11111111-2222-3333-4444-555555555555';
const voice=extra=>({id,name:'林先生沉稳旁白',language:'zh',duration_ms:14800,byte_size:712345,transcript:'夜色渐渐漫过老街的青石板。',has_transcript:true,minimax_eligible:true,default_book_count:2,version:1,audio_url:`/api/v1/reference-voices/${id}/audio`,...extra});

test('reference voice views validate the exact private DTO contract',()=>{
 assert.doesNotThrow(()=>referenceVoiceView(voice()));
 assert.equal(referenceVoicesView({items:[voice()]}).items.length,1);
 assert.equal(referenceVoicesView({items:[]}).items.length,0);
 // foreign, stale or malformed payloads never reach state
 for(const bad of [null,{},'string',voice({id:'not-a-uuid'}),voice({language:'fr'}),voice({duration_ms:2999}),voice({duration_ms:300001}),voice({byte_size:0}),voice({transcript:'x'.repeat(2001)}),voice({audio_url:'/api/v1/audio/x'}),voice({version:0}),voice({default_book_count:-1}),{items:'no'},{items:[voice({id:'not-a-uuid'})]}])assert.throws(()=>referenceVoicesView(bad),JSON.stringify(bad)?.slice(0,40));
 assert.throws(()=>referenceVoiceView({items:[]}));
 assert.equal(isReferenceVoice(voice()),true);
});

test('duration, size and language labels match the design meta line',()=>{
 assert.equal(durationLabel(14800),'0:14.8');
 assert.equal(durationLabel(6400),'0:06.4');
 assert.equal(durationLabel(65400),'1:05.4');
 assert.equal(durationLabel(59950),'1:00.0');
 assert.equal(sizeLabel(634880),'620 KB');
 assert.equal(sizeLabel(1468006),'1.4 MB');
 assert.equal(languageLabel('yue'),'粤语');
 assert.equal(languageLabel('ko'),'韩语');
 assert.equal(languageLabel('xx'),'xx');
});

test('transcript drafts validate shape and latency bounds',()=>{
 assert.deepEqual(transcriptView({transcript:'北京今天的天气很好',latency_ms:680}),{transcript:'北京今天的天气很好',latency_ms:680});
 assert.throws(()=>transcriptView({transcript:'x',latency_ms:-1}));
 assert.throws(()=>transcriptView({transcript:7,latency_ms:1}));
 assert.throws(()=>transcriptView({latency_ms:1}));
});

test('reference-voice errors map to actionable Chinese messages and keep the job count',async()=>{
 const session=new SessionContext();session.setCsrf('synthetic-token');
 const api=createApiClient(session,'https://localhost',async(url,options)=>{
  assert.equal(options.headers.get('X-CSRF-Token'),'synthetic-token');
  if(url.pathname==='/api/v1/reference-voices'&&options.method==='POST'){
   assert.ok(options.body instanceof FormData,'uploads stream as multipart');
   return new Response(JSON.stringify({error:{code:'REFERENCE_AUDIO_TOO_SHORT',message:'参考语音太短'}}),{status:422,headers:{'content-type':'application/json'}});
  }
  if(options.method==='DELETE')return new Response(JSON.stringify({error:{code:'REFERENCE_VOICE_IN_USE',message:'仍有生成任务在使用这个参考声音',affected_jobs:3}}),{status:409,headers:{'content-type':'application/json'}});
  return new Response(JSON.stringify({error:{code:'STT_UNAVAILABLE',message:'语音识别暂不可用，可先手动输入参考文本'}}),{status:503,headers:{'content-type':'application/json'}});
 });
 await assert.rejects(api.request('/reference-voices/{id}',{method:'DELETE',pathParams:{id},query:{force:'true'}}),error=>error.code==='REFERENCE_VOICE_IN_USE'&&error.affectedJobs===3);
 await assert.rejects(api.request('/reference-voices/{id}/transcribe',{method:'POST',pathParams:{id}}),error=>error.code==='STT_UNAVAILABLE'&&error.message==='语音识别暂不可用，可先手动输入参考文本。');
 await assert.rejects(api.request('/reference-voices',{method:'POST',body:new FormData()}),error=>error.code==='REFERENCE_AUDIO_TOO_SHORT'&&error.status===422);
});
// --- default backfill, in-sheet errors, keyboard upload ---

const presetFixture={id:'p1',provider_id:'pr1',model_id:'m1',model_key:'fake-fast',voice_key:'fake-low',name:'验收预设',note:'',summary:'',voice_display_name:'合成声音',model_display_name:'合成模型',provider_label:'合成来源',provider_kind:'fake',enabled:true,is_site_default:false,book_only:false,available:true,version:1,sort_order:0,options:{},provider_health:'ok',capabilities:{max_input_chars:5000,count_rule:'chars',timestamps:'none',languages:['zh']},demo:null};
const models=['voicestudio','minimax'].map((kind,i)=>({model_id:'m'+(i+1),model_key:'key'+i,languages:['zh'],provider_label:kind,provider_kind:kind,model_display_name:'模型',online:true,requires_transcript:false,incompatible_reference_ids:[]}));
const source=async(tree,value)=>act(async()=>tree.root.findByProps({type:'radio',value}).props.onChange());
const changeModel=async(tree,value)=>act(async()=>{
 const select=tree.root.findAllByType('select').filter(s=>s.findAllByType('option').some(o=>o.props.value===value));
 assert.equal(select.length,1);
 select[0].props.onChange({target:{value}});
});
const defaultsFixture={is_explicit:true,preset_id:'p1',reference_voice_id:id,effective_preset_id:'p1',preset:null,model_id:'m1',voice_key:'fake-low',options:{}};

function textOf(node){
 if(node===null||node===undefined)return '';
 if(typeof node==='string'||typeof node==='number')return String(node);
 if(Array.isArray(node))return node.map(textOf).join('');
 if(typeof node==='object'){
  if(node.children!==undefined&&node.children!==null)return textOf(node.children);
  return textOf(node.props?.children);
 }
 return '';
}
const buttons=tree=>tree.root.findAll(node=>node.type==='button');
const buttonByText=(tree,text)=>buttons(tree).find(node=>textOf(node).includes(text));
const openSheet=(tree,title)=>tree.root.findAllByType(Sheet).find(sheet=>sheet.props.open&&String(sheet.props.title??'').includes(title));
const dialogButton=(dialog,text)=>dialog.findAll(node=>node.type==='button').find(node=>textOf(node).includes(text));

test('defaultReferenceSelection backfills the book default and defers or falls back correctly',()=>{
 const items=[voice({id:'11111111-2222-3333-4444-555555555555'}),voice({id:'22222222-3333-4444-5555-666666666666'})];
 assert.equal(defaultReferenceSelection(items[0].id,items),items[0].id);
 assert.equal(defaultReferenceSelection('33333333-4444-5555-6666-777777777777',items),'','a deleted default falls back to none');
 assert.equal(defaultReferenceSelection(null,items),'');
 assert.equal(defaultReferenceSelection(undefined,items),'');
 assert.equal(defaultReferenceSelection(items[0].id,null),undefined,'loading defers the choice');
});

test('defaultsView accepts only string, null or missing reference_voice_id',()=>{
 const base={is_explicit:true,preset_id:'p1',effective_preset_id:'p1',model_id:'m1',voice_key:'vk',options:{}};
 assert.doesNotThrow(()=>defaultsView({...base,reference_voice_id:id}));
 assert.doesNotThrow(()=>defaultsView({...base,reference_voice_id:null}));
 assert.doesNotThrow(()=>defaultsView(base));
 assert.throws(()=>defaultsView({...base,reference_voice_id:42}));
 assert.throws(()=>defaultsView({...base,reference_voice_id:{}}));
});

test('sttAvailabilityView validates the strict availability shape',()=>{
 assert.equal(sttAvailabilityView({available:true}),true);
 assert.equal(sttAvailabilityView({available:false}),false);
 assert.throws(()=>sttAvailabilityView({}));
 assert.throws(()=>sttAvailabilityView({available:'yes'}));
 assert.throws(()=>sttAvailabilityView(null));
});

test('the picker keeps the preview button out of the radio label',()=>{
 const html=renderToStaticMarkup(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoicePicker,{items:[voice()],value:'',onChange(){}})));
 const labels=[...html.matchAll(/<label class="rv-option-radio"[^>]*>([\s\S]*?)<\/label>/g)].map(match=>match[1]);
 assert.equal(labels.length,1);
 for(const label of labels)assert.ok(!label.includes('<button'),'the radio label must not nest the preview button');
 assert.match(html,/<button class="p0-demo[^"]*rv-compact/);
 assert.ok(!labels.some(label=>label.includes('试听')),'radio accessible names stay free of preview button text');
});

test('the generate sheet backfills the book default reference and keeps it when saving defaults',async()=>{
 const calls=[];
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/tts/clone-models')return Promise.resolve({items:models});
  if(path==='/speech-workflow')return Promise.resolve(disabledFlow);
  if(path==='/tts/presets')return Promise.resolve({items:[presetFixture]});
  if(path.endsWith('/tts-defaults'))return Promise.resolve(defaultsFixture);
  if(path==='/reference-voices')return Promise.resolve({items:[voice()]});
  if(path.endsWith('/generate'))return Promise.resolve({id:'job-1'});
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(GenerateSheet,{api,sectionId:'s1',bookId:'b1',title:'验收节',onClose(){},onQueued(){}})));});
 await act(async()=>{});
 const checked=tree.root.findAll(node=>node.type==='input'&&node.props.name==='reference-voice'&&node.props.checked).map(node=>node.props.value);
 assert.deepEqual(checked,[id],'the book default reference voice is preselected');
 await act(async()=>{buttonByText(tree,'加入生成队列').props.onClick();});
 await act(async()=>{});
 await act(async()=>{});
 const generated=calls.find(call=>call.path.endsWith('/generate'));
 const saved=calls.find(call=>call.path.endsWith('/tts-defaults')&&call.method==='PUT');
 assert.ok(generated,'generate was submitted');
 assert.match(generated.body,new RegExp(`"reference_voice_id":"${id}"`));
 assert.ok(saved,'book defaults were saved');
 assert.match(saved.body,new RegExp(`"reference_voice_id":"${id}"`),'saving defaults must not erase the reference');
 await act(async()=>{tree.unmount();});
});

test('upload errors render inside the sheet, reset on close, and the file picker is a real button',async()=>{
 const calls=[];
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET'});
  if(path==='/reference-voices'&&options.method!=='POST')return Promise.resolve({items:[]});
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  if(path==='/reference-voices'&&options.method==='POST')return Promise.reject(new ApiError('http','参考语音太短，请上传至少 3 秒的音频。',422,'VALIDATION_FAILED'));
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
 await act(async()=>{});
 assert.ok(textOf(tree.toJSON()).includes('上传第一条参考声音'),'the empty state is visible');
 await act(async()=>{buttonByText(tree,'上传参考声音').props.onClick();});
 const alerts=()=>tree.root.findAll(node=>node.props.role==='alert');
 const banners=()=>tree.root.findAll(node=>String(node.props.className??'').includes('p0-banner'));
 assert.equal(alerts().length,0);
 const submit=async()=>{await tree.root.findAll(node=>node.type==='form')[0].props.onSubmit({preventDefault(){}});};
 await act(async()=>{await submit();});
 assert.ok(alerts().some(node=>textOf(node).includes('请先选择音频文件')),'the missing-file error renders inside the sheet');
 assert.equal(banners().length,0,'sheet errors never land on the page-level banner');
 const fileInput=tree.root.findAll(node=>node.type==='input'&&node.props.type==='file')[0];
 assert.equal(fileInput.props.tabIndex,-1);
 assert.ok(buttons(tree).some(node=>textOf(node).includes('选择文件')),'the file picker is a real focusable button');
 await act(async()=>{fileInput.props.onChange({target:{files:[{size:1024,name:'验收声音.wav'}],value:''}});});
 await act(async()=>{await submit();});
 assert.ok(alerts().some(node=>textOf(node).includes('参考语音太短')),'the backend 422 renders inside the sheet');
 await act(async()=>{buttonByText(tree,'关闭').props.onClick();});
 await act(async()=>{buttonByText(tree,'上传参考声音').props.onClick();});
 assert.equal(alerts().length,0,'errors reset when the sheet reopens');
 await act(async()=>{tree.unmount();});
});

test('voice card keeps downloads inside the actions column of its three-column grid',async()=>{
 const api={request:path=>Promise.resolve(path==='/reference-voices'?{items:[voice()]}:{available:false})};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
 try{
  const card=tree.root.findByProps({className:'rv-list'}).findByType('li');
  const columns=card.findAll(node=>node!==card&&typeof node.type==='string',{deep:false});
  assert.deepEqual(columns.map(child=>child.props.className.trim()),['p0-demo','rv-vbody','rv-vops']);
  const download=columns[2].findByType('a');
  assert.equal(download.props.href,voice().audio_url);
 }finally{await act(async()=>{tree.unmount();});}
});

test('the edit drawer disables transcription with helper text while STT is unavailable',async()=>{
 const calls=[];
 const api={request(path){
  calls.push(path);
  if(path==='/reference-voices')return Promise.resolve({items:[voice({has_transcript:false,transcript:''})]});
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
 await act(async()=>{});
 await act(async()=>{buttonByText(tree,'自动转写').props.onClick();});
 assert.equal(buttonByText(tree,'语音识别自动转写').props.disabled,true,'the transcribe button is disabled while STT is unavailable');
 assert.ok(textOf(tree.toJSON()).includes('语音识别暂不可用，可先手动输入参考文本'),'the helper text is shown');
 assert.ok(!calls.some(path=>path.endsWith('/transcribe')),'no transcription is attempted');
 await act(async()=>{tree.unmount();});
});

// --- clone-eligibility gating ---

const shortVoice=()=>{const v=voice({id:'33333333-3333-4333-8333-333333333333',name:'清脆少女短样音',duration_ms:6400,minimax_eligible:false});v.audio_url=`/api/v1/reference-voices/${v.id}/audio`;return v;};
const kindPreset=(id,kind,extra={})=>({...presetFixture,id,provider_kind:kind,...extra});
const referenceRadios=tree=>tree.root.findAll(node=>node.type==='input'&&node.props.name==='reference-voice');
const reasonCopy='MiniMax 云端克隆要求 10 秒–5 分钟音频（VoiceStudio 可用）';

test('MiniMax gating disables <10s sources with the design reason, VoiceStudio keeps everything selectable',()=>{
 const html=renderToStaticMarkup(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoicePicker,{items:[shortVoice(),voice()],value:'',onChange(){},minDurationMs:10_000,minReason:reasonCopy})));
 assert.match(html,new RegExp('时长 0:06.4 · '+reasonCopy.replace(/[.*+?^${}()|[\]\\]/g,'\\$&')),'the disabled row explains the provider requirement');
 assert.match(html,/rv-option-ineligible/,'the ineligible row carries the styling hook');
 const vs=renderToStaticMarkup(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoicePicker,{items:[shortVoice(),voice()],value:'',onChange(){}})));
 assert.ok(!vs.includes('rv-option-ineligible'),'VoiceStudio has no duration gate');
 assert.ok(!vs.includes(reasonCopy));
});

test('the disabled option keeps semantics on the radio control, not a role-less container',()=>{
 let tree;
 act(()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoicePicker,{items:[shortVoice()],value:'',onChange(){},minDurationMs:10_000,minReason:reasonCopy})));});
 const radios=referenceRadios(tree).filter(node=>node.props.value!=='');
 assert.equal(radios.length,1);
 assert.equal(radios[0].props.disabled,true,'the native radio is disabled');
 assert.equal(radios[0].props['aria-disabled'],true,'aria-disabled sits on the control');
 const containers=tree.root.findAll(node=>typeof node.type==='string'&&node.type==='div'&&node.props.className?.includes('rv-option'));
 assert.ok(containers.every(node=>node.props['aria-disabled']===undefined),'no aria-disabled on role-less wrappers');
 act(()=>{tree.unmount();});
});

async function sheetWith(presets,voicesItems,defaultsReference){
 const calls=[];
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/tts/clone-models')return Promise.resolve({items:models});
  if(path==='/speech-workflow')return Promise.resolve(disabledFlow);
  if(path==='/tts/presets')return Promise.resolve({items:presets});
  if(path.endsWith('/tts-defaults'))return Promise.resolve({is_explicit:true,preset_id:presets[0]?.id??null,reference_voice_id:defaultsReference??null,effective_preset_id:presets[0]?.id??null,preset:null,model_id:'m1',voice_key:'v',options:{}});
  if(path==='/reference-voices')return Promise.resolve({items:voicesItems});
  if(path.endsWith('/generate'))return Promise.resolve({id:'job-1'});
  if(path.endsWith('/tts-defaults')&&options.method==='PUT')return Promise.resolve({});
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(GenerateSheet,{api,sectionId:'s1',bookId:'b1',title:'验收节',onClose(){},onQueued(){}})));});
 await act(async()=>{});
 return {calls,tree,api};
}
const switchPreset=async(tree,presetId)=>{
 await source(tree,'preset');
 const radio=tree.root.findAll(node=>node.props.role==='radio'&&node.props['data-preset']===presetId)[0];
 assert.ok(radio,`preset ${presetId} is rendered`);
 await act(async()=>{radio.props.onClick();});
 await act(async()=>{});
};
const submitSheet=async(tree)=>{
 await act(async()=>{buttonByText(tree,'加入生成队列').props.onClick();});
 await act(async()=>{});
 await act(async()=>{});
};

test('changing model clears the private selection and never falls back to a preset',async t=>{
 const {tree,calls}=await sheetWith([],[shortVoice()],shortVoice().id);
 t.after(()=>act(()=>tree.unmount()));
 assert.ok(referenceRadios(tree)[0].props.checked);
 await changeModel(tree,'m2');
 assert.equal(referenceRadios(tree)[0].props.disabled,true);
 assert.equal(referenceRadios(tree)[0].props.checked,false);
 assert.ok(textOf(tree.toJSON()).includes(reasonCopy));
 await submitSheet(tree);
 assert.ok(!calls.some(c=>c.path.endsWith('/generate')));
});

test('switching to an xAI preset hides the picker, clears the reference and submits without it',async()=>{
 let tree;
 try{
 const {calls}=await sheetWith([kindPreset('p-vs','voicestudio',{is_site_default:true}),kindPreset('p-xai','xai')],[voice()],id).then(sheet=>{tree=sheet.tree;return sheet;});
 assert.ok(referenceRadios(tree).length>0,'the picker renders under VoiceStudio');
 await switchPreset(tree,'p-xai');
 assert.equal(referenceRadios(tree).length,0,'the reference picker is gone for xAI');
 assert.ok(!textOf(tree.toJSON()).includes('参考声音（可选）'));
 await submitSheet(tree);
 const generated=calls.find(call=>call.path.endsWith('/generate'));
 assert.ok(generated,'generate was submitted');
 assert.ok(!generated.body.includes('reference_voice_id'),'a cleared reference never reaches the xAI payload');
 }finally{if(tree)await act(async()=>{tree.unmount();});}
});

test('without public presets a private model works for generation and defaults',async t=>{
 const {tree,calls}=await sheetWith([],[voice()],null);
 t.after(()=>act(()=>tree.unmount()));
 await source(tree,'personal');
 await changeModel(tree,'m1');
 await act(async()=>referenceRadios(tree)[0].props.onChange());
 await submitSheet(tree);
 for(const method of ['POST','PUT'])assert.deepEqual(JSON.parse(calls.find(c=>c.method===method).body),{model_id:'m1',reference_voice_id:id});
});

test('the clone-gate error codes map to actionable Chinese messages',async()=>{
 for(const [code,message] of [['REFERENCE_VOICE_NOT_FOUND','找不到参考声音，请重新选择本人的录音。'],['REFERENCE_VOICE_CHANGED','参考声音内容已变化，请恢复原录音、语言和逐字稿，或取消后重新生成。'],['CLONE_MODEL_UNAVAILABLE','个人声音模型未开放或已停用，请重新选择或联系管理员。'],['REFERENCE_VOICE_UNSUPPORTED','所选生成来源不支持参考声音。'],['REFERENCE_VOICE_INELIGIBLE','参考声音时长不满足所选生成来源的克隆要求。']]){
  const session=new SessionContext();session.setCsrf('synthetic-token');
  const api=createApiClient(session,'https://localhost',async()=>new Response(JSON.stringify({error:{code,message:'后端原文'}}),{status:422,headers:{'content-type':'application/json'}}));
  await assert.rejects(api.request('/sections/{id}/generate',{method:'POST',pathParams:{id:'s1'},body:'{}'}),error=>error.code===code&&error.message===message,code);
 }
});

// --- BatchGenerateSheet gating, clearing and payload ---

const batchBook={id:'b1',title:'合成书',version:1,chapters:[{id:'c1',title:'合成章',version:1,sections:[{id:'s1',title:'合成节',version:1,char_count:6}]}]};
async function batchSheet(presets,voicesItems,defaultsReference){
 const calls=[];
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/tts/clone-models')return Promise.resolve({items:models});
  if(path==='/speech-workflow')return Promise.resolve(disabledFlow);
  if(path==='/tts/presets')return Promise.resolve({items:presets});
  if(path.endsWith('/tts-defaults'))return Promise.resolve({is_explicit:true,preset_id:presets[0]?.id??null,reference_voice_id:defaultsReference??null,effective_preset_id:presets[0]?.id??null,preset:null,model_id:'m1',voice_key:'v',options:{}});
  if(path==='/reference-voices')return Promise.resolve({items:voicesItems});
  if(path.endsWith('/generate-batch/preview'))return Promise.resolve({will_queue:1,skipped:0,already_queued:0,total_chars:6,eta_seconds:1});
  if(path.endsWith('/generate-batch'))return Promise.resolve({batch_id:'batch-1',queued:1,skipped:0,already_queued:0});
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(BatchGenerateSheet,{api,book:batchBook,initialScope:{kind:'book'},selectedIds:[],onReselect(){},onClose(){},onQueued(){}})));});
 // The preview request is debounced by 300 ms.
 await act(async()=>{await new Promise(resolve=>setTimeout(resolve,450));});
 return {calls,tree,api};
}
const batchBodies=(calls,suffix)=>calls.filter(call=>call.path.endsWith(suffix)).map(call=>String(call.body??''));
const previewBodies=calls=>batchBodies(calls,'/generate-batch/preview');
const batchSubmitBodies=calls=>batchBodies(calls,'/generate-batch');

test('the batch sheet filters the reference out of preview and submit for xAI, and clears the state',async()=>{
 let tree;
 try{
 const sheet=await batchSheet([kindPreset('p-vs','voicestudio',{is_site_default:true}),kindPreset('p-xai','xai')],[shortVoice()], '33333333-3333-4333-8333-333333333333');
 tree=sheet.tree;
 // VoiceStudio keeps the book default reference in the preview payload.
 assert.ok(previewBodies(sheet.calls).some(body=>body.includes('reference_voice_id')),'the preview carries the eligible reference');
 await switchPreset(tree,'p-xai');
 await act(async()=>{await new Promise(resolve=>setTimeout(resolve,450));});
 assert.equal(referenceRadios(tree).length,0,'the picker is hidden for xAI');
 assert.ok(!textOf(tree.toJSON()).includes('参考声音（可选）'));
 const previews=previewBodies(sheet.calls);
 assert.ok(previews.length>1,'the preview refires after the preset switch');
 assert.ok(!previews.at(-1).includes('reference_voice_id'),'the xAI preview drops the reference');
 await act(async()=>{buttonByText(tree,'加入生成队列').props.onClick();});
 await act(async()=>{});
 const batch=batchSubmitBodies(sheet.calls);
 assert.ok(batch.length>=1,'the batch was submitted');
 assert.ok(!batch.at(-1).includes('reference_voice_id'),'the xAI submit drops the reference');
 }finally{if(tree)await act(async()=>{tree.unmount();});}
});

test('private batch preview and submit share an exclusive selection with no presets',async t=>{
 const {tree,calls}=await batchSheet([],[shortVoice()],shortVoice().id);
 t.after(()=>act(()=>tree.unmount()));
 const expected={model_id:'m1',reference_voice_id:shortVoice().id,scope:{kind:'book'},skip_existing:true};
 assert.deepEqual(JSON.parse(previewBodies(calls).at(-1)),expected);
 await submitSheet(tree);
 assert.deepEqual(JSON.parse(batchSubmitBodies(calls).at(-1)),expected);
 for(const attempt of calls.filter(c=>c.path.includes('/generate-batch'))){
  assert.equal(attempt.headers['X-Reference-Version'],'1');
  assert.ok(!('X-Preset-Version' in attempt.headers));
 }
});
test('changing to MiniMax invalidates an incompatible pending batch',async t=>{
 const {tree,calls}=await batchSheet([],[shortVoice()],shortVoice().id);
 t.after(()=>act(()=>tree.unmount()));
 await changeModel(tree,'m2');
 await act(async()=>{await new Promise(resolve=>setTimeout(resolve,450));});
 assert.equal(previewBodies(calls).length,1);
 assert.ok(buttonByText(tree,'加入生成队列').props.disabled);
 assert.ok(textOf(tree.toJSON()).includes(reasonCopy));
});

// --- a 412 edit conflict refetches and merges instead of
// leaving the user saving against a stale version. ---
test('reference voice first delete confirmation explains Factory cleanup and keeps force deletion',async()=>{
 let deleted=false,deleteCalls=0;
 const calls=[];
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',query:options.query});
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  if(path==='/reference-voices')return Promise.resolve({items:deleted?[]:[voice({version:1})]});
  if(path==='/reference-voices/{id}'&&options.method==='DELETE'){
   deleteCalls++;
   if(!deleted){
    const error=new ApiError('http','仍有生成任务在使用这个参考声音。',409,'REFERENCE_VOICE_IN_USE');
    error.affectedJobs=3;
    return Promise.reject(error);
   }
   return Promise.resolve(null);
  }
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 try{
  await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
  await act(async()=>{});
  const menuDelete=()=>buttons(tree).find(node=>textOf(node).trim()==='删除'&&node.props.role==='menuitem');
  const deleteDialog=()=>openSheet(tree,'删除参考声音')??openSheet(tree,'仍有任务在使用');
  const text=(node)=>textOf(node);
  // First confirmation, before any 409, must describe the Factory cleanup scope.
  await act(async()=>{menuDelete().props.onClick();});
  let dialog=deleteDialog();
  assert.ok(dialog);
  let copy=text(dialog);
  assert.match(copy,/使用这个参考声音的 Speech Factory 未完成任务/);
  assert.match(copy,/可复用的失败录音/);
  assert.match(copy,/已生成待入库的远端成果/);
  assert.match(copy,/已入库音频不受影响/);
  assert.match(copy,/历史记录保留入队时的声音名称/);
  assert.equal(deleteCalls,0);
  // Cancel sends no DELETE.
  await act(async()=>{dialogButton(dialog,'取消').props.onClick();});
  assert.equal(deleteCalls,0);
  assert.equal(deleteDialog(),undefined);
  // A 409 keeps the existing conflict confirmation and force semantics.
  await act(async()=>{menuDelete().props.onClick();});
  dialog=deleteDialog();
  await act(async()=>{dialogButton(dialog,'删除').props.onClick();});
  await act(async()=>{await Promise.resolve();});
  dialog=openSheet(tree,'仍有任务在使用');
  assert.ok(dialog);
  copy=text(dialog);
  assert.equal(deleteCalls,1);
  assert.match(copy,/仍有 3 个生成任务正在使用这个参考声音/);
  assert.match(copy,/强制删除会取消这些任务并清理来源副本/);
  assert.match(copy,/其他来源未完成的生成可能失败/);
  assert.match(copy,/可复用的失败录音/);
  assert.match(copy,/已生成待入库的远端成果/);
  assert.match(copy,/已入库音频不受影响/);
  assert.ok(dialogButton(dialog,'强制删除'));
  await act(async()=>{dialogButton(dialog,'取消').props.onClick();});
  assert.equal(deleteCalls,1,'cancelling the conflict dialog sends no DELETE');
  assert.equal(deleteDialog(),undefined);
  // Confirming the conflict force-deletes with ?force=true.
  await act(async()=>{menuDelete().props.onClick();});
  dialog=deleteDialog();
  await act(async()=>{dialogButton(dialog,'删除').props.onClick();});
  await act(async()=>{await Promise.resolve();});
  dialog=openSheet(tree,'仍有任务在使用');
  assert.ok(dialog);
  deleted=true;
  await act(async()=>{dialogButton(dialog,'强制删除').props.onClick();});
  await act(async()=>{await Promise.resolve();});
  const deletes=calls.filter(call=>call.method==='DELETE');
  assert.equal(deleteCalls,3);
  assert.deepEqual(deletes.map(call=>call.query), [undefined,undefined,{force:'true'}]);
  assert.equal(deleteDialog(),undefined);
  assert.equal(textOf(tree.toJSON()).includes('林先生沉稳旁白'),false);
 }finally{await act(async()=>tree?.unmount());}
});

test('a 412 edit conflict refetches the library and retries against the fresh version',async()=>{
 const calls=[];
 let getSeen=0,patchSeen=0;
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  if(path==='/reference-voices'&&options.method!=='PATCH'){
   getSeen++;
   // First load sees version 1; the post-conflict refetch sees the moved row.
   return Promise.resolve({items:[getSeen<=1?voice({version:1}):voice({version:2,name:'林先生沉稳旁白',transcript:'夜色渐渐漫过老街的青石板。'})]});
  }
  if(path==='/reference-voices/{id}'&&options.method==='PATCH'){
   patchSeen++;
   if(patchSeen===1)return Promise.reject(new ApiError('http','版本冲突',412,'VERSION_MISMATCH'));
   return Promise.resolve(voice({version:3}));
  }
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
 await act(async()=>{});
 await act(async()=>{buttonByText(tree,'编辑与转写').props.onClick();});
 const nameInput=()=>tree.root.findAll(node=>node.type==='input'&&node.props['data-initial-focus'])[0];
 const alerts=()=>tree.root.findAll(node=>node.props.role==='alert');
 const save=async()=>{
  await act(async()=>{tree.root.findAll(node=>node.type==='form')[0].props.onSubmit({preventDefault(){}});});
  await act(async()=>{const confirm=buttonByText(tree,'确认保存');assert.ok(confirm);confirm.props.onClick();});
  // saveEdit() is fire-and-forget inside onSubmit: drain its promise chain.
  await act(async()=>{});
  await act(async()=>{});
 };
 await act(async()=>{nameInput().props.onChange({target:{value:'我的改名'}});});
 await save();
 assert.ok(alerts().some(node=>textOf(node).includes('已在别处更新')),'the conflict explains the reload');
 assert.equal(nameInput().props.value,'我的改名','the user\'s own edit survives the merge');
 const patches=calls.filter(call=>call.method==='PATCH');
 assert.equal(patches.length,1);
 assert.equal(patches[0].headers['If-Match'],'"1"','the first attempt used the stale version');
 // The drawer now carries version 2: a retry writes against the fresh ETag.
 await save();
 const retries=calls.filter(call=>call.method==='PATCH');
 assert.equal(retries.length,2,'the retry submits again');
 assert.equal(retries[1].headers['If-Match'],'"2"','the retry uses the refetched version');
 assert.ok(calls.filter(call=>call.path==='/reference-voices'&&call.method!=='PATCH').length>=2,'the library list was refetched');
 assert.ok(!tree.root.findAll(node=>node.type==='form').length,'the drawer closed after the successful save');
 await act(async()=>{tree.unmount();});
});

test('an untouched reference-voice edit is blocked and sends no PATCH',async()=>{
 let reads=0,patchSeen=0;
 const countingApi={request(path,options={}){
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  if(path==='/reference-voices'){
   reads++;
   return Promise.resolve({items:[voice({version:1,name:'旧名字'})]});
  }
  if(path==='/reference-voices/{id}'&&options.method==='PATCH'){patchSeen++;return Promise.reject(new Error('should not PATCH'));}
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api:countingApi})));});
 await act(async()=>{});
 await act(async()=>{buttonByText(tree,'编辑与转写').props.onClick();});
 const saveButton=()=>buttonByText(tree,'保存更改');
 assert.equal(saveButton().props.disabled,true,'unchanged edit disables the save button');
 await act(async()=>{tree.root.findAll(node=>node.type==='form')[0].props.onSubmit({preventDefault(){}});});
 await act(async()=>{});
 await act(async()=>{});
 assert.equal(patchSeen,0);
 assert.equal(reads,1,'no reload or write happened');
 assert.ok(tree.root.findAll(node=>node.props.role==='alert').some(node=>textOf(node).includes('没有修改需要保存')));
 await act(async()=>{tree.unmount();});
});

test('editing a reference voice requires confirmation and cancel sends no PATCH',async()=>{
 const calls=[];
 let patchSeen=0;
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  if(path==='/reference-voices')return Promise.resolve({items:[voice({version:1,name:'旧名字'})]});
  if(path==='/reference-voices/{id}'&&options.method==='PATCH'){
   patchSeen++;
   return Promise.resolve(voice({version:2,name:'新名字'}));
  }
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
 await act(async()=>{});
 await act(async()=>{buttonByText(tree,'编辑与转写').props.onClick();});
 const nameInput=()=>tree.root.findAll(node=>node.type==='input'&&node.props['data-initial-focus'])[0];
 await act(async()=>{nameInput().props.onChange({target:{value:'新名字'}});});
 assert.equal(buttonByText(tree,'保存更改').props.disabled,false);
 await act(async()=>{tree.root.findAll(node=>node.type==='form')[0].props.onSubmit({preventDefault(){}});});
 await act(async()=>{});
 assert.match(textOf(tree.toJSON()),/保存参考声音修改/);
 assert.match(textOf(tree.toJSON()),/未完成、可重试以及已生成待入库的 Speech Factory 整节任务会被取消/);
 assert.equal(patchSeen,0,'confirmation is required before PATCH');
 await act(async()=>{buttonByText(tree,'取消').props.onClick();});
 await act(async()=>{});
 assert.equal(patchSeen,0,'cancel does not call the API');
 await act(async()=>{tree.root.findAll(node=>node.type==='form')[0].props.onSubmit({preventDefault(){}});});
 await act(async()=>{});
 await act(async()=>{buttonByText(tree,'确认保存').props.onClick();});
 await act(async()=>{});
 await act(async()=>{});
 assert.equal(patchSeen,1);
 const patch=calls.find(call=>call.method==='PATCH');
 assert.equal(patch.headers['If-Match'],'"1"');
 assert.equal(JSON.parse(patch.body).name,'新名字');
 await act(async()=>{tree.unmount();});
});

test('a 412 merge tracks dirty fields per field, so an unedited transcript adopts the server value (F-1)',async()=>{
 const calls=[];
 let getSeen=0,patchSeen=0;
 // Server row v1 is what the drawer opens with; after the conflict the server
 // moved the transcript (and version) but left the name alone.
 const api={request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/reference-voices/transcribe-availability')return Promise.resolve({available:false});
  if(path==='/reference-voices'&&options.method!=='PATCH'){
   getSeen++;
   return Promise.resolve({items:[getSeen<=1?voice({version:1}):voice({version:2,transcript:'服务器上的新文本。'})]});
  }
  if(path==='/reference-voices/{id}'&&options.method==='PATCH'){
   patchSeen++;
   if(patchSeen===1)return Promise.reject(new ApiError('http','版本冲突',412,'VERSION_MISMATCH'));
   return Promise.resolve(voice({version:3}));
  }
  return Promise.reject(new Error(`unexpected request ${path}`));
 }};
 let tree;
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoices,{api})));});
 await act(async()=>{});
 await act(async()=>{buttonByText(tree,'编辑与转写').props.onClick();});
 const nameInput=()=>tree.root.findAll(node=>node.type==='input'&&node.props['data-initial-focus'])[0];
 const transcriptArea=()=>tree.root.findAll(node=>node.type==='textarea')[0];
 const save=async()=>{
  await act(async()=>{tree.root.findAll(node=>node.type==='form')[0].props.onSubmit({preventDefault(){}});});
  await act(async()=>{const confirm=buttonByText(tree,'确认保存');assert.ok(confirm);confirm.props.onClick();});
  await act(async()=>{});
  await act(async()=>{});
 };
 // The user edits only the name; the transcript stays at the v1 value.
 await act(async()=>{nameInput().props.onChange({target:{value:'我的改名'}});});
 await save();
 // After the merge: the edited name is kept, the unedited transcript adopts
 // the server's new value, and the drawer now carries version 2.
 assert.equal(nameInput().props.value,'我的改名','the edited name survives');
 assert.equal(transcriptArea().props.value,'服务器上的新文本。','the unedited transcript adopts the server value instead of the stale one');
 await save();
 const retries=calls.filter(call=>call.method==='PATCH');
 assert.equal(retries.length,2,'the retry submits again');
 assert.equal(retries[1].headers['If-Match'],'"2"','the retry uses the refetched version');
 const body=JSON.parse(retries[1].body);
 assert.equal(body.name,'我的改名','the saved name is the user edit');
 assert.equal(body.transcript,'服务器上的新文本。','the saved transcript is the server value, not the stale drawer value');
 await act(async()=>{tree.unmount();});
});

// --- the defaults write now distinguishes omission (keep)
// from an explicit null (clear), so the sheet must always send the resolved
// choice to preserve the accepted UI behavior. ---
test('the generate sheet sends an explicit null reference when no reference is selected',async()=>{
 let tree;
 try{
 const {calls}=await sheetWith([kindPreset('p-mm','minimax',{is_site_default:true})],[shortVoice()],null).then(sheet=>{tree=sheet.tree;return sheet;});
 await submitSheet(tree);
 const generated=calls.find(call=>call.path.endsWith('/generate'));
 const saved=calls.find(call=>call.path.endsWith('/tts-defaults')&&call.method==='PUT');
 assert.ok(generated&&saved,'both writes were submitted');
 assert.ok(!generated.body.includes('reference_voice_id'),'the generate payload omits an unselected reference');
 assert.match(saved.body,/"reference_voice_id":null/,'the defaults write clears the stored reference explicitly');
 }finally{if(tree)await act(async()=>{tree.unmount();});}
});

test('VoiceStudio shows private Cantonese source separately from generated language and Qwen transcript gate',()=>{
 const render=(model,value)=>renderToStaticMarkup(React.createElement(DemoProvider,{pauseMain:()=>{}},React.createElement(ReferenceVoicePicker,{
  items:[voice({language:'yue',transcript:'  ',has_transcript:false})],value,onChange(){},
  model:{...models[0],requires_transcript:model==='qwen3-tts'}
 })));
 const qwen=render('qwen3-tts',id);
 assert.match(qwen,/保留粤语/);
 assert.match(qwen,/生成语言为 中文（普通话）/);
 assert.match(qwen,/补充逐字稿/);
 assert.doesNotMatch(qwen,/全渠道可用/);
 assert.match(render('qwen3-tts',''),/补充逐字稿/);
 assert.doesNotMatch(render('voxcpm2',id),/补充逐字稿/);
});

test('Qwen clone validation uses the recognized actionable local error',async()=>{
 const session=new SessionContext();session.setCsrf('synthetic-token');
 const message='Qwen 克隆需要与录音一致的逐字稿。请为参考声音补充逐字稿，或改用其他可用预设或模型。';
 const api=createApiClient(session,'https://localhost',async()=>new Response(JSON.stringify({error:{code:'REFERENCE_VOICE_INELIGIBLE',message}}),{status:422,headers:{'content-type':'application/json'}}));
 await assert.rejects(api.request('/sections/{id}/generate',{method:'POST',pathParams:{id:'s1'},body:'{}'}),error=>error.message===message);
});

test('independent catalogs survive failures and a late default cannot override manual selection',async t=>{
 for(const personal of [false,true]){
  const calls=[];
  let resolveDefault;
  const delayed=new Promise(resolve=>{resolveDefault=resolve;});
  const api={async request(path,options={}){
   if(path==='/speech-workflow')return Promise.resolve(disabledFlow);
   if(path==='/tts/presets'&&!personal)return {items:[presetFixture]};
   if(path==='/tts/clone-models'&&personal)return {items:models};
   if(path==='/reference-voices'&&personal)return {items:[voice()]};
   if(path.endsWith('/tts-defaults'))return delayed;
   if(path.endsWith('/generate')){calls.push(JSON.parse(options.body));return {id:'new-job'};}
   throw Error('unavailable');
  }};
  let tree;
  await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain(){}},React.createElement(GenerateSheet,{api,sectionId:'s',bookId:'b',title:'节',onClose(){},onQueued(){}})));});
  t.after(()=>act(()=>tree.unmount()));
  if(personal){
   await source(tree,'personal');
   await changeModel(tree,'m1');
   await act(async()=>referenceRadios(tree)[0].props.onChange());
  }else{
   await source(tree,'personal');
   await switchPreset(tree,presetFixture.id);
  }
  await act(async()=>resolveDefault(personal?null:defaultsFixture));
  await submitSheet(tree);
  assert.deepEqual(calls,[personal?{model_id:'m1',reference_voice_id:id}:{preset_id:presetFixture.id}]);
 }
});

test('personal voice metadata rejects malformed values and accepts older responses',async()=>{
 const {parseModel}=await import('../src/features/tts/types.ts');
 const admin={id:'m',provider_id:'p',model_key:'k',display_name:'模型',enabled:true,present:true,sort_order:0,default_voice_key:null,default_options:{},capabilities:{},option_schema:{fields:[]}};
 assert.doesNotThrow(()=>parseModel(admin));
 assert.doesNotThrow(()=>parseModel({...admin,clone_enabled:null,clone_supported:true}));
 for(const patch of [{clone_enabled:'false'},{clone_supported:1},{clone_supported:null}])assert.throws(()=>parseModel({...admin,...patch}));
 const personal={...defaultsFixture,preset_id:null,effective_preset_id:null,voice_key:null,reference_voice_name:'声音',reference_version:1,clone_model:models[0]};
 assert.doesNotThrow(()=>defaultsView(personal));
 for(const patch of [{reference_voice_name:3},{reference_version:0},{reference_version:'1'},{clone_model:{}},{clone_model:models[1]},{clone_model:{...models[0],online:1}},{clone_model:{...models[0],incompatible_reference_ids:[42]}}])assert.throws(()=>defaultsView({...personal,...patch}));
});

for(const batch of [false,true])test((batch?'batch':'single')+' keeps personal choice and rechecks health before enqueue',async t=>{
 let online=true,writes=0;
 const api={async request(path){
  if(path==='/jobs/quality-policy')return {recipient:null,version:1};
  if(path==='/tts/clone-models')return {items:models.map(m=>({...m,online}))};
  if(path==='/speech-workflow')return Promise.resolve(disabledFlow);
  if(path==='/tts/presets')return {items:[]};
  if(path.endsWith('/tts-defaults'))return null;
  if(path==='/reference-voices')return {items:[voice()]};
  if(path.endsWith('/preview'))return {will_queue:1,skipped:0,already_queued:0,total_chars:6,eta_seconds:1};
  writes++;throw Error(path);
 }};
 let tree;
 const props={api,book:batchBook,initialScope:{kind:'book'},selectedIds:[],onReselect(){},sectionId:'s1',bookId:'b1',title:'节',onClose(){},onQueued(){}};
 await act(async()=>{tree=create(React.createElement(DemoProvider,{pauseMain(){}},React.createElement(batch?BatchGenerateSheet:GenerateSheet,props)));});
 t.after(()=>act(()=>tree.unmount()));
 await source(tree,'personal');
 await changeModel(tree,'m1');
 await act(async()=>referenceRadios(tree)[0].props.onChange());
 assert.equal(referenceRadios(tree).find(r=>r.props.checked)?.props.value,id);
 if(batch)await act(async()=>{await new Promise(resolve=>setTimeout(resolve,450));});
 assert.equal(buttonByText(tree,'加入生成队列').props.disabled,false);
 online=false;
 await submitSheet(tree);
 assert.equal(writes,0);
 assert.ok(buttonByText(tree,'加入生成队列').props.disabled);
});
