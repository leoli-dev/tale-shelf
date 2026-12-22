import {test} from 'node:test';
import assert from 'node:assert/strict';
import {validQuickDefault,audioView,sameAudioSnapshot} from '../src/features/tts/audio-data.ts';
import {languages,languageName,voiceQuery,filterLanguage,speedSummary,renditionDuration,generatedDate,selectionItems,selectionStatus} from '../src/features/tts/audio-presentation.ts';
import React from 'react';
import {register} from 'node:module';
import {create,act} from 'react-test-renderer';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
register('./tsx-hooks.mjs',import.meta.url);
const {SectionAudioPanel}=await import('../src/features/tts/SectionAudioPanel.tsx');

test('quick generation requires a usable scoped explicit preset, including migrated private defaults',async()=>{
 const preset={available:true,provider_health:'ok',model_id:'m',model_display_name:'模型',voice_key:'v',voice_display_name:'声音'};
 const explicit={is_explicit:true,preset_id:'p',preset};
 assert.ok(await validQuickDefault({},explicit));
 for(const value of [null,{...explicit,is_explicit:false},{...explicit,preset_id:null},{...explicit,preset:null},{...explicit,preset:{...preset,available:false}},{...explicit,preset:{...preset,provider_health:'offline'}}])assert.equal(await validQuickDefault({},value),null);
 assert.ok(await validQuickDefault({},{...explicit,preset:{...preset,enabled:false,book_only:true}}));
});
test('audio response rejects foreign URLs and malformed state',()=>{const base={section_id:'s',current_revision_id:'r',selected_rendition_id:null,effective_rendition_id:null,items:[],active_jobs:[]};assert.deepEqual(audioView(base),base);assert.throws(()=>audioView({...base,active_jobs:[{id:'x',status:'completed'}]}));assert.throws(()=>audioView({...base,items:[{id:'x',file_url:'https://elsewhere.invalid/audio'}]}));});
test('audio polling equality includes all snapshot fields and ignores object key ordering',()=>{
 const base={section_id:'s',current_revision_id:'r',selected_rendition_id:null,effective_rendition_id:'a',items:[{id:'a',options:{speed:1,emotion:'calm'},preset_name:'原声音'}],active_jobs:[{id:'j',status:'running',chunks_done:1,chunks_total:3}]};
 assert.ok(sameAudioSnapshot(base,structuredClone(base)));
 assert.ok(sameAudioSnapshot(base,{...base,items:[{preset_name:'原声音',options:{emotion:'calm',speed:1},id:'a'}]}));
 for(const patch of [{section_id:'other'},{current_revision_id:'new'},{selected_rendition_id:'a'},{effective_rendition_id:null},{items:[]},{items:[{...base.items[0],preset_name:'新声音'}]},{items:[{...base.items[0],options:{speed:1.2,emotion:'calm'}}]},{active_jobs:[{...base.active_jobs[0],chunks_done:2}]},{active_jobs:[{...base.active_jobs[0],status:'paused'}]},{active_jobs:[]}])assert.equal(sameAudioSnapshot(base,{...base,...patch}),false,JSON.stringify(patch));
 assert.equal(sameAudioSnapshot(base,null),false);
 assert.equal(sameAudioSnapshot([],{}),false);
});
test('generation language choices keep API order and only show two distinct nonempty values',()=>{for(const values of [[],['zh'],['zh','','zh']])assert.ok(languages(values).length<2);assert.deepEqual(languages(['en','zh','en','']),['en','zh']);assert.deepEqual(['zh','en','ja','ko','yue','fr'].map(languageName),['中文','英语','日语','韩语','粤语','fr']);assert.deepEqual(voiceQuery('合成','en','next'),{q:'合成',language:'en',cursor:'next'});assert.deepEqual(voiceQuery('',''),{});assert.equal(filterLanguage('same',{modelId:'same',value:'en'}),'en');assert.equal(filterLanguage('new',{modelId:'old',value:'en'}),'');});
test('rendition summary and date use the approved exact text',()=>{assert.equal(speedSummary({speed:1}),'');assert.equal(speedSummary({speed:1.1}),'语速 1.1');assert.equal(speedSummary({speed:1.05}),'语速 1.05');assert.equal(speedSummary({speed:'1.1'}),'');assert.equal(speedSummary({emotion:'calm'}),'');const now=new Date(2026,10,29);assert.equal(generatedDate(new Date(2026,10,28).getTime(),now),'11月28日 00:00:00 入库');assert.equal(generatedDate(new Date(2025,0,2).getTime(),now),'2025年1月2日 00:00:00 入库');});
test('selection menu and clear announcements describe the returned effective version',()=>{assert.deepEqual(selectionItems(true),['取消选定','删除']);assert.deepEqual(selectionItems(false),['设为本节播放版本','删除']);assert.equal(selectionStatus('id','id'),'已设为本节播放版本。');assert.equal(selectionStatus(null,'current'),'已取消选定，将自动播放当前正文最新生成的版本。');assert.equal(selectionStatus(null,null),'已取消选定。当前正文还没有音频。');});
test('personal quick generation requires eligible owned metadata and never borrows a preset',async()=>{
 const model={online:true,model_id:'m',model_display_name:'模型'};
 const personal={is_explicit:true,preset_id:null,model_id:'m',reference_voice_name:'我的声音',reference_voice_id:'v',reference_version:2,clone_model:model};
 const quick=await validQuickDefault({},personal);
 assert.equal(quick.voice.display_name,'我的声音');
 assert.equal(quick.model.model_id,'m');
 for(const patch of [{reference_version:0},{reference_voice_name:null},{clone_model:null},{model_id:'other'},{preset_id:'p'},{clone_model:{...model,online:false}}])assert.equal(await validQuickDefault({},{...personal,...patch}),null);
});

