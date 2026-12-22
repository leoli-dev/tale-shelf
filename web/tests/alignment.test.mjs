import {test} from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import {register} from 'node:module';
import {create,act} from 'react-test-renderer';
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
register('./tsx-hooks.mjs',import.meta.url);
const {useAlignment,alignmentState,alignmentCopy}=await import('../src/features/tts/useAlignment.ts');
test('alignment reads and delayed force responses are rendition and client scoped',async()=>{
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};
 let latest;function Harness({id,client=api}){latest=useAlignment(client,id);return null;}
 let tree;await act(async()=>{tree=create(React.createElement(Harness,{id:'a'}));});
 await act(async()=>calls[0].resolve({status:'done',granularity:'word'}));
 await act(async()=>{latest.submit();latest.submit();});
 assert.equal(calls.filter(c=>c.options.method==='POST').length,1);assert.equal(latest.pending,true);
 await act(async()=>tree.update(React.createElement(Harness,{id:'b'})));
 await act(async()=>calls[2].resolve({status:'failed',granularity:'chunk'}));
 await act(async()=>latest.submit());assert.equal(latest.pending,true);
 await act(async()=>calls[1].resolve({status:'queued'}));
 assert.equal(latest.pending,true,'old POST cannot unlock newer rendition write');
 await act(async()=>calls[3].resolve({status:'queued'}));
 await act(async()=>calls[4].resolve({status:'running',granularity:'chunk'}));
 assert.equal(latest.value.status,'running');assert.equal(latest.pending,false);
 await act(async()=>tree.unmount());
});
test('an unconfirmed POST is followed by a read, never an automatic second force',async()=>{
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};
 let latest;function Harness(){latest=useAlignment(api,'synthetic');return null;}
 let tree;await act(async()=>{tree=create(React.createElement(Harness));});
 await act(async()=>calls[0].resolve({status:'failed',granularity:'chunk'}));
 await act(async()=>latest.submit());await act(async()=>calls[1].reject(Error('lost response')));
 assert.equal(calls[2].options.method,undefined);assert.equal(calls.length,3);
 await act(async()=>calls[2].resolve({status:'queued',granularity:'chunk'}));
 assert.equal(latest.value.status,'queued');assert.equal(latest.error,false);await act(async()=>tree.unmount());
});
test('alignment state rejects malformed success data and uses generic failure wording',()=>{
 for(const v of [null,{}, {status:'done',granularity:'sentence'},{status:'secret',granularity:'word'}])assert.throws(()=>alignmentState(v));
 assert.match(alignmentCopy('failed',false,false).copy,/可以重试/);
 assert.doesNotMatch(alignmentCopy('failed',false,false).copy,/连接/);
});

test('administrator keeps current site counts separate from accepted work and clears the local count on remount',async()=>{
 const {AlignmentMaintenance}=await import('../src/pages/admin/AlignmentMaintenance.tsx');
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};
 let tree;await act(async()=>{tree=create(React.createElement(AlignmentMaintenance,{stt,api}));});
 const stats={total:42,eligible:12,...batchStats(12),queued:2,running:0,word_complete:28,failed:0};
 await act(async()=>calls[0].resolve(snapshot(stats)));
 const button=()=>tree.root.findAllByType('button')[0];
 await click(tree,'批量补算');await click(tree,'确认批量补算');assert.equal(button().props.disabled,true);assert.equal(calls[1].options.method,'POST');
 const queued={...stats,eligible:0,...batchStats(0),queued:14};await act(async()=>calls[1].resolve({accepted:12,stats:queued}));
 await act(async()=>calls[2].resolve(queued));
 assert.match(JSON.stringify(tree.toJSON()),/本次新增排队 12/);assert.match(JSON.stringify(tree.toJSON()),/14/);
 await act(async()=>tree.unmount());
 await act(async()=>{tree=create(React.createElement(AlignmentMaintenance,{stt,api}));});
 await act(async()=>calls[3].resolve(snapshot({...queued,queued:4,word_complete:38})));
 assert.doesNotMatch(JSON.stringify(tree.toJSON()),/本次新增排队 12/);assert.match(JSON.stringify(tree.toJSON()),/38/);
 await act(async()=>tree.unmount());
});

