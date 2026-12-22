import {initialPreset} from '../src/features/tts/preset-selection.ts';
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {matchingDemo} from '../src/features/tts/demo-identity.ts';
import {createVoiceChoiceScope,findModelVoice} from '../src/features/tts/preset-voice-choice.ts';
import {validQuickDefault} from '../src/features/tts/audio-data.ts';
const model={model_id:'m',display_name:'Model',provider_health:'ok',default_preset_id:'p',default_voice_key:'v',default_options:{speed:.85},option_schema:{fields:[{key:'speed',type:'number',default:1,min:.5,max:2,step:.05}]}};
test('projected auditions reject an alternate voice legacy cache with different normalized settings',()=>{
 const clip={id:'legacy',model_id:'m',voice_key:'alternate',options:{speed:1},status:'ready'};
 assert.equal(matchingDemo(clip,'m','alternate',{speed:.85}),null);
 assert.equal(matchingDemo(clip,'m','v',{speed:1}),null);
 assert.equal(matchingDemo(clip,'another','alternate',{speed:1}),null);
 assert.equal(matchingDemo(clip,'m','alternate',{speed:1}),clip);
 for(const options of [undefined,null]){assert.equal(matchingDemo({...clip,options},'m','alternate',{speed:.85},true),null);assert.equal(matchingDemo({...clip,options},'m','alternate',{speed:.85})?.id,'legacy');}
});
test('generation preselection only uses public eligible preset IDs in default/site/online order',()=>{
 const first={id:'first',available:true,provider_health:'ok'},site={...first,id:'site',is_site_default:true},book={...first,id:'book'};
 assert.equal(initialPreset([first,site,book],{preset_id:'book'}),'book');
 assert.equal(initialPreset([first,site],{preset_id:'hidden-private'}),'site');
 assert.equal(initialPreset([first,site],{is_explicit:false,effective_preset_id:'site'}),'site');
 assert.equal(initialPreset([first,{...site,provider_health:'offline'}],null),'first');
 assert.equal(initialPreset([{...first,provider_health:'offline'}],null),'');
 assert.equal(initialPreset([{...site,available:false},first],{preset_id:'invalid'}),'first');
 assert.equal(initialPreset([],null),'');
});
test('private quick defaults require server-owned eligible metadata and healthy provider without global catalog access',async()=>{
 const api={request:()=>{throw Error('private fallback must not query a library voice scope');}};
 const d={is_explicit:true,preset_id:'private',model_id:'m',voice_key:'v',options:{speed:.75},preset:{id:'private',model_id:'m',model_display_name:'Private model',voice_key:'v',voice_display_name:'Voice',provider_health:'ok',available:true}};
 assert.equal((await validQuickDefault(api,d,[])).defaults.preset_id,'private');
 for(const patch of [{available:false},{provider_health:'offline'},{provider_health:'auth_failed'}])assert.equal(await validQuickDefault(api,{...d,preset:{...d.preset,...patch}},[]),null);
 assert.equal(await validQuickDefault(api,{...d,preset:null},[]),null);assert.equal(await validQuickDefault(api,{...d,is_explicit:false,preset_id:null,effective_preset_id:'site'},[model]),null);assert.equal(await validQuickDefault(api,{...d,is_explicit:undefined},[]),null);
});
test('scoped availability cannot publish across a newer voice, model, or cancellation',()=>{
 const guard=createVoiceChoiceScope(),first=guard.begin();guard.cancel();assert.equal(first.current(),false);assert.equal(first.signal.aborted,true);
 const second=guard.begin(),third=guard.begin();assert.equal(second.current(),false);assert.equal(third.current(),true);guard.cancel();assert.equal(third.current(),false);
});
test('exact model voice confirmation traverses substring search pages and propagates cancellation',async()=>{
 const calls=[],controller=new AbortController(),target={voice_key:'target',display_name:'Exact',language:null,description:null};
 const api={request:async(path,options)=>{calls.push({path,...options});return options.query.cursor?{items:[target],next_cursor:null}:{items:Array.from({length:50},(_,i)=>({...target,voice_key:'match-'+i})),next_cursor:'next'};}};
 assert.equal(await findModelVoice(api,'m','target',controller.signal),target);assert.equal(calls.length,2);assert.deepEqual(calls[1].query,{q:'target',cursor:'next'});assert.ok(calls.every(c=>c.pathParams.id==='m'&&c.signal===controller.signal));
 let release;const delayed={request:()=>new Promise(r=>release=r)},pending=findModelVoice(delayed,'m','target',controller.signal);controller.abort();release({items:[target],next_cursor:null});await assert.rejects(pending,{name:'AbortError'});
});

test('VoiceStudio switches use only the target schema and its configured overrides',async()=>{
 const {presetDefaults}=await import('../src/features/tts/presets.ts');
 const target={option_schema:{fields:[{key:'language',default:'zh'},{key:'speed',default:1},{key:'instructions',default:''}]},default_options:{language:'en',speed:1.2,num_step:8}};
 assert.deepEqual(presetDefaults('voicestudio',target),{language:'en',speed:1.2,instructions:''});
 assert.deepEqual(presetDefaults('voicestudio',model),{speed:.85});
 assert.deepEqual(presetDefaults('fake',model),{speed:1});
});

test('OmniVoice optional integers preserve zero, clear cleanly and isolate demo identities',async()=>{
 const {presetDefaults,presetParameters,demoOptions,schemaDefaults}=await import('../src/features/tts/presets.ts');
 const {demoIdentity}=await import('../src/features/tts/demo-identity.ts');
 const {optionSummary}=await import('../src/features/tts/types.ts');
 const schema={fields:[{key:'speed',label:'语速',type:'number',default:1},{key:'num_step',label:'推理步数',type:'integer',default:null,min:1,max:128},{key:'seed',label:'随机种子',type:'integer',default:null,min:0,max:2147483647}]};
 const omni={option_schema:schema,default_options:{}};
 assert.deepEqual(schemaDefaults(omni),{speed:1});
 assert.deepEqual(presetDefaults('voicestudio',omni),{speed:1});
 assert.deepEqual(demoOptions(schema,{seed:0}),{speed:1,seed:0});
 assert.deepEqual(presetParameters(schema,{num_step:'',seed:''}).options,{speed:1});
 assert.doesNotMatch(optionSummary(schema,{}),/null|随机种子|推理步数/);
 const ids=new Set();
 for(const draft of [{},{seed:0},{num_step:16},{seed:0,num_step:16},{seed:2147483647,num_step:128},{num_step:1}]){
  const {options,errors}=presetParameters(schema,Object.fromEntries(Object.entries(draft).map(([k,v])=>[k,String(v)])));
  assert.deepEqual(errors,{});
  assert.deepEqual(options,{speed:1,...draft});
  ids.add(demoIdentity('m','v',options));
 }
 assert.equal(ids.size,6);
 for(const [key,values] of [['seed',['-0',-0,'-1','2147483648']],['num_step',['0','129']],['seed',[' ','1.2','1.000000000000000001','1e2','0xff','NaN',true]]]){
  for(const v of values) assert.ok(presetParameters(schema,{[key]:v}).errors[key]);
 }
});

test('optional decimal fields retain fractional values',async()=>{
 const {presetParameters}=await import('../src/features/tts/presets.ts');
 const schema={fields:[{key:'speed',type:'number',default:null,min:.5,max:2}]};
 assert.deepEqual(presetParameters(schema,{speed:'0.85'}),{options:{speed:.85},errors:{}});
});