const h=React.createElement,noop=()=>{};
const ready={status:'done',granularity:'word'};
const audioWarning={level:'warning',unspoken_ratio:0.0183,worst_chunk_ratio:0.12,unspoken_units:176,units:9622};
const failedSpeech={status:'failed',granularity:'chunk',failure_reason:'speech_unreachable',audio_incomplete:audioWarning};
const doneWithWarning={status:'done',granularity:'word',audio_incomplete:audioWarning};
const failedReject={status:'failed',granularity:'chunk',failure_reason:'audio_incomplete',audio_incomplete:{level:'reject',unspoken_ratio:0.1291,worst_chunk_ratio:0.327,unspoken_units:4005,units:31032}};
function rendition(id,overrides={}){
 return {id,revision_id:'rev2',revision_number:2,is_current_revision:true,provider_label:'合成来源',model_display_name:'Speech 2.8',voice_display_name:'清晰中文',preset_name:'Speech 2.8 HD',duration_ms:1000,byte_size:100,created_at_ms:1,options:{},file_url:`/api/v1/audio/${id}/file`,...overrides};
}
const hd=rendition('hd',{preset_name:'Speech 2.8 HD',quality_job_id:'quality-hd'});
const turbo=rendition('turbo',{preset_name:'Speech 2.8 Turbo'});
const ara=rendition('ara',{preset_name:'Ara',voice_display_name:'Ara 音色'});
function valueOf(items,selected='hd',overrides={}){
 return {section_id:'section',current_revision_id:'rev2',selected_rendition_id:selected,effective_rendition_id:selected??items[0]?.id??null,items,active_jobs:[],...overrides};
}
function apiFor(states){
 const calls=[];
 const api={request:async(path,options={})=>{
  if(path==='/jobs/quality-policy')return {version:1,recipient:null};
  calls.push({path,options});
  if(path==='/audio/{id}/alignment'){
   const id=options.pathParams?.id;
   if(options.method==='POST'){states[id]={status:'queued',granularity:'chunk'};return {status:'queued'};}
   return structuredClone(states[id]);
  }
  if(path==='/books/{id}/tts-defaults')return null;
  throw Error('unexpected fixture path '+path);
 }};
 return {api,calls};
}
async function settle(){await act(async()=>{for(let i=0;i<8;i++)await Promise.resolve();await new Promise(resolve=>setImmediate(resolve));});}
async function mount(t,{items,selected='hd',states,props={}}){
 const stateMap={hd:ready,turbo:ready,ara:ready,...states};
 const {api,calls}=apiFor(stateMap);
 const base={api,value:valueOf(items,selected),error:'',notice:'',busy:false,playing:null,defaults:null,number:2,generate:noop,quick:noop,refresh:noop,play:noop,select:noop,remove:noop,act:noop,...props};
 let tree;
 await act(async()=>{tree=create(h(SectionAudioPanel,base));});
 await settle();
 t.after(async()=>{await act(async()=>tree.unmount());});
 const remountApi=async extra=>{
  const {states:nextStates,...rest}=extra??{};
  if(nextStates)Object.assign(stateMap,nextStates);
  const next=apiFor(stateMap);
  await act(async()=>{tree.update(h(SectionAudioPanel,{...base,api:next.api,...rest}));});
  await settle();
 };
 const update=async value=>{await act(async()=>tree.update(h(SectionAudioPanel,{...base,value})));};
 return {tree,api:base.api,states:stateMap,remountApi,update};
}
function nodeText(node){
 if(node==null||typeof node==='boolean')return '';
 if(typeof node==='string'||typeof node==='number')return String(node);
 if(Array.isArray(node))return node.map(nodeText).join('');
 return (node.children??[]).map(nodeText).join('');
}
const textOf=instance=>nodeText(instance.children);
const byClass=(root,name)=>root.findAll(n=>typeof n.props?.className==='string'&&n.props.className.split(' ').includes(name));
const renditions=root=>root.findAll(n=>n.type==='li'&&n.props&&n.props['data-rendition-id']);
const row=(root,id)=>renditions(root).find(n=>n.props['data-rendition-id']===id);
function isHidden(instance){let node=instance;while(node){if(node.props?.hidden===true)return true;node=node.parent;}return false;}
const visibleIds=root=>renditions(root).filter(n=>!isHidden(n)).map(n=>n.props['data-rendition-id']);
const allIds=root=>renditions(root).map(n=>n.props['data-rendition-id']);
const buttons=root=>root.findAllByType('button');
const buttonText=(root,text)=>buttons(root).find(b=>textOf(b).trim()===text);
const buttonLabel=(root,label)=>buttons(root).find(b=>b.props['aria-label']===label);
const toggleOf=root=>buttons(root).find(b=>/^(其他|音频)版本（/.test(textOf(b)));
const tooltipOf=root=>root.findAll(n=>n.props?.role==='tooltip');
const warningOf=root=>root.findAll(n=>n.props?.role==='img'&&/异常/.test(n.props['aria-label']??''));