test('definite HTTP rejection survives authoritative reread and a 404 retires the asset',async()=>{
 const {ApiError}=await import('../src/api/client.ts');
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};
 let latest;function Harness(){latest=useAlignment(api,'synthetic');return null;}
 let tree;await act(async()=>{tree=create(React.createElement(Harness));});
 await act(async()=>calls[0].resolve({status:'done',granularity:'word'}));
 await act(async()=>latest.submit());await act(async()=>calls[1].reject(new ApiError('http','synthetic',422)));
 await act(async()=>calls[2].resolve({status:'done',granularity:'word'}));
 assert.equal(latest.error,false);assert.equal(latest.submissionFailed,true);assert.match(alignmentCopy(latest.value.status,false,false,latest.submissionFailed).copy,/提交失败/);
 assert.equal(calls.filter(c=>c.options.method==='POST').length,1);
 await act(async()=>latest.submit());await act(async()=>calls[3].reject(new ApiError('http','synthetic',404)));
 assert.equal(latest.missing,true);assert.equal(latest.value,null);assert.equal(calls.length,4);
 assert.equal(alignmentCopy(undefined,false,false,false,true).copy,'这段音频已被删除，请刷新本节音频。');
 await act(async()=>{latest.submit();latest.read();});assert.equal(calls.length,4);await act(async()=>tree.unmount());
});
test('administrator ready uses primary action and counts; rejected POST is not processing failure',async()=>{
 const {ApiError}=await import('../src/api/client.ts');const {AlignmentMaintenance}=await import('../src/pages/admin/AlignmentMaintenance.tsx');
 const calls=[];const api={request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))};
 let tree;await act(async()=>{tree=create(React.createElement(AlignmentMaintenance,{stt,api}));});
 const stats={total:42,eligible:12,...batchStats(12),queued:2,running:0,word_complete:28,failed:0};await act(async()=>calls[0].resolve(snapshot(stats)));
 const button=()=>tree.root.findAllByType('button')[0];assert.match(button().props.className,/ts-primary/);assert.equal(tree.root.findAll(n=>n.props.role==='status').length,0);
 await click(tree,'批量补算');await click(tree,'确认批量补算');await act(async()=>calls[1].reject(new ApiError('http','synthetic',422)));await act(async()=>calls[2].resolve(stats));
 assert.match(JSON.stringify(tree.toJSON()),/提交失败/);assert.doesNotMatch(JSON.stringify(tree.toJSON()),/生成失败|已加入补算队列/);assert.equal(calls.length,3);await act(async()=>tree.unmount());
});
test('administrator reports failed versions even while other versions are queued',async()=>{
 const {AlignmentMaintenance}=await import('../src/pages/admin/AlignmentMaintenance.tsx');
 const api={request:async()=>snapshot({total:42,eligible:2,...batchStats(2),queued:2,running:0,word_complete:38,failed:2})};
 let tree;await act(async()=>{tree=create(React.createElement(AlignmentMaintenance,{stt,api}));});
 const status=tree.root.find(n=>n.type==='div'&&n.props.role==='status');
 assert.match(status.findByType('b').children.join(''),/跟读字幕生成失败，可以重试/);
 const button=primary(tree);assert.equal(button.props.children,'批量补算');assert.equal(button.props.disabled,false);
 await act(async()=>tree.unmount());
});

