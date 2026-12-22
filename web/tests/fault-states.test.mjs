import {test} from 'node:test';
import assert from 'node:assert/strict';
import {providerWarnings} from '../src/features/tts/provider-warnings.ts';
import {refreshedRemoval,removalChanged} from '../src/features/library/removal.ts';
const providers=[{id:'a',label:'Grok',health:'auth_failed'},{id:'o',label:'家里 PC VoiceStudio',health:'offline'},{id:'h',label:'MiniMax',health:'ok'}];
test('simultaneous named warnings use only own eligible queued jobs and clear on recovery',()=>{
 const active=[{provider_id:'a',status:'queued'},{provider_id:'o',status:'paused'}];
 const warnings=providerWarnings(providers,{active,paused:false});
 assert.equal(warnings.length,2);assert.equal(warnings[0].text,'Grok 的 API key 无效，相关任务已暂停排队。请管理员到「语音来源」更新。');
 assert.equal(warnings[1].text,'家里 PC VoiceStudio 离线。请管理员检查连接并确认来源已启用。');
 for(const status of ['running','paused','completed','failed'])assert.ok(!providerWarnings(providers,{active:[{provider_id:'a',status}],paused:false})[0].text.includes('相关任务'));
 assert.ok(!providerWarnings(providers,{active,paused:true})[0].text.includes('相关任务'));
 assert.ok(!providerWarnings(providers,{active:[],paused:false})[0].text.includes('相关任务'));
 assert.doesNotMatch(providerWarnings(providers,{active:[{provider_id:'o',status:'queued'},{provider_id:'o',status:'paused'}],paused:false})[1].text,/自动继续/);
 assert.match(providerWarnings(providers,{active:[{provider_id:'a',status:'queued'},{provider_id:'a',status:'running'}],paused:false})[0].text,/排队中的任务已暂停排队/);
 assert.deepEqual(providerWarnings(providers.map(p=>({...p,health:'ok'}))),[]);
 assert.doesNotMatch(providerWarnings(providers,{active:[{provider_id:'o',status:'retry_wait'}],paused:false})[1].text,/自动继续/);
 assert.equal(providerWarnings(providers)[1].text,'家里 PC VoiceStudio 离线。电脑开机、服务启动后可以选择。');
});
const section={id:'s',title:'节',version:1,audio:{rendition_count:1}};
const chapter={id:'c',title:'章',version:1,sections:[section]};
test('chapter and section require reconfirmation for added or removed all-revision audio without a version change',()=>{
 for(const kind of ['chapter','section'])for(const count of [0,2]){
  const before={kind,chapter,section};const next=refreshedRemoval(before,{chapters:[{...chapter,sections:[{...section,audio:{rendition_count:count}}]}]});
  assert.equal(removalChanged(before,next),true);assert.equal(kind==='section'?next.section.audio.rendition_count:next.chapter.sections[0].audio.rendition_count,count);
 }
});
test('prior title/version/structure protections remain and moved targets are never deleted',()=>{
 for(const kind of ['chapter','section']){
  const before={kind,chapter,section};assert.equal(removalChanged(before,refreshedRemoval(before,{chapters:[chapter]})),false);
  assert.equal(refreshedRemoval(before,{chapters:[]}),null);
  for(const change of [{version:2},{title:'新名称'}])assert.equal(removalChanged(before,refreshedRemoval(before,{chapters:[{...chapter,...change}]})),true);
 }
 assert.equal(refreshedRemoval({kind:'section',chapter,section},{chapters:[{...chapter,sections:[]}]}),null);
});
