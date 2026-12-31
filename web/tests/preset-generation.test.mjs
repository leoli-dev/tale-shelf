import {test} from 'node:test';
import assert from 'node:assert/strict';
import {presetsView,presetConfiguration} from '../src/features/tts/preset-selection.ts';
import {defaultsView} from '../src/features/tts/audio-data.ts';
import {batchChunkCount,batchPreview,batchSubmitted} from '../src/features/tts/batch-data.ts';
const preset={id:'p',provider_id:'provider',model_id:'model',model_key:'key',voice_key:'voice',name:'合成预设',note:'',summary:'语速 1',voice_display_name:'声音',model_display_name:'模型',provider_label:'来源',provider_kind:'minimax',provider_health:'ok',enabled:true,is_site_default:true,book_only:false,available:true,version:1,sort_order:1,options:{speed:1,language:'zh'},capabilities:{max_input_chars:100,count_rule:'chars',timestamps:'none',languages:['zh']},demo:null};
test('generation catalog rejects malformed consumed fields and private/disabled rows',()=>{
 assert.deepEqual(presetsView({items:[preset]}),[preset]);
 for(const patch of [{capabilities:null},{capabilities:{...preset.capabilities,languages:null}},{provider_label:null},{provider_kind:'unexpected'},{provider_health:'unexpected'},{demo:{}},{options:{speed:NaN}},{book_only:true},{enabled:false},{version:0},{version:-1}])assert.throws(()=>presetsView({items:[{...preset,...patch}]}));
 const defaults={is_explicit:true,preset_id:'p',effective_preset_id:'p',model_id:'model',voice_key:'voice',options:preset.options,preset};
 assert.deepEqual(defaultsView(defaults),defaults);
 assert.throws(()=>defaultsView({...defaults,preset:{...preset,capabilities:null}}));
 assert.throws(()=>defaultsView({...defaults,preset_id:'another'}));
});
test('preview identity tracks effective settings rather than names or JSON key ordering',()=>{
 assert.equal(presetConfiguration(preset),presetConfiguration({...preset,name:'改名',options:{language:'zh',speed:1}}));
 for(const patch of [{options:{speed:.85}},{voice_key:'other'},{model_id:'other'}])assert.notEqual(presetConfiguration(preset),presetConfiguration({...preset,...patch}));
});
test('batch reads require actual finite counts and confirmed write identity',()=>{
 const preview={will_queue:2,skipped:1,already_queued:3,total_chars:980,eta_seconds:null};assert.deepEqual(batchPreview(preview),preview);
 for(const patch of [{will_queue:-1},{already_queued:1.1},{total_chars:'980'},{eta_seconds:NaN}])assert.throws(()=>batchPreview({...preview,...patch}));
 const submitted={batch_id:'batch',queued:2,skipped:1,already_queued:3};assert.deepEqual(batchSubmitted(submitted),submitted);
 assert.deepEqual(batchSubmitted({...submitted,queued:2163,chunks:2}),{...submitted,queued:2163,chunks:2});
 assert.equal(batchChunkCount(2000),1);assert.equal(batchChunkCount(2001),2);assert.equal(batchChunkCount(2163),2);assert.equal(batchChunkCount(4001),3);
 for(const patch of [{batch_id:''},{queued:undefined},{skipped:-1},{chunks:0},{chunks:-1},{chunks:1.5}])assert.throws(()=>batchSubmitted({...submitted,...patch}));
});