const failures='/admin/alignment/failures';
const primary=tree=>tree.root.findAllByType('button').find(b=>b.props.className.includes('ts-primary'));
const failure={generation:1,previous:null,media:'unchecked',owner_id:'owner1',username:'reader',display_name:'合成书主',book_id:'book1',book_title:'合成书',trashed:true,chapter_id:'chapter1',chapter_title:'重名章',section_id:'section1',section_title:'重名节',revision_number:1,is_current_revision:false,rendition_id:'01234567-secret-tail',created_at_ms:123,model_display_name:'合成模型',voice_display_name:'参考声音',duration_ms:1200,selected:true,effective:true,updated_at_ms:456,attempts:2,category:'speech_unreachable',stt_version:null,audio_incomplete:null};
const stt={version:3,enabled:true,endpoint_url:"https://stt.invalid",health_status:"ok",last_test_at_ms:null,last_test_result:null};
const batchStats=n=>({current_stt_version:3,batch_eligible:n,skipped_content:0,skipped_media:0,skipped_incomplete:0,skipped_repair:0,preview_token:'f'.repeat(64)});
const snapshot=(stats,overrides={})=>({stats,last_test_at_ms:null,last_test_result:null,filtered_total:stats.failed,next_cursor:null,current_stt_version:3,last_successful_test_at_ms:null,items:Array.from({length:stats.failed},(_,i)=>({...failure,rendition_id:failure.rendition_id+i})),...overrides});
const readyStats={total:42,eligible:12,...batchStats(12),queued:2,running:0,word_complete:28,failed:0};
const activeStats={...readyStats,eligible:0,...batchStats(0),queued:14};
const statusTitle=tree=>tree.root.find(n=>n.type==='div'&&n.props.role==='status').findByType('b').children.join('');
async function adminHarness(t,api){
 const {AlignmentMaintenance}=await import('../src/pages/admin/AlignmentMaintenance.tsx');
 let tree;await act(async()=>{tree=create(React.createElement(AlignmentMaintenance,{stt,api}));});
 t.after(async()=>{await act(async()=>tree.unmount());});return tree;
}
async function ownerHarness(t,api){
 let latest;function Harness(){latest=useAlignment(api,'synthetic');return null;}
 let tree;await act(async()=>{tree=create(React.createElement(Harness));});
 t.after(async()=>{await act(async()=>tree.unmount());});return ()=>latest;
}
test('HTTP 503 after acceptance yields authoritative owner and admin activity, not a dead retry',async t=>{
 const {ApiError}=await import('../src/api/client.ts');
 for(const status of ['queued','running']){
  let forced=false;const latest=await ownerHarness(t,{request:async(p,o)=>{if(o.method==='POST'){forced=true;throw new ApiError('http','synthetic',503);}return {status:forced?status:'done',granularity:forced?'chunk':'word'};}});
  await act(async()=>latest().submit());assert.equal(latest().value.status,status);assert.equal(latest().submissionFailed,false);assert.doesNotMatch(alignmentCopy(status,false,false,latest().submissionFailed).copy,/提交失败/);
 }
 let forced=false;const tree=await adminHarness(t,{request:async(p,o)=>{if(o.method==='POST'){forced=true;throw new ApiError('http','synthetic',503);}return p===failures?snapshot(readyStats):forced?activeStats:readyStats;}});
 await click(tree,'批量补算');await click(tree,'确认批量补算');
 assert.equal(statusTitle(tree),'全站字幕状态');assert.doesNotMatch(JSON.stringify(tree.toJSON()),/提交失败|本次新增排队/);assert.equal(tree.root.findByType('button').props.disabled,true);
});
test('confirmed admin receipt remains visible beside later current failure, without double-counting eligible failures',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});let stats=readyStats;
 const tree=await adminHarness(t,{request:async(p,o)=>{if(o.method==='POST'){stats=activeStats;return {accepted:12,stats};}return p===failures?snapshot(stats):stats;}});
 await click(tree,'批量补算');await click(tree,'确认批量补算');assert.equal(statusTitle(tree),'已加入补算队列');
 stats={total:42,eligible:2,...batchStats(2),queued:12,running:0,word_complete:28,failed:2};
 await act(async()=>t.mock.timers.tick(3000));
 assert.equal(statusTitle(tree),'跟读字幕生成失败，可以重试');assert.match(JSON.stringify(tree.toJSON()),/本次新增排队 12/);
 assert.doesNotMatch(JSON.stringify(tree.toJSON()),/2 个待补算/);assert.match(JSON.stringify(tree.toJSON()),/2 个生成失败/);assert.equal(primary(tree).props.children,'批量补算');
});
test('confirmed positive admin receipt is announced even when the POST snapshot is already inactive',async t=>{
 const done={...readyStats,word_complete:42,eligible:0,...batchStats(0),queued:0};let stats=readyStats;
 const tree=await adminHarness(t,{request:async(p,o)=>{if(o.method==='POST'){stats=done;return {accepted:12,stats};}return p===failures?snapshot(stats):stats;}});
 await click(tree,'批量补算');await click(tree,'确认批量补算');
 assert.equal(statusTitle(tree),'全部现有版本已就绪');const status=tree.root.find(n=>n.type==='div'&&n.props.role==='status');
 assert.equal(status.props['aria-busy'],false);assert.match(JSON.stringify(tree.toJSON()),/本次新增排队 12/);assert.equal(tree.root.findByType('button').props.disabled,true);
});
for(const kind of ['owner','admin'])test(`${kind} slow reads settle across the poll interval without overlapping or starvation`,async t=>{
 t.mock.timers.enable({apis:['setTimeout']});const calls=[];const api={request:(p,o)=>new Promise(resolve=>calls.push({p,o,resolve}))};
 const latest=kind==='owner'?await ownerHarness(t,api):null,tree=kind==='admin'?await adminHarness(t,api):null;
 await act(async()=>{if(latest){latest().read();latest().read();}t.mock.timers.tick(9000);});assert.equal(calls.length,1);
 await act(async()=>calls[0].resolve(kind==='owner'?{status:'done',granularity:'word'}:snapshot(readyStats)));
 if(latest)assert.equal(latest().value.status,'done');else assert.equal(tree.root.findByType('button').props.disabled,false);
 await act(async()=>t.mock.timers.tick(kind==='owner'?30000:3000));assert.equal(calls.length,2);
 await act(async()=>t.mock.timers.tick(9000));assert.equal(calls.length,2);
 await act(async()=>calls[1].resolve(kind==='owner'?{status:'running',granularity:'chunk'}:activeStats));
 if(latest)assert.equal(latest().value.status,'running');else assert.equal(statusTitle(tree),'全站字幕状态');
});
test('owner write invalidates an in-flight read and immediately rereads after it settles',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});const calls=[];const latest=await ownerHarness(t,{request:(p,o)=>new Promise(resolve=>calls.push({o,resolve}))});
 await act(async()=>calls[0].resolve({status:'done',granularity:'word'}));
 await act(async()=>t.mock.timers.tick(30000));await act(async()=>latest().submit());assert.equal(calls[2].o.method,'POST');
 await act(async()=>calls[2].resolve({status:'queued'}));assert.equal(calls.length,3);assert.equal(latest().submitting,false);assert.equal(latest().pending,true);assert.match(alignmentCopy(latest().value.status,latest().submitting,false).copy,/已排队/);await act(async()=>latest().submit());assert.equal(calls.length,3);
 await act(async()=>calls[1].resolve({status:'failed',granularity:'chunk'}));assert.equal(calls.length,4);assert.equal(calls[3].o.method,undefined);
 await act(async()=>calls[3].resolve({status:'running',granularity:'chunk'}));assert.equal(latest().value.status,'running');assert.equal(latest().pending,false);
});
test('owner completion copy describes only a force observed in this mounted scope',async t=>{
 let status='done';const latest=await ownerHarness(t,{request:async(p,o)=>o.method==='POST'?{status:'queued'}:{status,granularity:status==='done'?'word':'chunk'}});
 assert.equal(latest().completed,false);assert.match(alignmentCopy('done',false,false,false,false,latest().completed).copy,/仍可重新生成/);
 status='queued';await act(async()=>latest().submit());assert.equal(latest().completed,false);
 status='done';await act(async()=>latest().read());assert.equal(latest().completed,true);assert.match(alignmentCopy('done',false,false,false,false,latest().completed).copy,/跟读字幕已更新/);
});
test('admin write fences a slow read and requests a fresh snapshot immediately after settlement',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});const calls=[];const tree=await adminHarness(t,{request:(p,o)=>new Promise(resolve=>calls.push({o,resolve}))});
 await act(async()=>calls[0].resolve(snapshot(readyStats)));await act(async()=>t.mock.timers.tick(3000));
 await click(tree,'批量补算');await click(tree,'确认批量补算');assert.equal(calls[2].o.method,'POST');
 await act(async()=>calls[2].resolve({accepted:12,stats:activeStats}));assert.equal(calls.length,3);assert.match(JSON.stringify(tree.toJSON()),/本次新增排队 12/);assert.equal(statusTitle(tree),'已加入补算队列');assert.equal(tree.root.findByType('button').props.disabled,true);assert.equal(tree.root.find(n=>n.type==='div'&&n.props.role==='status').props['aria-busy'],false);
 await act(async()=>calls[1].resolve(readyStats));assert.equal(calls.length,4);assert.equal(calls[3].o.method,undefined);
 await act(async()=>calls[3].resolve(activeStats));assert.equal(statusTitle(tree),'已加入补算队列');assert.equal(tree.root.findByType('button').props.disabled,true);
});
test('only definite non-timeout client rejections are labeled rejected',async()=>{
 const {ApiError}=await import('../src/api/client.ts'),{definitelyRejected}=await import('../src/features/tts/useAlignment.ts');
 for(const status of [400,403,422,429])assert.equal(definitelyRejected(new ApiError('http','synthetic',status)),true);
 for(const status of [408,500,503])assert.equal(definitelyRejected(new ApiError('http','synthetic',status)),false);
 assert.equal(definitelyRejected(new ApiError('network','synthetic')),false);assert.equal(definitelyRejected(new ApiError('missing-csrf','synthetic')),true);
});
for(const terminal of ['done','failed'])test(`ambiguous accepted owner POST with terminal ${terminal} settles the attempt without an inferred retry/completion`,async t=>{
 const {ApiError}=await import('../src/api/client.ts');let status='done',admitted=false;
 const latest=await ownerHarness(t,{request:async(p,o)=>{if(o.method==='POST'){admitted=true;status=terminal;throw new ApiError('http','synthetic ambiguous response',503);}return {status,granularity:status==='done'?'word':'chunk'};}});
 await act(async()=>latest().submit());assert.equal(admitted,true);assert.equal(latest().value.status,terminal);assert.equal(latest().submissionFailed,false);assert.equal(latest().completed,false);
 const copy=alignmentCopy(terminal,latest().submitting,latest().error,latest().submissionFailed,false,latest().completed).copy;
 assert.doesNotMatch(copy,/提交失败|已更新/);assert.match(copy,terminal==='done'?/仍可重新生成/:/生成失败，可以重试/);
 // A different tab's much later queued -> done is not this attempt's update.
 status='queued';await act(async()=>latest().read());status='done';await act(async()=>latest().read());assert.equal(latest().completed,false);
});
test('unconfirmed admin request remains actionable through unrelated queue transitions with eligible work',async t=>{
 t.mock.timers.enable({apis:['setTimeout']});const {ApiError}=await import('../src/api/client.ts');let stats=readyStats;
 const tree=await adminHarness(t,{request:async(p,o)=>{if(o.method==='POST'){stats={...readyStats,queued:1,running:1};throw new ApiError('http','synthetic rejection before admission',503);}return p===failures?snapshot(stats):stats;}});
 await click(tree,'批量补算');await click(tree,'确认批量补算');
 assert.equal(statusTitle(tree),'补算结果尚未确认');assert.equal(primary(tree).props.children,'批量补算');assert.equal(tree.root.findByType('button').props.disabled,false);assert.doesNotMatch(JSON.stringify(tree.toJSON()),/提交失败|本次新增排队/);
 stats={...readyStats,queued:0,running:2};await act(async()=>t.mock.timers.tick(3000));assert.equal(statusTitle(tree),'补算结果尚未确认');
 stats=activeStats;await act(async()=>t.mock.timers.tick(3000));assert.equal(statusTitle(tree),'全站字幕状态');assert.doesNotMatch(JSON.stringify(tree.toJSON()),/本次新增排队/);
});
test('confirmed owner admission is announced immediately with a held reconciliation GET and still fences writes',async t=>{
 const calls=[];const latest=await ownerHarness(t,{request:(p,o)=>new Promise(resolve=>calls.push({o,resolve}))});
 await act(async()=>calls[0].resolve({status:'done',granularity:'word'}));await act(async()=>latest().submit());await act(async()=>calls[1].resolve({status:'queued'}));
 assert.equal(calls.length,3);assert.equal(latest().pending,true);assert.equal(latest().submitting,false);assert.match(alignmentCopy(latest().value.status,latest().submitting,false).copy,/已排队/);
 await act(async()=>latest().submit());assert.equal(calls.length,3);await act(async()=>calls[2].resolve({status:'done',granularity:'word'}));assert.equal(latest().pending,false);assert.equal(latest().completed,true);
});
test('TTS-14b audio incomplete diagnostics drive fixed copy and never break the panel',()=>{
 const reject={level:'reject',unspoken_ratio:0.1291,worst_chunk_ratio:0.327,unspoken_units:4005,units:31032};
 const warning={level:'warning',unspoken_ratio:0.0183,worst_chunk_ratio:0.12,unspoken_units:176,units:9622};
 const failed=alignmentState({status:'failed',granularity:'chunk',failure_reason:'audio_incomplete',audio_incomplete:reject});
 assert.deepEqual(failed.audio_incomplete,reject);
 assert.match(alignmentCopy('failed',false,false,false,false,false,reject).copy,/音频缺字（约 13% 文本未被朗读），逐词字幕未生成；建议重新生成这段语音/);
 assert.match(alignmentCopy('done',false,false,false,false,true,warning).copy,/音频可能缺字（约 1.8%）；建议重新生成这段语音/);
 assert.match(alignmentCopy('done',false,false,false,false,false,warning).copy,/逐词字幕已就绪/);
 const bad=alignmentState({status:'done',granularity:'word',audio_incomplete:{level:'nope'}});
 assert.equal(bad.audio_incomplete,undefined);
 assert.match(alignmentCopy('failed',false,false).copy,/可以重试/);
 // a stale warning diagnostic must not hide another real
 // failure reason; only an audio_incomplete rejection replaces the copy.
 assert.match(alignmentCopy('failed',false,false,false,false,false,warning).copy,/跟读字幕生成失败，可以重试/);
 assert.doesNotMatch(alignmentCopy('failed',false,false,false,false,false,warning).copy,/缺字/);
 assert.match(alignmentCopy('failed',false,false,false,false,false,warning,'speech_unreachable').copy,/跟读字幕生成失败，可以重试/);
 assert.match(alignmentCopy('failed',false,false,false,false,false,reject,'audio_incomplete').copy,/音频缺字（约 13% 文本未被朗读）/);
});