test('three versions pin the selected HD card and keep Turbo/Ara collapsed until expanded',async t=>{
 const playCalls=[],selectCalls=[];
 const {tree}=await mount(t,{items:[hd,turbo,ara],selected:'hd',props:{play:r=>playCalls.push(r),select:id=>selectCalls.push(id)}});
 const root=tree.root;
 assert.deepEqual(allIds(root),['hd','turbo','ara']);
 assert.deepEqual(visibleIds(root),['hd']);
 const selectedSection=byClass(root,'section-audio-selected')[0];
 assert.match(textOf(selectedSection),/当前正文（第 2 版）/);
 assert.equal(renditions(selectedSection).length,1);
 assert.equal(row(root,'hd').findAll(n=>n.props?.className==='ts-tag'&&textOf(n)==='已选定').length,1);
 const toggle=toggleOf(root);
 assert.ok(toggle);
 assert.match(textOf(toggle),/^其他版本（2）$/);
 assert.equal(toggle.props['aria-expanded'],false);
 const body=byClass(root,'section-audio-others-body')[0];
 assert.equal(body.props.hidden,true);
 assert.equal(body.props.id,toggle.props['aria-controls']);
 assert.deepEqual(renditions(body).map(n=>n.props['data-rendition-id']),['turbo','ara']);
 // Ready state: check-caption icon, no always-visible row, planned copy on hover/focus/tap.
 const hdRow=row(root,'hd');
 assert.equal(tooltipOf(hdRow).length,0);
 assert.match(textOf(hdRow),/已选定/);
 assert.doesNotMatch(textOf(hdRow),/逐词字幕已就绪/);
 const readyButton=buttonLabel(hdRow,'逐词字幕已就绪');
 assert.ok(readyButton);
 await act(async()=>{readyButton.props.onMouseEnter();});
 assert.match(textOf(tooltipOf(hdRow)[0]),/^逐词字幕已就绪。仍可重新生成这段音频的跟读字幕。$/);
 await act(async()=>{readyButton.props.onMouseLeave();});
 assert.equal(tooltipOf(hdRow).length,0);
 await act(async()=>{readyButton.props.onFocus();});
 assert.equal(tooltipOf(hdRow).length,1);
 await act(async()=>{readyButton.props.onBlur();});
 assert.equal(tooltipOf(hdRow).length,0);
 await act(async()=>{readyButton.props.onClick();});
 assert.equal(tooltipOf(hdRow).length,1);
 await act(async()=>{readyButton.props.onClick();});
 assert.equal(tooltipOf(hdRow).length,0);
 // Playback and the more menu remain available; playing does not select.
 assert.equal(buttonLabel(hdRow,'播放 Speech 2.8 HD 版本').props['aria-label'],'播放 Speech 2.8 HD 版本');
 await act(async()=>{buttonLabel(hdRow,'播放 Speech 2.8 HD 版本').props.onClick();});
 assert.deepEqual(playCalls.map(r=>r.id),['hd']);
 assert.deepEqual(selectCalls,[]);
 assert.equal(row(root,'hd').findAll(n=>n.props?.className==='ts-tag'&&textOf(n)==='已选定').length,1);
 const menuTrigger=buttons(hdRow).find(b=>/版本的操作/.test(b.props['aria-label']??''));
 assert.match(menuTrigger.props['aria-label'],/Speech 2.8 HD 版本的操作/);
 const menuTexts=byClass(hdRow,'action-menu')[0].findAll(n=>n.type==='button'&&n.props?.role==='menuitem').map(textOf).map(v=>v.trim());
 assert.deepEqual(menuTexts,['取消选定','重新生成跟读字幕','检查尖音和音色变化','查看质检报告','删除']);
 assert.doesNotMatch(textOf(hdRow),/检查漏读和复读|外部质检未启用/);
 assert.ok(buttonLabel(hdRow,'Speech 2.8 HD · 第 2 版 · hd · 质检报告 · 查看质检报告'));
 assert.equal(buttonText(root,'生成另一版').props.disabled,false);
 // Expanding reveals exactly the two other versions with no duplicates.
 await act(async()=>{toggle.props.onClick();});
 assert.equal(toggle.props['aria-expanded'],true);
 assert.equal(body.props.hidden,false);
 assert.deepEqual(visibleIds(root),['hd','turbo','ara']);
 assert.deepEqual(allIds(root),['hd','turbo','ara']);
 assert.equal(new Set(allIds(root)).size,3);
});

