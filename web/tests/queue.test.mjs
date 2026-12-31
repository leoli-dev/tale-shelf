import test from 'node:test';
import assert from 'node:assert/strict';
import {resumeWarning,providerHealth,duration,finishedTime,generationElapsed,visibleDropAfter,jobPresentation,installJob,queueJobs,batchJobs,settledCancelNotice} from '../src/features/queue/data.ts';
test('drop marker uses only visible queued predecessors, with paused ranks retained separately',()=>{
 const permutation=['paused-first','a','paused-middle','b','paused-last'],visible=permutation.filter(id=>!id.startsWith('paused'));
 assert.equal(visibleDropAfter(visible,'a'),null);assert.equal(visibleDropAfter(visible,'b'),'a');
 assert.equal(visibleDropAfter(visible,null),null);assert.equal(visibleDropAfter(visible,'paused-middle'),null);
 assert.deepEqual(permutation,['paused-first','a','paused-middle','b','paused-last']);
});
test('shared source labels never associate jobs with another source health',()=>{
 const providers=[{provider_id:'a',label:'同名来源',health_status:'offline'},{provider_id:'b',label:'同名来源',health_status:'ok'}];
 assert.equal(providerHealth({provider_id:'a'},providers),'offline');assert.equal(providerHealth({provider_id:'b'},providers),'ok');assert.equal(providerHealth({provider_id:'missing'},providers),undefined);
});
test('completed duration floors seconds and time distinguishes local midnight',()=>{
 assert.equal(duration(48_999),'0:48');assert.equal(duration(3725_999),'1:02:05');assert.equal(duration(null),'');
 const today=new Date();today.setHours(10,5,0,0);const yesterday=new Date(today);yesterday.setDate(yesterday.getDate()-1);
 assert.equal(finishedTime(today.getTime()),'今天 10:05');assert.equal(finishedTime(yesterday.getTime()),'昨天 10:05');
 const old=new Date(today);old.setDate(old.getDate()-5);
 assert.equal(finishedTime(old.getTime()),`${old.getFullYear()}/${old.getMonth()+1}/${old.getDate()} 10:05`);
});
test('completed rows label audio duration separately from generation elapsed',()=>{
 const finish=new Date();finish.setHours(11,49,0,0);const finished=finish.getTime(),started=finished-125_000;
 const completed={status:'completed',control:null,started_at_ms:started,finished_at_ms:finished,duration_ms:875_000,position:null,provider_label:'来源',chunks_total:0,chunks_done:0};
 assert.equal(generationElapsed(completed),'2:05');
 assert.equal(generationElapsed({...completed,started_at_ms:null}),'');
 assert.equal(generationElapsed({...completed,finished_at_ms:started-1}),'');
 const view=jobPresentation(completed);
 assert.equal(view.right,'音频时长 14:35');
 assert.equal(view.sub,`${finishedTime(finished)} · 生成耗时 2:05`);
 assert.equal(jobPresentation({...completed,started_at_ms:null}).sub,finishedTime(finished));
 const factory={...completed,attempt_no:1,percent:100,quality_verdict:'passed_with_warnings',warning_count:4};
 const factoryView=jobPresentation(factory);
 assert.equal(factoryView.right,'音频时长 14:35');
 assert.equal(factoryView.sub,`${finishedTime(finished)} · 生成耗时 2:05 · 质检警告 4 处`);
});
test('pending cancellation and a globally held queue describe their actual state',()=>{
 const job={status:'queued',control:null,position:null,eta_seconds:null,provider_label:'合成来源'};
 assert.equal(jobPresentation(job,undefined,true).sub,'队列已暂停');
 assert.equal(jobPresentation({...job,status:'running',control:'cancel'}).title,'正在取消');
 assert.equal(jobPresentation({...job,status:'running',control:'cancel'}).sub,'正在取消，当前步骤结束后停止。');
});
test('authoritative member controls preserve one Job, stable ordinals, placement and group summaries',()=>{
 const old={id:'old',batch_id:'b',status:'completed',finished_at_ms:1,chars_total:60,chars_done:60,control:null};
 const member={id:'member',batch_id:'b',status:'queued',finished_at_ms:null,chars_total:100,chars_done:25,control:null};
 const batch={id:'b',job_ids:['old','member'],total:2,completed:1,failed:0,canceled:0,active_count:1,remaining_chars:75,status:'queued',eta_seconds:12,chars_per_second:6.5,created_at_ms:1};
 let v={paused:false,providers:[],active:[member],recent:[],batch_history:[old],batches:[batch]};
 v=installJob(v,{...member,status:'paused'});
 assert.equal(v.batches[0].status,'paused');assert.equal(v.batches[0].eta_seconds,12);
 assert.deepEqual(batchJobs(v.batches[0],queueJobs(v)).map(j=>j.id),['old','member']);
 v=installJob(v,{...member,status:'running',control:'cancel'});
 assert.equal(v.batches[0].status,'canceling');assert.equal(v.active[0].control,'cancel');
 const canceled={...member,status:'canceled',chars_total:0,chars_done:0,finished_at_ms:Date.now()};
 v=installJob(v,canceled);
 assert.equal(v.active.length,0);assert.equal(v.recent[0],canceled);
 assert.equal(v.batches[0].status,'canceled');assert.equal(v.batches[0].completed,1);assert.equal(v.batches[0].canceled,1);assert.equal(v.batches[0].remaining_chars,0);
 assert.equal(v.batches[0].eta_seconds,0);
 const retry={...member,status:'queued',attempts:0,error_message:null};
 v=installJob(v,retry);
 assert.equal(v.active[0],retry);assert.deepEqual(v.recent,[]);assert.equal(v.batches[0].status,'queued');assert.equal(v.batches[0].eta_seconds,12);
 assert.equal(queueJobs(v).size,2);assert.deepEqual(v.batches[0].job_ids,['old','member']);
 v={...v,batches:[{...v.batches[0],chars_per_second:null,eta_seconds:null}]};
 assert.equal(installJob(v,{...retry,status:'paused'}).batches[0].eta_seconds,null);
});
test('ordinary row controls replace their returned Job and terminal retry reenters active',()=>{
 const row={id:'row',batch_id:null,status:'running',control:null,chars_total:100,chars_done:25};
 let v={paused:false,providers:[],active:[row],recent:[],batch_history:[],batches:[]};
 v=installJob(v,{...row,control:'pause'});assert.equal(v.active[0].control,'pause');
 v=installJob(v,{...row,status:'failed',finished_at_ms:Date.now(),attempts:3});assert.equal(v.active.length,0);assert.equal(v.recent[0].status,'failed');
 const retry={...row,status:'queued',finished_at_ms:null,attempts:0};v=installJob(v,retry);assert.equal(v.active[0],retry);assert.deepEqual(v.recent,[]);
});