const failing={total:12,eligible:1,...batchStats(1),failed:1,word_complete:11,queued:0,running:0};
const screen=tree=>JSON.stringify(tree.toJSON());
const buttonFor=(tree,label)=>tree.root.findAllByType('button').find(n=>n.children.join('').includes(label));
const click=async(tree,label)=>act(async()=>buttonFor(tree,label).props.onClick());
async function failureHarness(t,extra={}){
 t.mock.timers.enable({apis:['setTimeout']});
 const {AlignmentMaintenance}=await import('../src/pages/admin/AlignmentMaintenance.tsx');
 const calls=[];
 const client=()=>({request:(path,options)=>new Promise((resolve,reject)=>calls.push({path,options,resolve,reject}))});
 const render=()=>React.createElement(AlignmentMaintenance,{stt,api:client(),...extra});
 let tree;await act(async()=>{tree=create(render());});
 t.after(async()=>{await act(async()=>tree.unmount());});
 const tick=async(ms=3000)=>act(async()=>t.mock.timers.tick(ms));
 const resolve=async(i,v)=>act(async()=>calls[i].resolve(v));
 const reject=async(i,e)=>act(async()=>calls[i].reject(e));
 const filter=async user=>{
  await act(async()=>tree.root.findAllByType('input')[0].props.onChange({target:{value:user}}));
  await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault(){}}));
 };
 return {tree,calls,resolve,reject,tick,filter,replace:async()=>act(async()=>tree.update(render()))};
}