test('switching pinned selection teleports the new version to the top without duplicates or omissions',async t=>{
 const {tree,remountApi}=await mount(t,{items:[hd,turbo,ara],selected:'hd'});
 await remountApi({value:valueOf([hd,turbo,ara],'turbo')});
 const root=tree.root;
 assert.deepEqual(allIds(root),['turbo','hd','ara']);
 assert.equal(new Set(allIds(root)).size,3);
 assert.equal(byClass(root,'section-audio-selected').length,1);
 assert.equal(renditions(byClass(root,'section-audio-selected')[0])[0].props['data-rendition-id'],'turbo');
 assert.equal(row(root,'turbo').findAll(n=>n.props?.className==='ts-tag'&&textOf(n)==='已选定').length,1);
 assert.equal(renditions(root).filter(r=>r.findAll(n=>n.props?.className==='ts-tag'&&textOf(n)==='已选定').length).length,1);
 assert.deepEqual(visibleIds(root),['turbo']);
 const toggle=toggleOf(root);
 assert.match(textOf(toggle),/^其他版本（2）$/);
 assert.equal(toggle.props['aria-expanded'],false);
 const body=byClass(root,'section-audio-others-body')[0];
 assert.deepEqual(renditions(body).map(n=>n.props['data-rendition-id']),['hd','ara']);
 await act(async()=>{toggle.props.onClick();});
 assert.deepEqual(visibleIds(root),['turbo','hd','ara']);
 assert.equal(new Set(allIds(root)).size,3);
});

test('unselected versions open the selectable list without choosing for the user',async t=>{
 const selectCalls=[];
 const {tree}=await mount(t,{items:[hd,turbo,ara],selected:null,props:{select:id=>selectCalls.push(id)}});
 const root=tree.root;
 assert.equal(byClass(root,'section-audio-selected').length,0);
 assert.equal(renditions(root).filter(r=>r.findAll(n=>n.props?.className==='ts-tag'&&textOf(n)==='已选定').length).length,0);
 const toggle=toggleOf(root);
 assert.match(textOf(toggle),/^音频版本（3）$/);
 assert.equal(toggle.props['aria-expanded'],true);
 assert.equal(byClass(root,'section-audio-others-body')[0].props.hidden,false);
 assert.deepEqual(visibleIds(root),['hd','turbo','ara']);
 assert.deepEqual(selectCalls,[]);
});

test('single version hides the fold entry in both selected and unselected states',async t=>{
 for(const selected of ['hd',null]){
  const {tree}=await mount(t,{items:[hd],selected});
  const root=tree.root;
  assert.equal(toggleOf(root),undefined);
  assert.equal(byClass(root,'section-audio-others-body').length,0);
  assert.deepEqual(visibleIds(root),['hd']);
  assert.equal(renditions(root).length,1);
  assert.match(textOf(root),/当前正文（第 2 版）/);
  assert.equal(renditions(root)[0].findAll(n=>n.props?.className==='ts-tag'&&textOf(n)==='已选定').length,selected==='hd'?1:0);
 }
});