test('pending cancellation settles only its own still-current notice',()=>{
 const v={batches:[{id:'b',active_count:0,status:'canceled'}]};
 const pending='正在取消这一批，当前步骤结束后停止。';
 assert.equal(settledCancelNotice(v,'b',pending),'这一批已取消。');
 assert.equal(settledCancelNotice(v,'another',pending),null);
 assert.equal(settledCancelNotice(v,'b','这一批已暂停，当前步骤结束后停下。'),null);
 assert.equal(settledCancelNotice({batches:[{id:'b',active_count:1,status:'canceling'}]},'b',pending),null);
});

test('queue URL state defaults active and scopes chapters to a book',async()=>{
 const {queueSelection}=await import('../src/features/queue/data.ts');
 assert.deepEqual(queueSelection(''),{tab:'active',book:'',chapter:''});
 assert.deepEqual(queueSelection('?tab=failed&book=b&chapter=c'),{tab:'failed',book:'b',chapter:'c'});
 assert.deepEqual(queueSelection('?tab=unknown&chapter=c'),{tab:'active',book:'',chapter:''});
});
test('history groups only adjacent books and chapters so every earlier page stays at the end',async()=>{
 const {historyGroups}=await import('../src/features/queue/data.ts');
 const row=(id,book,chapter,position,finished,chapterPosition=0)=>({id,book_id:book,chapter_id:chapter,section_position:position,chapter_position:chapterPosition,finished_at_ms:finished});
 const first=[row('late-section','a','c',7,900),row('b','b','d',4,800)];
 const earlier=[row('b-older','b','d',0,750),row('first-section','a','c',0,700),row('other-chapter','a','e',0,600,1),row('again','a','c',0,600)];
 const grouped=historyGroups([...first,...earlier]);
 assert.deepEqual(grouped.map(g=>[g.first.book_id,g.count,g.last]),[['a',1,900],['b',2,800],['a',3,700]]);
 assert.deepEqual(grouped.map(g=>g.chapters.map(rows=>rows.map(j=>j.id))),[
  [['late-section']],[['b','b-older']],[['first-section'],['other-chapter'],['again']],
 ]);
 assert.deepEqual(grouped.flatMap(g=>g.chapters.flat()),[...first,...earlier]);
});
test('history revisions distinguish actual invalidation from numeric queue normalization',async()=>{
 const {compareHistoryVersion}=await import('../src/features/queue/data.ts');
 assert.equal(compareHistoryVersion('2:100','2:100'),0);assert.ok(compareHistoryVersion('3:0','2:100')>0);assert.ok(compareHistoryVersion('3:101','3:100')>0);
});
test('a held accepted batch result cannot restore another settled batch or a newer retry',async()=>{
 const {installBatchResult}=await import('../src/features/queue/data.ts'),now=Date.now();
 const job=(id,batch,status,updated)=>({id,batch_id:batch,status,updated_at_ms:updated,finished_at_ms:status==='canceled'?now:null,chars_total:10,chars_done:0,control:null});
 const a=job('a','A','canceled',200),b=job('b','B','canceled',150),oldA=job('a','A','running',100);
 const batch=(id,status,active)=>({id,job_ids:[id.toLowerCase()],status,active_count:active,created_at_ms:1,chars_per_second:null,total:1,completed:0,failed:0,canceled:active?0:1,remaining_chars:active?10:0});
 const current={paused:false,providers:[{running:0}],active:[],recent:[a,b],batch_history:[],batches:[batch('A','canceled',0),batch('B','canceled',0)],order_version:'current'};
 const held={...current,paused:true,providers:[{running:1}],active:[oldA],recent:[b],batches:[batch('A','canceling',1),batch('B','canceled',0)]};
 const next=installBatchResult(current,held,'B');assert.deepEqual(next.active,[]);assert.equal(queueJobs(next).get('a').status,'canceled');assert.equal(next.paused,false);assert.deepEqual(next.providers,current.providers);assert.equal(next.order_version,'');
 const retried=job('b','B','queued',300),newer={...current,active:[retried],recent:[a],batches:[batch('A','canceled',0),batch('B','queued',1)]};assert.equal(queueJobs(installBatchResult(newer,held,'B')).get('b').status,'queued');
});
test('an accepted cancellation overtaken by a newer retry does not leave a false pending notice',async()=>{
 const {batchCommandMessage}=await import('../src/features/queue/data.ts');
 assert.equal(batchCommandMessage({batches:[{id:'b',active_count:2,status:'canceling'}]},'b','cancel').pending,true);
 assert.equal(batchCommandMessage({batches:[{id:'b',active_count:2,status:'queued'}]},'b','cancel').pending,false);
 assert.equal(batchCommandMessage({batches:[{id:'b',active_count:0,status:'canceled'}]},'b','cancel').text,'这一批已取消。');
});