test('failure pages poll only the active cursor, reset filters and retire late data and errors',async t=>{
 const {ApiError}=await import('../src/api/client.ts');
 const {tree,calls,resolve,reject,tick,filter,replace}=await failureHarness(t);
 assert.equal(calls[0].path,failures);
 const first=snapshot({...failing,failed:2,eligible:2,...batchStats(2),total:13},{items:[failure],next_cursor:'next'});
 await resolve(0,first);
 for(const text of ['合成书主','历史','回收站','01234567','实际播放版本','音频完整性未核实','识别服务不可达或超时','当前配置最近成功测试','未知'])assert.ok(screen(tree).includes(text));
 assert.doesNotMatch(screen(tree),/secret-tail/);
 await click(tree,'下一页');assert.equal(calls[1].options.query.cursor,'next');
 await resolve(1,snapshot(failing));await tick(2999);assert.equal(calls.length,2);
 await tick(1);await tick(9000);assert.equal(calls.length,3);assert.equal(calls[2].options.query.cursor,'next');
 await filter(' first ');assert.deepEqual(calls[3].options.query,{user:'first'});
 await filter('second');await resolve(4,snapshot(failing,{items:[],filtered_total:0}));
 await reject(3,new ApiError('http','stale',403));await resolve(2,first);
 assert.doesNotMatch(screen(tree),/合成书主|没有操作权限/);assert.match(screen(tree),/没有符合条件/);
 await tick();assert.equal(calls.length,6);assert.deepEqual(calls[5].options.query,{user:'second'});
 await click(tree,'收起');assert.equal(calls[6].path,'/admin/alignment/backfill');assert.equal(calls[6].options.query,undefined);
 await resolve(6,failing);await resolve(5,first);assert.doesNotMatch(screen(tree),/合成书主/);
 await tick();assert.equal(calls.length,8);assert.equal(calls[7].path,'/admin/alignment/backfill');
 await click(tree,'展开');await reject(7,Error('old'));assert.equal(calls[8].path,failures);
 await replace();assert.deepEqual(calls[9].options.query,{});await resolve(8,first);
 await resolve(9,snapshot(readyStats));await tick();assert.equal(calls.length,11);
 assert.doesNotMatch(screen(tree),/合成书主|second|没有读取/);
});

for(const status of [401,403])test('permission loss clears all detail data and timers '+status,async t=>{
 const {ApiError}=await import('../src/api/client.ts');
 const {tree,calls,resolve,reject,tick,filter}=await failureHarness(t);
 await resolve(0,snapshot(failing));await filter('private-filter');await resolve(1,snapshot(failing));
 await tick();await reject(2,new ApiError('http','denied',status));await tick(9000);
 assert.equal(calls.length,3);assert.match(screen(tree),/没有操作权限/);assert.doesNotMatch(screen(tree),/合成书主|private-filter|全站当前/);
});

