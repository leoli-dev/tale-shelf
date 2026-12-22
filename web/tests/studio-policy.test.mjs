import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {create,act} from 'react-test-renderer';
import {compatibleVoice,obsoleteFields,presetDefaults} from '../src/features/tts/presets.ts';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
globalThis.document={addEventListener(){},removeEventListener(){},activeElement:null,body:null};
register('./tsx-hooks.mjs',import.meta.url);
const {PresetSheet}=await import('../src/pages/admin/PresetSheet.tsx');
const {DemoProvider}=await import('../src/features/tts/DemoProvider.tsx');
const {DemoButton}=await import('../src/features/tts/DemoButton.tsx');
const {OptionsForm}=await import('../src/features/tts/OptionsForm.tsx');
const options={
 language:{type:'enum',default:'zh',choices:['zh','en','ja','ko'].map(value=>({value,label:value}))},
 speed:{type:'number',default:1,min:.5,max:2,step:.05},instructions:{type:'string',default:''},
 seed:{type:'integer',default:null,min:0,max:2147483647},num_step:{type:'integer',default:null,min:1,max:128}
};
const models=[
 ['omnivoice','any','language speed seed num_step'],['cosyvoice','any','language speed instructions'],
 ['moss-tts-nano','reference','language'],['qwen3-tts','reference','language'],
 ['voxcpm2','any','language speed instructions'],['indextts2','reference','language speed instructions'],
 ['omnivoice-subprocess','any','language speed instructions'],['kittentts','fixed','language speed'],
 ['mlx-audio','any','language speed instructions'],['future-engine','any','language speed instructions']
].map(([id,voice,keys])=>{
 const fields=keys.split(' ').map(key=>({key,label:key,...options[key]}));
 if(id==='kittentts')fields[0]={...fields[0],default:'en',choices:[{value:'en',label:'en'}]};
 if(id==='indextts2')fields[0]={...fields[0],choices:fields[0].choices.slice(0,3)};
 return {id,model_key:id,display_name:id,present:true,option_schema:{fields},
  studio_policy:{notice:id+' notice',voice,language:id==='moss-tts-nano'?'metadata':'request',upstream_confirmed:false},
  default_options:{language:'zh',speed:1.1,seed:0,num_step:16,instructions:'style'}};
});

test('preset editor uses each target policy, including legacy defaults and cleared demo parameters',async t=>{
 const noop=()=>{},h=React.createElement;
 const api={request:async()=>({items:[],next_cursor:null,facets:{languages:[],unknown:0}})};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(PresetSheet,{api,provider:{id:'vs',kind:'voicestudio',enabled:true},models,voices:[],onClose:noop,onSaved:noop})));});
 t.after(async()=>act(()=>tree.unmount()));
 for(const m of models){
  await act(async()=>tree.root.findByProps({id:'preset-model'}).props.onChange({target:{value:m.id}}));
  const form=tree.root.findByType(OptionsForm).props;
  const demo=tree.root.findByType(DemoButton).props.previewBody;
  assert.equal(demo.model_key,m.id);
  assert.equal(form.schema,m.option_schema);
  assert.deepEqual(demo.options,form.value);
  assert.equal(demo.options.language,m.id==='kittentts'?'en':'zh');
  assert.equal('seed' in demo.options,m.id==='omnivoice');
  assert.equal('num_step' in demo.options,m.id==='omnivoice');
  assert.equal('studio_policy' in demo.options,false);
  assert.ok(tree.root.findAllByType('p').some(p=>p.children.includes(m.studio_policy.notice)));
  assert.equal(compatibleVoice(m,'named'),m.id!=='kittentts');
  assert.equal(compatibleVoice(m,'default'),!['qwen3-tts','indextts2','moss-tts-nano'].includes(m.id));
 }
});
test('obsolete settings require migration, valid overrides survive',()=>{
 const index=models.find(m=>m.id==='indextts2');
 const raw={language:'ko',speed:1.2,instructions:'style'};
 assert.deepEqual(obsoleteFields(index,raw),['language']);
 assert.deepEqual(presetDefaults('voicestudio',{...index,default_options:raw}),{...raw,language:'zh'});
 assert.deepEqual(obsoleteFields(models[2],raw),['speed','instructions']);
 assert.deepEqual(obsoleteFields(models[2],{speed:1,instructions:''}),[]);
 assert.ok(compatibleVoice({model_key:'kittentts'},'profile'));
});

test('legacy editor keeps unsupported fields until migration and submits the new shape',async t=>{
 const h=React.createElement,noop=()=>{},writes=[];
 const api={request:async(path,opts)=>{
  if(opts.method==='PATCH')writes.push(JSON.parse(opts.body));
  return {items:[],next_cursor:null,facets:{languages:[],unknown:0}};
 }};
 const preset={id:'legacy',version:3,name:'legacy',model_key:'moss-tts-nano',voice_key:'named',voice_display_name:'named',enabled:true,options:{language:'en',speed:.9,instructions:'style'}};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(PresetSheet,{api,provider:{id:'vs',kind:'voicestudio',enabled:true},models,voices:[],preset,onClose:noop,onSaved:noop})));});
 t.after(async()=>act(()=>tree.unmount()));
 const preview=()=>tree.root.findByType(DemoButton).props;
 assert.equal(preview().disabled,true);
 const remove=tree.root.findAllByType('button').find(b=>b.children.includes('移除失效设置'));
 await act(async()=>remove.props.onClick());
 assert.equal(writes.length,0);
 assert.equal(preview().disabled,false);
 assert.deepEqual(preview().previewBody.options,{language:'en'});
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));
 assert.deepEqual(writes[0].options,{language:'en'});
 assert.equal(writes[0].voice_key,'named');
});