test('acknowledgments wait for admitted post-response GET and late pause cannot publish paused state',async()=>{
 const {batchAcknowledgement,reconcileBatchNotice}=await import('../src/features/queue/data.ts');
 const state=status=>({batches:[{id:'b',active_count:status==='canceled'?0:2,status}]});
 const accepted=batchAcknowledgement('cancel',5);
 assert.equal(reconcileBatchNotice(state('queued'),'b',accepted,5),accepted);
 assert.equal(reconcileBatchNotice(state('queued'),'b',accepted,4),accepted);
 const pending=reconcileBatchNotice(state('canceling'),'b',accepted,6);assert.equal(pending.pending,true);assert.match(pending.text,/正在取消/);
 const settled=reconcileBatchNotice(state('canceled'),'b',pending,7);assert.equal(settled.text,'这一批已取消。');
 const latePause=batchAcknowledgement('pause',8);assert.doesNotMatch(latePause.text,/这一批已暂停/);
 const resumed=reconcileBatchNotice(state('queued'),'b',latePause,9);assert.match(resumed.text,/状态已更新/);
 const paused=reconcileBatchNotice(state('paused'),'b',latePause,9);assert.match(paused.text,/这一批已暂停/);
 assert.match(reconcileBatchNotice(state('queued'),'b',paused,10).text,/状态已更新/);
});