test('malformed detail and failed read stay refreshable with STT disabled, unknown categories never become copy',async t=>{
 const {tree,resolve,reject,tick}=await failureHarness(t,{stt:{enabled:false}});
 await reject(0,Error('secret'));assert.equal(primary(tree).props.disabled,false);
 await click(tree,'重新读取');await resolve(1,snapshot(failing,{items:[]}));
 assert.match(screen(tree),/没有读取/);assert.doesNotMatch(screen(tree),/全站当前|0 个生成失败|secret/);
 await tick();
 const item={...failure,book_title:'<script>'.repeat(20),category:'__proto__',audio_incomplete:{level:'reject',unspoken_ratio:0.2,worst_chunk_ratio:0.4,unspoken_units:2,units:10,unspoken_percent_tenths:200,worst_chunk_percent_tenths:400}};
 await resolve(2,snapshot(failing,{items:[item]}));assert.match(screen(tree),/原因未知/);assert.equal(tree.root.findAllByType('script').length,0);
 assert.doesNotMatch(screen(tree),/__proto__|识别未覆盖/);assert.equal(primary(tree).props.disabled,true);
 await tick();await resolve(3,snapshot(failing,{items:[{...item,category:'audio_incomplete',audio_incomplete:{...item.audio_incomplete,units:0}}]}));
 assert.doesNotMatch(screen(tree),/识别未覆盖/);
 await tick();await resolve(4,snapshot(failing,{items:[{...item,category:'audio_incomplete'}]}));
 assert.match(screen(tree),/20.0%/);
});

test('admin failure cards preserve worker tenths and suppress impossible or unsafe measurements',async t=>{
 const {tree,resolve,tick}=await failureHarness(t);
 let i=0;
 const show=async audio_incomplete=>{
  if(i)await tick();
  await resolve(i++,snapshot(failing,{items:[{...failure,category:'audio_incomplete',audio_incomplete}]}));
  const card=tree.root.findByType('li');
  assert.ok(card.findAllByType('strong').some(n=>n.children.join('')==='字幕生成失败 · 疑似漏读'));
  return card.findAllByType('p').map(p=>p.children.join('')).find(s=>s.includes('识别未覆盖'));
 };
 const measurement=(unspoken_units,units,unspoken_ratio,worst_chunk_ratio,unspoken_percent_tenths,worst_chunk_percent_tenths)=>
  ({level:'reject',unspoken_units,units,unspoken_ratio,worst_chunk_ratio,unspoken_percent_tenths,worst_chunk_percent_tenths});
 const base=measurement(56,1009,0.0555,0.1235,56,123);
 for(const [d,expected] of [
  [measurement(56,1009,0.0555,0.0555,56,56),'5.6%，最严重片段 5.6%'],
  [measurement(9,5999,0.0015,0.3,2,300),'0.2%，最严重片段 30.0%'],
  [measurement(9,6001,0.0015,0.3,1,300),'0.1%，最严重片段 30.0%'],
  [base,'5.6%，最严重片段 12.3%'],
  [{...base,worst_chunk_percent_tenths:124},'5.6%，最严重片段 12.4%'],
  [measurement(1,20,0.05,0.05,50,50),'5.0%，最严重片段 5.0%'],
  [measurement(1,400,0.0025,0.2,2,200),'0.2%，最严重片段 20.0%'],
  [measurement(1,10000000,0,1,0,1000),'0.0%，最严重片段 100.0%'],
 ])assert.equal(await show(d),'识别未覆盖 '+expected+'。识别偏差也可能影响结果。');
 for(const d of [
  measurement(1,100,0.01,0.01,10,10),measurement(10,1000,0.01,0.1,10,100),
  measurement(499999,10000000,0.05,0.1,50,100),measurement(1,100,0.01,0.199999,10,200),
  measurement(9,5999,0.0015,0.3,1,300),measurement(56,1009,0.0555,0.0555,56,55),
  {...base,worst_chunk_percent_tenths:122},{...base,worst_chunk_percent_tenths:125},
  {...base,level:'warning'},{...base,unspoken_ratio:0.055501},{...base,worst_chunk_ratio:0.1234998},
 ])assert.equal(await show(d),undefined);
 for(const key of ['unspoken_percent_tenths','worst_chunk_percent_tenths']){
  for(const value of [undefined,null,NaN,Infinity,-1,1001,56.5,'56','<script>',{}]){
   assert.equal(await show({...base,[key]:value}),undefined);
  }
 }
});

test('expanded POST discards old rows and reconciles the current filter with one fresh page',async t=>{
 const {tree,calls,resolve,filter,tick}=await failureHarness(t);
 await resolve(0,snapshot(failing));await filter('reader');await resolve(1,snapshot(failing));
 await tick();await click(tree,'批量补算');assert.equal(calls.length,3);await click(tree,'确认批量补算');assert.equal(calls[3].options.method,'POST');
 await resolve(3,{accepted:1,stats:activeStats});assert.doesNotMatch(screen(tree),/合成书主|共 42/);
 await resolve(2,snapshot(failing));assert.equal(calls[4].path,failures);assert.deepEqual(calls[4].options.query,{user:'reader'});
 await resolve(4,snapshot(activeStats));assert.match(screen(tree),/本次新增排队 1/);assert.doesNotMatch(screen(tree),/合成书主/);
});

