import {test} from 'node:test';
import assert from 'node:assert/strict';
import {voiceBrowserQuery,voiceBrowserPage} from '../src/features/tts/voice-browser-data.ts';
test('voice browser cursor requests keep all filters and explicit unknown distinct from omitted language',()=>{
 assert.deepEqual(voiceBrowserQuery({q:'同名 Angry Man',language:'unknown',gender:'female'},'cursor'),{q:'同名 Angry Man',language:'unknown',gender:'female',cursor:'cursor'});
 assert.deepEqual(voiceBrowserQuery({q:'',language:'',gender:''}),{});
});
test('voice browser reads server facets for both administrator and reusable user scopes',()=>{
 const facets={languages:[{code:'es',count:60},{code:'pt',count:60}],unknown:1};
 const voice={voice_key:'Spanish_AngryMan',display_name:'Angry Man',description:'合成描述',language:'es',gender:'male',kind:'builtin'};
 const admin={...voice,id:'synthetic',provider_id:'synthetic-provider',model_key:'',present:true,language_override:null,gender_override:'male'};
 assert.deepEqual(voiceBrowserPage({items:[admin],next_cursor:'page-2',facets},true),{items:[admin],cursor:'page-2',facets});
 const user={...voice,demo:null};
 assert.deepEqual(voiceBrowserPage({items:[user],next_cursor:null,facets},false),{items:[user],cursor:null,facets});
 for(const invalid of [{...facets,unknown:-1},{...facets,languages:[{code:'es',count:1.2}]},{...facets,languages:[{code:'es',count:1},{code:'es',count:2}]},undefined])assert.throws(()=>voiceBrowserPage({items:[admin],next_cursor:null,facets:invalid},true));
});