test('current, historical and pinned old versions keep revision ownership and the old-version warning',async t=>{
 const oldAra={...ara,is_current_revision:false,revision_number:1,revision_id:'rev1'};
 const {tree,remountApi}=await mount(t,{items:[hd,turbo,oldAra],selected:'hd'});
 let root=tree.root;
 assert.match(textOf(byClass(root,'section-audio-selected')[0]),/当前正文（第 2 版）/);
 let toggle=toggleOf(root);
 await act(async()=>{toggle.props.onClick();});
 let body=byClass(root,'section-audio-others-body')[0];
 assert.match(textOf(body),/当前正文（第 2 版）/);
 assert.match(textOf(body),/旧版本音频（第 1 版正文）/);
 assert.match(textOf(body),/正文已修改，这段音频可能与当前内容不一致。/);
 assert.deepEqual(renditions(body).map(n=>n.props['data-rendition-id']),['turbo','ara']);
 await remountApi({value:valueOf([hd,turbo,oldAra],'ara')});
 root=tree.root;
 const selectedSection=byClass(root,'section-audio-selected')[0];
 assert.match(textOf(selectedSection),/旧版本音频（第 1 版正文）/);
 assert.match(textOf(selectedSection),/正文已修改，这段音频可能与当前内容不一致。/);
 assert.equal(renditions(selectedSection)[0].props['data-rendition-id'],'ara');
 toggle=toggleOf(root);
 assert.match(textOf(toggle),/^其他版本（2）$/);
 await act(async()=>{toggle.props.onClick();});
 body=byClass(root,'section-audio-others-body')[0];
 assert.match(textOf(body),/当前正文（第 2 版）/);
 assert.doesNotMatch(textOf(body),/旧版本音频/);
 assert.equal((textOf(body).match(/正文已修改，这段音频可能与当前内容不一致。/g)??[]).length,0);
});

test('collapsed anomaly count includes failed captions and audio diagnostics, then clears on recovery',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});
 const {tree,states}=await mount(t,{items:[hd,turbo,ara],selected:'hd',states:{turbo:failedSpeech,ara:doneWithWarning}});
 const root=tree.root;
 const toggle=toggleOf(root);
 assert.match(textOf(toggle),/其他版本（2）/);
 assert.match(textOf(toggle),/含 2 个异常/);
 assert.equal(toggle.props['aria-expanded'],false);
 assert.equal(warningOf(row(root,'hd')).length,0);
 assert.equal(buttonLabel(row(root,'turbo'),'逐词字幕已就绪'),undefined);
 assert.ok(buttonLabel(row(root,'ara'),'逐词字幕已就绪'));
 await act(async()=>{toggle.props.onClick();});
 const turboRow=row(root,'turbo'),araRow=row(root,'ara');
 // Caption failure and audio diagnostic coexist, both visible without hover.
 assert.equal(warningOf(turboRow).length,1);
 assert.equal(warningOf(turboRow)[0].props['aria-label'],'字幕和音频异常');
 const turboDetail=byClass(turboRow,'rendition-diagnostic')[0];
 assert.match(textOf(turboDetail),/跟读字幕生成失败，可以重试/);
 assert.match(textOf(turboDetail),/本机语音识别暂时无法连接。/);
 assert.match(textOf(turboDetail),/音频可能缺字（约 1\.8%）/);assert.match(textOf(turboDetail),/建议重新生成这段语音。/);
 assert.ok(buttonText(turboRow,'重试生成字幕'));
 assert.equal(buttonLabel(turboRow,'逐词字幕已就绪'),undefined);
 // Ready captions still keep the independent audio warning visible.
 assert.ok(buttonLabel(araRow,'逐词字幕已就绪'));
 assert.ok(buttonText(araRow,'重新生成跟读字幕'));
 assert.equal(warningOf(araRow).length,1);
 assert.equal(warningOf(araRow)[0].props['aria-label'],'音频异常');
 const araDetail=byClass(araRow,'rendition-diagnostic')[0];
 assert.match(textOf(araDetail),/音频可能缺字（约 1\.8%）/);assert.match(textOf(araDetail),/建议重新生成这段语音。/);
 assert.equal(tooltipOf(araRow).length,0);
 await act(async()=>{buttonLabel(araRow,'逐词字幕已就绪').props.onFocus();});
 assert.equal(textOf(tooltipOf(araRow)[0]),'逐词字幕已就绪。仍可重新生成这段音频的跟读字幕。');
 assert.doesNotMatch(textOf(tooltipOf(araRow)[0]),/缺字/);
 // Recovery removes both the per-version warnings and the collapsed anomaly count.
 states.turbo=ready;states.ara=ready;
 await act(async()=>t.mock.timers.tick(30000));
 const recovered=tree.root;
 const recoveredToggle=toggleOf(recovered);
 assert.match(textOf(recoveredToggle),/^其他版本（2）$/);
 assert.doesNotMatch(textOf(recoveredToggle),/异常/);
 assert.equal(recoveredToggle.props['aria-expanded'],true);
 assert.equal(warningOf(row(recovered,'turbo')).length,0);
 assert.equal(warningOf(row(recovered,'ara')).length,0);
 assert.equal(byClass(recovered,'rendition-diagnostic').length,0);
 assert.ok(buttonLabel(row(recovered,'turbo'),'逐词字幕已就绪'));
 assert.ok(buttonLabel(row(recovered,'ara'),'逐词字幕已就绪'));
});