test('manual review and retry track the exact ticket and discard late progress on revoke',async t=>{
 const {ApiError}=await import('../src/api/client.ts');
 const {tree,calls,resolve,reject,tick}=await failureHarness(t);
 const item={...failure,category:'content_unusable',generation:5};
 await resolve(0,snapshot({...failing,batch_eligible:0,skipped_content:1},{items:[item]}));
 assert.equal(primary(tree).props.disabled,true);
 assert.equal(buttonFor(tree,'单条重试').props.disabled,true);
 await act(async()=>tree.root.findByProps({type:'checkbox'}).props.onChange({target:{checked:true}}));
 const send=buttonFor(tree,'单条重试').props.onClick;
 await act(async()=>{send();send();});
 assert.equal(calls.length,2);
 assert.deepEqual(calls[1].options.pathParams,{id:item.rendition_id});
 assert.deepEqual(JSON.parse(calls[1].options.body),{expected_generation:5,reviewed:true});
 const ticket={rendition_id:item.rendition_id,generation:6};
 await resolve(1,ticket);
 assert.equal(calls[3].options.query.generation,'6');
 await resolve(2,snapshot(activeStats));
 await resolve(3,{...ticket,status:'suspended',reason:'speech_offline'});
 assert.match(screen(tree),/已挂起/);assert.match(screen(tree),/识别内容不可用/);
 await tick();
 await reject(5,new ApiError('http','denied',403));
 await resolve(4,snapshot(failing));
 assert.match(screen(tree),/没有操作权限/);assert.doesNotMatch(screen(tree),/合成书|已挂起|reader/);
});

test('retry ignores mismatched generation and responses from retired sessions',async t=>{
 const {tree,calls,resolve,tick,replace}=await failureHarness(t);
 await resolve(0,snapshot(failing,{items:[failure]}));await click(tree,'单条重试');
 const ticket={rendition_id:failure.rendition_id,generation:2};
 await resolve(1,ticket);await resolve(2,snapshot(activeStats));
 await resolve(3,{...ticket,generation:1,status:'ready'});
 assert.match(screen(tree),/暂时无法确认进度/);
 await tick();await replace();
 await resolve(calls.findLastIndex(c=>c.options?.query?.generation==='2'),{...ticket,status:'failed',latest:{...failure,generation:2}});
 assert.doesNotMatch(screen(tree),/再次失败|合成书|reader/);
});

test('same candidate preview updates skip counts, changed candidates or failed reads cancel it',async t=>{
 const {tree,resolve,reject,tick}=await failureHarness(t);
 const mixed={...failing,eligible:4,failed:4,skipped_media:1,skipped_content:1,skipped_incomplete:1,skipped_repair:1,word_complete:7};
 await resolve(0,snapshot(mixed));await click(tree,'批量补算');
 const preview=()=>tree.root.findByType('aside').findAll(n=>n.type==='b'||n.type==='p').map(n=>n.children.join('')).join(' ');
 assert.match(preview(),/入队 1 个，跳过 11 个.*内容不可用 1/);
 const fresh={...mixed,total:13,eligible:3,failed:3,skipped_content:0,word_complete:9};
 await tick();await resolve(1,snapshot(fresh));
 assert.match(preview(),/入队 1 个，跳过 12 个.*逐词就绪 9.*内容不可用 0/);
 await tick();await resolve(2,snapshot({...fresh,preview_token:'a'.repeat(64)}));
 assert.equal(tree.root.findAllByType('aside').length,0);
 await click(tree,'批量补算');await tick();await reject(3,Error());
 assert.equal(tree.root.findAllByType('aside').length,0);
});

for(const settings of [null,{...stt,version:2},{...stt,health_status:'error'},{...stt,last_test_at_ms:2,last_test_result:'timeout'}]){
 test('batch and individual retries share the STT block including collapsed summary '+JSON.stringify(settings),async t=>{
  const {tree,resolve}=await failureHarness(t,{stt:settings});
  await resolve(0,snapshot(failing));
  assert.equal(primary(tree).props.disabled,true);assert.equal(buttonFor(tree,'单条重试').props.disabled,true);
  await click(tree,'收起');await resolve(1,failing);assert.equal(primary(tree).props.disabled,true);
 });
}
test('409 refresh replaces media evidence and suppresses unsafe diagnostic fields',async t=>{
 const {ApiError}=await import('../src/api/client.ts');
 const {tree,resolve,reject,tick}=await failureHarness(t);
 const media={...failure,category:'media_unavailable',media:'storage'};
 const stats={...failing,batch_eligible:0,skipped_media:1};
 await resolve(0,snapshot(stats,{items:[media]}));await click(tree,'核验音频并重试');
 await reject(1,new ApiError('http','private',409));
 assert.doesNotMatch(screen(tree),/挂载和权限|private/);
 await resolve(2,snapshot(stats,{items:[{...media,media:'missing'}]}));
 assert.match(screen(tree),/未找到此文件/);
 await tick();await resolve(3,snapshot(stats,{items:[{...media,media:'constructor',previous:{generation:{},category:'__proto__'}}]}));
 assert.match(screen(tree),/无法核实文件/);assert.doesNotMatch(screen(tree),/上次失败|constructor|__proto__/);
 await tick();await resolve(4,snapshot(stats,{last_test_result:['ok'],last_test_at_ms:1}));
 assert.match(screen(tree),/没有读取/);
});