test('single job acknowledgments preserve current navigation and reject later admitted job state',async()=>{
 const {installJobCommand}=await import('../src/features/queue/data.ts');
 const old={id:'j',status:'queued',updated_at_ms:1,book_id:'current-book',chapter_id:'moved-chapter',section_title:'current-title',batch_id:null};const view={active:[old],recent:[],batch_history:[],batches:[],providers:[],order_version:'v'};
 const acknowledged={...old,status:'paused',updated_at_ms:2,book_id:'obsolete-book',chapter_id:'obsolete-chapter',section_title:'obsolete-title'};
 const paused=installJobCommand(view,acknowledged,false);assert.equal(paused.active[0].status,'paused');assert.equal(paused.active[0].chapter_id,old.chapter_id);assert.equal(paused.active[0].book_id,old.book_id);assert.equal(paused.active[0].section_title,old.section_title);
 const resumed={...view,active:[{...old,status:'queued',updated_at_ms:2}]};assert.equal(installJobCommand(resumed,acknowledged,true),resumed);
 const progressed={...view,active:[{...old,status:'running',updated_at_ms:3}]};assert.equal(installJobCommand(progressed,acknowledged,false),progressed);
});

test('whole-batch offline inverse controls preserve navigation and later admitted resume',async()=>{
 const {installBatchResult}=await import('../src/features/queue/data.ts');const row=(id,status,time)=>({id,batch_id:'B',status,control:null,updated_at_ms:time,finished_at_ms:null,chars_total:10,chars_done:0,chunks_total:0,chunks_done:0,chapter_id:'current-chapter',section_title:'current-title'});
 const batch={id:'B',job_ids:['b1','b2'],status:'queued',active_count:2,created_at_ms:1,chars_per_second:null,total:2};const view={paused:true,providers:[{running:0}],active:[row('b1','queued',1),row('b2','queued',1)],recent:[],batch_history:[],batches:[batch],order_version:'safe'};
 const committed={...view,paused:false,providers:[{running:2}],active:view.active.map(j=>({...j,status:'paused',updated_at_ms:2,chapter_id:'obsolete-chapter',section_title:'obsolete-title'}))};const accepted=installBatchResult(view,committed,'B',false);assert.equal(accepted.batches[0].status,'paused');assert.ok(accepted.active.every(j=>j.status==='paused'&&j.chapter_id==='current-chapter'&&j.section_title==='current-title'));assert.equal(accepted.paused,true);assert.deepEqual(accepted.providers,view.providers);
 const resumed={...view,active:view.active.map(j=>({...j,updated_at_ms:2}))};const late=installBatchResult(resumed,committed,'B',true);assert.equal(late.batches[0].status,'queued');assert.ok(late.active.every(j=>j.status==='queued'));
});

test('uncertain originals warn about a repeated charge while media holds explain recovery',()=>{
 const job={status:'paused',control:null,error_code:'TTS_UNCERTAIN',error_message:'合成结果不明'};
 assert.equal(jobPresentation(job).sub,job.error_message);
 assert.match(resumeWarning(job.error_code),/重发该段.*再次计费/);
 assert.match(resumeWarning('AUTO_UNCERTAIN'),/合成不会重发/);
 assert.equal(jobPresentation({...job,error_code:'MEDIA_STAGE',error_message:'请检查存储空间'}).sub,'请检查存储空间');
 assert.equal(resumeWarning('MEDIA_STAGE'),'');
});