test('an audio-incomplete rejection is the caption failure copy and is not duplicated',async t=>{
 const {tree}=await mount(t,{items:[hd,turbo],selected:'hd',states:{turbo:failedReject}});
 const turboRow=row(tree.root,'turbo');
 await act(async()=>{toggleOf(tree.root).props.onClick();});
 const detail=byClass(turboRow,'rendition-diagnostic')[0];
 assert.equal((textOf(detail).match(/音频缺字（约 13% 文本未被朗读）/g)??[]).length,1);
 assert.match(textOf(detail),/逐词字幕未生成/);
 assert.ok(buttonText(turboRow,'重试生成字幕'));
});

test('confirmed missing and repeated speech warn independently of ready captions and clear with the audio snapshot',async t=>{
 const checked=(item,state)=>({...item,media_check:{state}});
 const items=[hd,checked(turbo,'missing'),checked(ara,'repeat')];
 const {tree,update}=await mount(t,{items});
 const root=tree.root;
 assert.match(textOf(toggleOf(root)),/含 2 个异常/);
 await act(async()=>toggleOf(root).props.onClick());
 for(const [id,reason] of [['turbo','漏读'],['ara','复读']]){
  const card=row(root,id);
  assert.ok(buttonLabel(card,'逐词字幕已就绪'));
  assert.deepEqual(warningOf(card).map(n=>n.props['aria-label']),['音频异常']);
  assert.ok(textOf(byClass(card,'rendition-diagnostic')[0]).includes(reason));
  assert.ok(buttons(card).some(b=>textOf(b).includes('查看朗读检查记录')));
 }
 await update(valueOf([hd,checked(turbo,'passed'),checked(ara,'approved')]));
 assert.equal(warningOf(root).length,0);
 assert.equal(byClass(root,'rendition-diagnostic').length,0);
 assert.doesNotMatch(textOf(toggleOf(root)),/异常/);
});

test('progress and concurrent diagnostics have real description targets and count each version once',async t=>{
 const {tree}=await mount(t,{items:[hd,{...turbo,media_check:{state:'repeat'}},ara],states:{
  hd:{status:'queued',granularity:'chunk'},turbo:{status:'running',granularity:'chunk',audio_incomplete:audioWarning},ara:{status:'done',granularity:'chunk'}
 }});
 assert.match(textOf(toggleOf(tree.root)),/含 1 个异常/);
 for(const card of renditions(tree.root)){
  const descriptions=[...byClass(card,'rendition-diagnostic'),...byClass(card,'rendition-progress')].map(n=>n.props.id);
  assert.ok(descriptions.every(Boolean));
  assert.equal(new Set(descriptions).size,descriptions.length);
  const group=card.findByProps({role:'group'}),action=buttons(card).filter(b=>b.props.role==='menuitem')[1];
  for(const control of [group,action])assert.deepEqual(control.props['aria-describedby'].split(' '),descriptions);
 }
});

function alignmentRequests(t){
 const calls=[],events=[];
 const previous=globalThis.window;
 globalThis.window=new EventTarget();
 window.addEventListener('taleshelf:alignment-changed',e=>events.push(e.detail));
 t.after(()=>{if(previous===undefined)delete globalThis.window;else globalThis.window=previous;});
 const api={request:(path,{method='GET',pathParams:{id}={}})=>{
  if(path==='/jobs/quality-policy')return Promise.resolve({version:1,recipient:null});
  assert.equal(path,'/audio/{id}/alignment');
  const deferred=Promise.withResolvers();
  calls.push({id,method,...deferred});
  return deferred.promise;
 }};
 return {api,calls,events};
}
const forceButton=(root,id)=>buttons(row(root,id)).filter(b=>b.props.role==='menuitem')[1];