for(const [status,copy] of [['failed','再次失败'],['ready','逐词字幕已就绪'],['superseded','已被其他操作取代'],['artifacts_unavailable','字幕文件损坏']]){
 test('retry stops polling on '+status+' including immediate completion',async t=>{
  const {tree,calls,resolve,tick}=await failureHarness(t);
  await resolve(0,snapshot(failing,{items:[failure]}));await click(tree,'单条重试');
  const ticket={rendition_id:failure.rendition_id,generation:2};
  await resolve(1,ticket);
  const latest={...failure,generation:2,category:'speech_timeout'};
  await resolve(3,{...ticket,status,latest:status==='failed'?latest:null,previous:failure,reason:null});
  await resolve(2,status==='failed'?snapshot(failing,{items:[{...latest,previous:failure}]}):snapshot(activeStats));
  const row=JSON.stringify(tree.root.findByType('article').findAllByType('p').map(p=>p.children.join('')));
  assert.ok(row.includes(copy));if(status==='failed')assert.match(row,/识别服务超时.*不可达或超时/);
  await tick();assert.equal(calls.length,5);assert.equal(calls[4].path,failures);
 });
}
test('invalid progress cannot render server objects or terminate a live retry',async t=>{
 const {tree,calls,resolve,tick}=await failureHarness(t);
 await resolve(0,snapshot(failing,{items:[failure]}));await click(tree,'单条重试');
 const ticket={rendition_id:failure.rendition_id,generation:2};
 await resolve(1,ticket);await resolve(2,snapshot(activeStats));
 await resolve(3,{...ticket,status:'failed',latest:{generation:2,category:'constructor',attempts:{private:true}}});
 assert.match(screen(tree),/暂时无法确认进度/);
 await tick();await resolve(calls.findLastIndex(c=>c.options?.query?.generation==='2'),{...ticket,status:'running'});
 assert.match(screen(tree),/正在运行/);
});

test('single removal cancels safely and reuses the original request after response loss',async t=>{
 globalThis.document={activeElement:null};
 t.after(()=>{delete globalThis.document;});
 const {tree,resolve,reject,calls}=await failureHarness(t);
 const target={...failure,book_title:'最新预览'};
 await resolve(0,snapshot(failing,{items:[failure]}));
 await click(tree,'删除此音频版本并通知用户');
 assert.equal(calls[1].path,failures+'/{id}/remove-preview');
 assert.equal(calls[1].options.pathParams.id,failure.rendition_id);
 assert.ok(buttonFor(tree,'取消').props['data-initial-focus']);
 await click(tree,'取消');
 const v={target,preview_token:'synthetic',repair_count:1,fallback_id:null};
 await resolve(1,v);
 assert.doesNotMatch(screen(tree),/最新预览/);
 assert.equal(calls.length,2);
 await click(tree,'删除此音频版本并通知用户');await resolve(2,v);
 assert.match(screen(tree),/暂无可播放音频/);assert.match(screen(tree),/最新预览/);
 const confirm=()=>buttonFor(tree,'确认删除并通知');
 assert.ok(confirm().props.disabled);
 const dialog=tree.root.findByType('dialog');
 await act(async()=>dialog.findByType('select').props.onChange({target:{value:'audio_missing'}}));
 assert.ok(confirm().props.disabled);
 await act(async()=>dialog.findByType('input').props.onChange({target:{value:'01234567'}}));
 assert.equal(confirm().props.disabled,false);
 await click(tree,'确认删除并通知');
 assert.deepEqual(JSON.parse(calls[3].options.body),{preview_token:'synthetic',reason:'audio_missing',confirm_id:'01234567'});
 await reject(3,Error('lost'));
 assert.ok(dialog.findByType('select').props.disabled);
 await click(tree,'重试确认结果');
 assert.ok(calls[3].options.headers['Idempotency-Key']);
 assert.deepEqual(calls[4].options,calls[3].options);
 await resolve(4,{removed_id:target.rendition_id,cleanup:'queued'});
 assert.match(screen(tree),/版本已移除，文件待清理/);
 assert.equal(calls[5].path,failures);
});

test('inbox retires prior users, shows the badge, and refreshes link availability',async t=>{
 globalThis.document={activeElement:null};
 const {Notifications}=await import('../src/features/Notifications.tsx');
 const calls=[];
 const render=()=>React.createElement(Notifications,{api:{request:(path,options)=>new Promise(resolve=>calls.push({path,options,resolve}))}});
 let tree;await act(async()=>{tree=create(render());});
 t.after(async()=>{await act(async()=>tree.unmount());delete globalThis.document;});
 const resolve=async(i,v)=>act(async()=>calls[i].resolve(v));
 await act(async()=>tree.update(render()));
 await resolve(1,{items:[],unread_count:1});
 await resolve(0,{items:[],unread_count:5});
 const badge=tree.root.findByType('button');
 assert.match(badge.props['aria-label'],/未读 1/);
 await act(async()=>badge.props.onClick());
 const item={id:'event',book_title:'合成书',reason:'audio_missing',book_id:'b',chapter_id:'c',section_id:'s',created_at_ms:1,generated_at_ms:1};
 await resolve(2,{items:[item],unread_count:1});
 assert.equal(tree.root.findByType('a').props.href,'/books/b/chapters/c/sections/s');
 await click(tree,'标为已读');
 assert.equal(calls[3].options.pathParams.id,'event');
 await resolve(3);await resolve(4,{items:[{...item,section_id:null,read:true}],unread_count:0});
 assert.equal(tree.root.findAllByType('a').length,0);
 assert.doesNotMatch(screen(tree),/未读/);
});