test('factory jobs report real phase percent and round without fake chunks',async()=>{
 const {jobProgress,jobPresentation,installJobCommand}=await import('../src/features/queue/data.ts');
 const job={id:'factory-job',status:'running',control:null,position:null,attempts:0,attempt_no:2,phase:'synthesis_qa',percent:42,chunks_done:0,chunks_total:0,chars_total:4,chars_done:0,eta_seconds:null,provider_label:'Speech Factory',updated_at_ms:2,batch_id:null,book_id:'book',chapter_id:'chapter',section_title:'节'};
 assert.equal(jobProgress(job),42);
 const view=jobPresentation(job);
 assert.equal(view.progress,true);
 assert.equal(view.right,'42%');
 assert.notEqual(view.right,'0 / 0 块');
 const old={...job,status:'retry_wait',phase:'pending',percent:0,attempt_no:1,updated_at_ms:1};
 const state={paused:false,providers:[],active:[old],recent:[],batch_history:[],batches:[],order_version:'v'};
 const updated={...job,status:'failed',error_code:'FACTORY_QUALITY',error_message:'有可复用结果',failure_preview:{code:'quality_blocked',quality:null,issue_count:1,issues:[]},reuse_until_ms:Date.now()+3600000,needs_disposal:false,holds_slot:false,unconfirmed:false,finished_at_ms:Date.now()};
 const next=installJobCommand(state,updated,false);
 const row=next.recent.find(j=>j.id==='factory-job');
 assert.equal(row.failure_preview.issue_count,1);
 assert.equal(row.attempt_no,2);
 assert.equal(row.phase,'synthesis_qa');
 assert.equal(row.percent,42);
 assert.equal(row.reuse_until_ms,updated.reuse_until_ms);
 const synthesizing={...updated,status:'retry_wait',attempt_no:2};
 assert.equal(jobPresentation(synthesizing).right,'42%');
 assert.equal(jobPresentation(synthesizing).progress,true);
 assert.match(jobPresentation(synthesizing).sub,/第 2 轮/);
 assert.equal(jobPresentation({...updated,status:'failed',needs_disposal:true}).title,'生成失败');
});

test('batch retry notices and retryable member eligibility handle mixed failure states',async()=>{
 const {batchAcknowledgement,batchCommandMessage,batchMemberRetryable,reconcileBatchNotice}=await import('../src/features/queue/data.ts');
 assert.equal(batchMemberRetryable({status:'failed',quality:null}),true);
 assert.equal(batchMemberRetryable({status:'completed',quality:null}),false);
 assert.equal(batchMemberRetryable({status:'failed',quality:{state:'review',exhausted:false,needs_reauthorization:false}}),false);
 assert.equal(batchMemberRetryable({status:'failed',attempt_no:1,phase:'reusable',needs_disposal:false}),true);
 assert.equal(batchMemberRetryable({status:'failed',attempt_no:1,phase:'retired',needs_disposal:false}),true);
 assert.equal(batchMemberRetryable({status:'failed',attempt_no:1,phase:'ready',needs_disposal:true}),false);
 const ack=batchAcknowledgement('retry',10);
 assert.match(ack.text,/重试失败/);
 const partial=reconcileBatchNotice({batches:[{id:'b',active_count:5,failed:2,status:'queued'}]},'b',ack,11);
 assert.match(partial.text,/仍有 2 节/);
 const allRetried=batchCommandMessage({batches:[{id:'b',active_count:7,failed:0,status:'queued'}]},'b','retry');
 assert.match(allRetried.text,/已重新加入生成队列/);
 const noneRetried=batchCommandMessage({batches:[{id:'b',active_count:0,failed:2,status:'ended'}]},'b','retry');
 assert.equal(noneRetried.warn,true);
 assert.match(noneRetried.text,/仍有 2 节/);
});