test('one owner keeps the force lock, reread and confirmed completion across pinning and clearing',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});
 const {api,calls,events}=alignmentRequests(t);
 const items=[hd,turbo];
 const {tree,update}=await mount(t,{items,props:{api}});
 const root=tree.root;
 await act(async()=>{for(const call of calls)call.resolve(ready);});
 await act(async()=>t.mock.timers.tick(30000));
 const stale=calls.findLast(c=>c.id==='hd');
 const force=forceButton(root,'hd').props.onClick;
 await act(async()=>{force();force();});
 const post=calls.at(-1);
 assert.equal(post.method,'POST');
 await update(valueOf(items,'turbo'));
 await update(valueOf(items,null));
 assert.equal(forceButton(root,'hd').props.disabled,true);
 assert.equal(forceButton(root,'turbo').props.disabled,false);
 await act(async()=>forceButton(root,'hd').props.onClick());
 assert.equal(calls.length,5);
 await act(async()=>post.resolve({status:'queued'}));
 await update(valueOf(items,'hd'));
 assert.equal(forceButton(root,'hd').props.disabled,true);
 assert.deepEqual(events,[]);
 await act(async()=>stale.resolve(ready));
 assert.equal(calls.length,6);
 assert.equal(calls[5].method,'GET');
 assert.equal(calls[5].id,'hd');
 assert.equal(forceButton(root,'hd').props.disabled,true);
 assert.equal(buttonLabel(row(root,'hd'),'逐词字幕已就绪'),undefined);
 await act(async()=>calls[5].resolve({status:'running',granularity:'chunk'}));
 assert.deepEqual(events,['hd']);
 await act(async()=>force());
 assert.equal(calls.length,6,'a detached card cannot submit over a running alignment');
 await update(valueOf(items,null));
 await act(async()=>t.mock.timers.tick(3000));
 assert.equal(calls.length,7);
 await act(async()=>calls[6].resolve(ready));
 await update(valueOf(items,'turbo'));
 await act(async()=>toggleOf(root).props.onClick());
 for(const id of ['hd','turbo'])await act(async()=>buttonLabel(row(root,id),'逐词字幕已就绪').props.onFocus());
 assert.match(textOf(row(root,'hd')),/跟读字幕已更新/);
 assert.doesNotMatch(textOf(row(root,'turbo')),/跟读字幕已更新/);
 assert.deepEqual(events,['hd']);
 assert.equal(calls.filter(c=>c.method==='POST').length,1);
});

test('lost POST across a switch waits for fresh state and never claims completion or retries',async t=>{
 const {api,calls,events}=alignmentRequests(t);
 const items=[hd,turbo];
 const {tree,update}=await mount(t,{items,props:{api}});
 await act(async()=>calls.forEach(c=>c.resolve(ready)));
 await act(async()=>forceButton(tree.root,'turbo').props.onClick());
 await update(valueOf(items,'turbo'));
 await act(async()=>calls[2].reject(Error('lost response')));
 await update(valueOf(items,null));
 assert.equal(forceButton(tree.root,'turbo').props.disabled,true);
 assert.deepEqual(calls.map(c=>c.method),['GET','GET','POST','GET']);
 assert.deepEqual(events,[]);
 await act(async()=>calls[3].resolve(ready));
 assert.deepEqual(events,['turbo']);
 assert.equal(forceButton(tree.root,'turbo').props.disabled,false);
 await act(async()=>buttonLabel(row(tree.root,'turbo'),'逐词字幕已就绪').props.onFocus());
 assert.doesNotMatch(textOf(row(tree.root,'turbo')),/跟读字幕已更新/);
 assert.equal(calls.length,4);
});

test('changing API isolates a delayed force even when rendition IDs are reused',async t=>{
 const {api,calls,events}=alignmentRequests(t);
 const {tree,remountApi}=await mount(t,{items:[hd],props:{api}});
 await act(async()=>calls[0].resolve(ready));
 const force=forceButton(tree.root,'hd').props.onClick;
 await act(async()=>force());
 await remountApi();
 await act(async()=>{calls[1].resolve({status:'queued'});force();});
 assert.equal(calls.length,2);
 assert.deepEqual(events,[]);
 assert.ok(buttonLabel(row(tree.root,'hd'),'逐词字幕已就绪'));
});

test('concurrent forces settle in reverse order without an old done poll unlocking either version',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});
 const {api,calls,events}=alignmentRequests(t);
 const items=[hd,turbo];
 const {tree,update}=await mount(t,{items,props:{api}});
 const root=tree.root;
 await act(async()=>calls.forEach(c=>c.resolve(ready)));
 await act(async()=>t.mock.timers.tick(30000));
 await act(async()=>forceButton(root,'hd').props.onClick());
 await update(valueOf(items,'turbo'));
 await act(async()=>forceButton(root,'turbo').props.onClick());
 await update(valueOf(items,null));
 await act(async()=>{calls[2].resolve(ready);calls[3].resolve(ready);});
 for(const id of ['hd','turbo']){
  assert.equal(forceButton(root,id).props.disabled,true);
  await act(async()=>forceButton(root,id).props.onClick());
 }
 assert.deepEqual(calls.filter(c=>c.method==='POST').map(c=>c.id),['hd','turbo']);
 await act(async()=>calls[5].resolve({status:'queued'}));
 assert.equal(calls[6].id,'turbo');
 await act(async()=>calls[6].resolve(ready));
 assert.deepEqual(events,['turbo']);
 assert.equal(forceButton(root,'hd').props.disabled,true);
 assert.equal(forceButton(root,'turbo').props.disabled,false);
 await act(async()=>calls[4].resolve({status:'queued'}));
 assert.equal(calls[7].id,'hd');
 await act(async()=>calls[7].resolve({status:'queued',granularity:'chunk'}));
 assert.deepEqual(events,['turbo','hd']);
 assert.equal(forceButton(root,'hd').props.disabled,true);
 assert.equal(forceButton(root,'turbo').props.disabled,false);
});

test('recording checks share one policy read and respect the ten-minute limit',async t=>{
 let reads=0;
 const api={async request(path){
  if(path==='/jobs/quality-policy'){reads++;return {version:1,recipient:'https://stt.example'};}
  assert.equal(path,'/audio/{id}/alignment');
  return ready;
 }};
 const {tree}=await mount(t,{items:[{...hd,duration_ms:600000},{...turbo,duration_ms:600001}],props:{api}});
 assert.equal(reads,1);
 for(const id of ['hd','turbo']){
  const card=row(tree.root,id);
  const actions=buttons(card).filter(b=>b.props.role==='menuitem').map(textOf);
  assert.equal(actions.includes('检查尖音和音色变化'),id==='hd');
  assert.ok(actions.includes(id==='hd'?'复查漏读和复读':'检查漏读和复读'));
 }
});

test('review candidates play in the current versions list before approval, without duplicate jobs',async t=>{
 const {fixture}=await import('./quality-fixture.mjs');
 const {api,jobs,calls,reports}=fixture();
 const job=jobs.find(j=>j.id==='review');
 const pending=valueOf([],null,{active_jobs:[job]});
 const {tree,update}=await mount(t,{items:[],props:{api,value:pending}});
 const root=tree.root;
 const list=byClass(root,'p0-versions')[0];
 const audio=list.findByType('audio');
 assert.equal(audio.props.src,'/api/v1/jobs/review/quality/'+reports.review.digest+'/preview');
 assert.equal(audio.props.controls,true);
 assert.equal(audio.props.preload,'none');
 assert.equal(audio.props['data-preview-audio'],true);
 assert.match(textOf(list),/待试听复核/);
 assert.doesNotMatch(textOf(root),/这一节还没有音频|尚无速度数据/);
 assert.equal(byClass(root,'p0-jobcard').length,0);
 await update({...pending,active_jobs:[{...job}]});
 assert.equal(root.findByType('audio'),audio);
 assert.equal(calls.filter(c=>c.path==='/jobs/{id}/quality').length,1);
 await act(async()=>audio.props.onError());
 assert.match(textOf(root),/重试试听/);
 await act(async()=>root.findAllByType('button').find(b=>textOf(b)==='重试试听').props.onClick());
 assert.equal(root.findAllByType('audio').length,1);
 assert.equal(calls.filter(c=>c.body).length,0);
 await update(valueOf([turbo],null));
 assert.equal(root.findAllByType('audio').length,0);
 assert.ok(row(root,'turbo'));
});

test('a review is visible beside a selected version, existing recording checks stay on their own row',async t=>{
 const {fixture}=await import('./quality-fixture.mjs');
 const {api,jobs}=fixture();
 const job=jobs.find(j=>j.id==='review');
 const {tree,update}=await mount(t,{items:[hd],props:{api,value:valueOf([hd],'hd',{active_jobs:[job]})}});
 assert.equal(byClass(tree.root,'section-reviews').length,1);
 assert.equal(toggleOf(tree.root),undefined);
 assert.equal(tree.root.findAllByType('audio').length,1);
 await update(valueOf([{...hd,check_job_id:job.id}],'hd',{active_jobs:[job]}));
 assert.equal(tree.root.findAllByType('audio').length,0);
 assert.ok(row(tree.root,'hd'));
 assert.equal(byClass(tree.root,'p0-jobcard').length,0);
 assert.match(textOf(row(tree.root,'hd')),/取消质检/);
 assert.match(textOf(row(tree.root,'hd')),/待试听复核/);
});

test('same-model rows keep audio length separate from their own local publication time',async t=>{
 const year=new Date().getFullYear();
 const recent=rendition('hd',{duration_ms:689088,created_at_ms:new Date(year,11,14,13,3,42).getTime()});
 const older=rendition('turbo',{duration_ms:653016,created_at_ms:new Date(year,11,14,12,44,34).getTime()});
 const {tree}=await mount(t,{items:[recent,older],selected:null});
 assert.match(textOf(row(tree.root,'hd')),/11分29秒.*12月14日 13:03:42 入库/);
 assert.match(textOf(row(tree.root,'turbo')),/10分53秒.*12月14日 12:44:34 入库/);
 assert.equal(renditionDuration(3605000),'1小时5秒');
 assert.equal(renditionDuration(500),'不足1秒');
});