test('batch retry notice does not falsely report success when all failed members are skipped alongside active jobs',async()=>{
 const {batchAcknowledgement,captureBatchRetrySnapshot,reconcileBatchNotice,batchCommandMessage}=await import('../src/features/queue/data.ts');
 const activeJob={id:'a1',batch_id:'b',status:'queued',updated_at_ms:50};
 const f1={id:'f1',batch_id:'b',status:'failed',updated_at_ms:100,quality:null};
 const f2={id:'f2',batch_id:'b',status:'failed',updated_at_ms:100,quality:null};
 const before={paused:false,providers:[],active:[activeJob],recent:[f1,f2],batch_history:[],batches:[{id:'b',active_count:1,failed:2,status:'queued'}],order_version:'v1'};
 const snapshot=captureBatchRetrySnapshot(before,'b');
 const ack=batchAcknowledgement('retry',20,snapshot);
 // Backend skipped both f1 and f2 (e.g. active duplicates / revoked auth): status and updated_at_ms unchanged.
 const allSkipped=reconcileBatchNotice(before,'b',ack,21);
 assert.equal(allSkipped.warn,true);
 assert.match(allSkipped.text,/没有可直接整批重试的失败任务，仍有 2 节/);
 // If f1 actually retried to queued and f2 remained failed, report partial retry without warning.
 const afterPartial={...before,active:[activeJob,{...f1,status:'queued',updated_at_ms:200}],recent:[f2],batches:[{id:'b',active_count:2,failed:1,status:'queued'}]};
 const partial=reconcileBatchNotice(afterPartial,'b',ack,22);
 assert.equal(partial.warn,undefined);
 assert.match(partial.text,/已重试可重试的失败任务，仍有 1 节/);
 // Even without a pre-retry snapshot, visibly non-retryable failed members alongside active jobs warn.
 const blockedView={...before,recent:[{...f1,attempt_no:1,phase:'ready',needs_disposal:true}],batches:[{id:'b',active_count:1,failed:1,status:'queued'}]};
 const blockedMsg=batchCommandMessage(blockedView,'b','retry');
 assert.equal(blockedMsg.warn,true);
 assert.match(blockedMsg.text,/没有可直接整批重试的失败任务/);
});

test('history batch summaries explicitly associate multiple batches in the same book with their rows',async()=>{
 const {historyBatchEntries,historyBatchTag}=await import('../src/features/queue/data.ts');
 const jobs=[
  {id:'j1',batch_id:'b1',status:'failed',quality:null},
  {id:'j2',batch_id:'b2',status:'failed',attempt_no:1,phase:'ready',needs_disposal:true},
  {id:'j3',batch_id:'b1',status:'failed',quality:{state:'review',exhausted:false,needs_reauthorization:false}},
  {id:'j4',batch_id:null,status:'failed',quality:null},
 ];
 const entries=historyBatchEntries(jobs);
 assert.deepEqual(entries,[
  {id:'b1',shortLabel:'批次 1',total:2,retryable:1},
  {id:'b2',shortLabel:'批次 2',total:1,retryable:0},
 ]);
 assert.equal(historyBatchTag(entries,'b1'),'批次 1');
 assert.equal(historyBatchTag(entries,'b2'),'批次 2');
 assert.equal(historyBatchTag(entries,null),undefined);
 // Single-batch books do not need redundant per-row batch tags.
 const single=historyBatchEntries([jobs[0]]);
 assert.equal(historyBatchTag(single,'b1'),undefined);
});

test('history retry applies the same quality and automatic restrictions as individual jobs',async()=>{
 const {batchMemberRetryable,historyBatchEntries}=await import('../src/features/queue/data.ts');
 const blocked=[
  {quality:{state:'passed',batch_hold:true}},
  ...['missing','repeat','unavailable','reserved','invalidated'].map(state=>({quality:{state}})),
  {automatic:{phase:'merging'}},
 ].map((extra,i)=>({id:String(i),batch_id:'batch',status:'failed',...extra}));
 assert.equal(blocked.some(batchMemberRetryable),false);
 assert.equal(historyBatchEntries(blocked)[0].retryable,0);
 assert.equal(historyBatchEntries([...blocked,{id:'retry',batch_id:'batch',status:'failed'}])[0].retryable,1);
});

test('batch resume reports members still paused after a revoked grant',async()=>{
 const {batchCommandMessage}=await import('../src/features/queue/data.ts');
 const view={batches:[{id:'b',active_count:2,status:'queued'}],active:[
  {batch_id:'b',status:'queued'},{batch_id:'b',status:'paused'},{batch_id:'other',status:'paused'},
 ]};
 const result=batchCommandMessage(view,'b','resume');
 assert.equal(result.warn,true);
 assert.match(result.text,/仍有 1 节暂停.*声音授权/);
});
