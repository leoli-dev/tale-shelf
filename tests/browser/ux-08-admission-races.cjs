const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path'),{randomUUID}=require('node:crypto');
const {api,until,origin,done}=require('./tts-09-support.cjs');
module.exports=async({page,f,structure,preset,patch,readUrl,checks,receipts,key,hold,save})=>{
 const single=()=>page.getByRole('dialog',{name:'生成本节音频',exact:true}),batch=()=>page.getByRole('dialog',{name:'批量生成',exact:true});
 const row=(d,p)=>d.locator(`[data-preset="${p.id}"]`);
 async function open(book,p,batchMode=false){
  await page.goto(batchMode?origin+`/books/${book.id}`:readUrl(book));
  await key(page,page.getByRole('button',{name:batchMode?'批量生成':/^(生成本节音频|生成本节|生成另一版)$/,exact:true}).first());
  const d=batchMode?batch():single();await d.getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();await row(d,p).click();return d;
 }
 async function remove(p){const current=(await api(page,'GET',`/admin/tts/providers/${p.provider_id}/presets`)).items.flatMap(g=>g.presets).find(x=>x.id===p.id);const impact=await api(page,'DELETE',`/admin/tts/presets/${p.id}`,undefined,{'If-Match':`"${current.version}"`});if(!impact.deleted)await api(page,'DELETE',`/admin/tts/presets/${p.id}?confirm=true&affected_books=${impact.affected_books}`,undefined,{'If-Match':`"${current.version}"`});}
 function bounded(promise,label){return new Promise((resolve,reject)=>{const timer=setTimeout(()=>reject(Error(label+" did not settle in 15 seconds")),15000);promise.then(value=>{clearTimeout(timer);resolve(value);},error=>{clearTimeout(timer);reject(error);});});}
 async function beforePost(pattern,method='POST'){
  let release,arrive,finish,used=false,error,releasing=null,request;
  const gate=new Promise(r=>release=r),arrival=new Promise(r=>arrive=r),finished=new Promise(r=>finish=r);
  const handler=async route=>{
   if(used||route.request().method()!==method){await route.continue();return;}
   used=true;request=route.request();arrive();
   try{await gate;await route.continue();}catch(cause){if(!request.failure()?.errorText?.includes('ERR_ABORTED'))error=cause;}finally{finish();}
  };
  await page.route(pattern,handler);
  return {get arrival(){return bounded(arrival,'POST arrival');},release(){
   if(releasing)return releasing;
   release();releasing=(async()=>{try{if(used)await bounded(finished,'POST handler terminal');if(error)throw error;}finally{await page.unroute(pattern,handler);}})();return releasing;
  },get request(){return request;}};
 }
 const p=await preset(page,f.mm,'speech-2.8-hd','Calm_Woman','并发确认合成预设');
 // Both the fresh-read gap and the writer gap are fenced, without changing the preset-only body.
 let book=await structure(page,'单节确认竞态合成书'),d=await open(book,p);
 await d.getByRole('checkbox',{name:'设为本书默认',exact:true}).uncheck();
 const gate=await beforePost(`**/api/v1/sections/${book.section}/generate`);
 try{
  const response=page.waitForResponse(r=>r.url().endsWith(`/sections/${book.section}/generate`)&&r.request().method()==='POST');
  await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await gate.arrival;
  await patch(page,p,{options:{...p.options,speed:0.9}});await gate.release();assert.equal((await response).status(),412);
  await d.getByText('资料已更新，请刷新后重试。',{exact:true}).waitFor();
  assert.equal((await api(page,'GET',`/sections/${book.section}/audio`)).active_jobs.length,0);
  receipts.push({kind:'single-writer-version-fence',status:412,body:gate.request.postDataJSON(),version:gate.request.headers()['x-preset-version']});
 }finally{await gate.release();}
 await d.getByRole('button',{name:'关闭',exact:true}).first().click();
 // A same-ID parameter edit invalidates a preview even when the wire body is unchanged.
 await api(page,'POST','/queue/pause');book=await structure(page,'批量参数确认合成书');
 const bookDetail=await api(page,'GET',`/books/${book.id}`),chapter=bookDetail.chapters[0];
 await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'另一节',text:'合成另一节正文'},{'If-Match':`"${chapter.version}"`});
 await api(page,'POST',`/sections/${book.section}/generate`,{preset_id:p.id},{'Idempotency-Key':randomUUID()});
 d=await open(book,p,true);await d.getByRole('checkbox',{name:'跳过已有当前版本音频的节'}).uncheck();await d.getByText(/将为 1 节排队/).waitFor();
 const old=await hold(page,`**/api/v1/books/${book.id}/generate-batch/preview`,'POST');
 await d.getByRole('checkbox',{name:'跳过已有当前版本音频的节'}).check();await old.arrival;
 await patch(page,p,{options:{...p.options,speed:1.15}});await d.getByText(/语速 1.15/).first().waitFor({timeout:10000});await d.getByText(/将为 2 节排队/).waitFor();await old.release();assert.equal(await d.getByText(/将为 1 节排队/).count(),0);
 const renewedVersions=[],observeRenewal=request=>{if(request.method()==='POST'&&request.url().endsWith(`/books/${book.id}/generate-batch/preview`))renewedVersions.push(request.headers()['x-preset-version']);};page.on('request',observeRenewal);
 const batchGate=await beforePost(`**/api/v1/books/${book.id}/generate-batch`);
 try{
  const response=page.waitForResponse(r=>r.url().endsWith(`/books/${book.id}/generate-batch`)&&r.request().method()==='POST');
  await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await batchGate.arrival;
  await d.getByText(/将为 2 节排队/).waitFor();assert.equal(await d.getByText('正在统计要排队的节…',{exact:true}).count(),0);
  // A rename changes only the version; it must still invalidate/recover the preview.
  await patch(page,p,{name:'并发确认已更名'});await batchGate.release();assert.equal((await response).status(),412);
 }finally{await batchGate.release();}
 await d.getByText(/将为 2 节排队/).waitFor();
 await until(page,()=>d.getByRole('button',{name:'加入生成队列',exact:true}).isEnabled(),Boolean);page.off('request',observeRenewal);assert.ok(renewedVersions.length>0);
 // A concurrent identical section admission changes exclusions after the shown preview.
 const excludeGate=await beforePost(`**/api/v1/books/${book.id}/generate-batch`);
 try{
  const response=page.waitForResponse(r=>r.url().endsWith(`/books/${book.id}/generate-batch`)&&r.request().method()==='POST');
  await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await excludeGate.arrival;
  const detail=await api(page,'GET',`/books/${book.id}`);
  for(const s of detail.chapters.flatMap(c=>c.sections))await api(page,'POST',`/sections/${s.id}/generate`,{preset_id:p.id},{'Idempotency-Key':randomUUID()});
  await excludeGate.release();const rejected=await response;assert.equal(rejected.status(),409);assert.equal((await rejected.json()).error.code,'BATCH_NOTHING_TO_QUEUE');
 }finally{await excludeGate.release();}
 await d.getByText('这些节都已在生成队列中，没有需要排队的节',{exact:true}).waitFor();
 assert.equal(await d.getByRole('button',{name:'加入生成队列',exact:true}).isEnabled(),false);
 receipts.push({kind:'batch-version-only-recovery-and-concurrent-exclusions',admissionVersion:batchGate.request.headers()['x-preset-version'],previewVersions:renewedVersions,currentCount:0});
 await d.getByRole('button',{name:'关闭',exact:true}).first().click();await api(page,'POST','/queue/resume');
 checks.push('Single and batch writer preconditions reject a same-ID edit after confirmation; config-aware batch previews discard held old counts and retain their confirmed summary while submitting.');save();
 // Authoritative counts grow within the cap, but crossing the cap rejects the whole write.
 await api(page,'POST','/queue/pause');
 const growing=await structure(page,'批量计数增长合成书');d=await open(growing,f.standard,true);await d.getByText(/将为 1 节排队/).waitFor();
 const growthGate=await beforePost(`**/api/v1/books/${growing.id}/generate-batch`);
 try{const result=page.waitForResponse(r=>r.url().endsWith(`/books/${growing.id}/generate-batch`)&&r.request().method()==='POST');await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await growthGate.arrival;const ch=(await api(page,'GET',`/books/${growing.id}`)).chapters[0];await api(page,'POST',`/chapters/${ch.id}/sections`,{title:'确认后新增',text:'新增合成正文'},{'If-Match':`"${ch.version}"`});await growthGate.release();const r=await result;assert.equal(r.status(),201);assert.equal((await r.json()).queued,2);}finally{await growthGate.release();}
 await d.waitFor({state:'hidden'});d=await open(f.capBook,f.standard,true);await d.getByText(/将为 2000 节排队/).waitFor();
 const capGate=await beforePost(`**/api/v1/books/${f.capBook.id}/generate-batch`);
 try{const result=page.waitForResponse(r=>r.url().endsWith(`/books/${f.capBook.id}/generate-batch`)&&r.request().method()==='POST');await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await capGate.arrival;const ch=(await api(page,'GET',`/books/${f.capBook.id}`)).chapters[0];await api(page,'POST',`/chapters/${ch.id}/sections`,{title:'跨过上限',text:'新增合成正文'},{'If-Match':`"${ch.version}"`});await capGate.release();const r=await result;assert.equal(r.status(),422);assert.equal((await r.json()).error.code,'BATCH_LIMIT_EXCEEDED');}finally{await capGate.release();}
 await d.getByText('一次最多 2,000 节，这次有 2001 节',{exact:true}).waitFor();assert.equal(await d.getByRole('button',{name:'加入生成队列',exact:true}).isEnabled(),false);assert.equal((await api(page,'GET',`/sections/${f.capBook.section}/audio`)).active_jobs.length,0);await d.getByRole('button',{name:'关闭',exact:true}).first().click();await api(page,'POST','/queue/resume');
 receipts.push({kind:'authoritative-batch-count-growth-and-cap',growth:{preview:1,queued:2},cap:{preview:2000,current:2001,status:422,firstSectionWrites:0}});
 // Disabling a selected row is settled, including rejection inside a held write.
 const unavailablePreset=await preset(page,f.mm,'speech-2.8-hd','Calm_Woman','失效批量合成预设'),unavailableBook=await structure(page,'失效批量合成书');d=await open(unavailableBook,unavailablePreset,true);await d.getByText(/将为 1 节排队/).waitFor();await patch(page,unavailablePreset,{enabled:false});await row(d,unavailablePreset).waitFor({state:'hidden'});await d.getByText('请选择可用的声音预设后统计。',{exact:true}).waitFor();assert.equal(await d.getByText('正在统计要排队的节…',{exact:true}).count(),0);assert.equal(await d.getByRole('button',{name:'加入生成队列',exact:true}).isEnabled(),false);
 await patch(page,unavailablePreset,{enabled:true});await row(d,unavailablePreset).waitFor();await d.getByText(/将为 1 节排队/).waitFor();
 for(const invalidation of ['disabled','deleted']){
  const invalidGate=await beforePost(`**/api/v1/books/${unavailableBook.id}/generate-batch`);
  try{const result=page.waitForResponse(r=>r.url().endsWith(`/books/${unavailableBook.id}/generate-batch`)&&r.request().method()==='POST');await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await invalidGate.arrival;if(invalidation==='disabled')await patch(page,unavailablePreset,{enabled:false});else await remove(unavailablePreset);await invalidGate.release();assert.equal((await result).status(),invalidation==='disabled'?422:404);}finally{await invalidGate.release();}
  await d.getByText('请选择可用的声音预设后统计。',{exact:true}).waitFor();assert.equal(await d.getByText(/将为 1 节排队/).count(),0);assert.equal(await d.getByRole('button',{name:'加入生成队列',exact:true}).isEnabled(),false);
  if(invalidation==='disabled'){await patch(page,unavailablePreset,{enabled:true});await row(d,unavailablePreset).waitFor();await d.getByText(/将为 1 节排队/).waitFor();}
 }
 await d.getByText('请选择可用的声音预设后统计。',{exact:true}).waitFor();assert.equal(await d.getByText(/将为 1 节排队/).count(),0);assert.equal((await api(page,'GET',`/sections/${unavailableBook.section}/audio`)).active_jobs.length,0);await row(d,f.standard).click();await d.getByText(/将为 1 节排队/).waitFor();await d.getByRole('button',{name:'关闭',exact:true}).first().click();checks.push('Unavailable selected batches settle to an actionable choice instead of permanent counting; known held 422/404 clear prior admission, and a visible healthy choice recovers.');
 // A visible explicit default deep in a long catalogue must be discovered on narrow screens.
 const deepChoices=[];for(let i=0;i<8;i++)deepChoices.push(await preset(page,f.mm,'speech-2.8-hd','Calm_Woman','滚动发现合成声音 '+i));
 for(const width of [320,390]){
  await page.setViewportSize({width,height:844});const deepBook=await structure(page,'窄屏默认发现 '+width),selected=deepChoices.at(-1);await api(page,'PUT',`/books/${deepBook.id}/tts-defaults`,{preset_id:selected.id});await page.goto(readUrl(deepBook));const opener=page.getByRole('button',{name:'本节音频面板',exact:true});await key(page,opener);await key(page,page.getByRole('dialog',{name:'本节音频',exact:true}).getByRole('button',{name:'生成本节',exact:true}));d=single();await row(d,selected).waitFor();assert.equal(await row(d,selected).getAttribute('aria-checked'),'true');
  const bounds=await row(d,selected).evaluate(n=>{const r=n.getBoundingClientRect(),body=n.closest('.body'),b=body.getBoundingClientRect();return{top:r.top,bottom:r.bottom,bodyTop:b.top,bodyBottom:b.bottom,scrollTop:body.scrollTop};});assert.ok(bounds.scrollTop>0&&bounds.top>=bounds.bodyTop-1&&bounds.bottom<=bounds.bodyBottom+1);
  await row(d,selected).focus();await page.keyboard.press('Home');assert.equal(await row(d,f.standard).evaluate(n=>n===document.activeElement),true);await page.keyboard.press('Escape');await d.waitFor({state:'hidden'});assert.equal(await opener.evaluate(n=>n===document.activeElement),true);receipts.push({kind:'deep-default-narrow-scroll-and-close-focus',width,...bounds});save();
 }
 for(const choice of deepChoices)await remove(choice);await page.setViewportSize({width:1440,height:900});
 // Normal-sheet delayed focus is owned from initiation, including later Tab or audition stop.
 await api(page,'POST','/queue/pause');
 for(const interaction of ['none','Tab','stop']){
  const target=await structure(page,'单节延迟焦点 '+interaction);d=await open(target,f.standard);await d.getByRole('checkbox',{name:'设为本书默认',exact:true}).uncheck();
  if(interaction==='stop'){await key(page,d.getByRole('button',{name:'试听：温柔女声·标准',exact:true}));await d.getByRole('button',{name:'停止试听：温柔女声·标准',exact:true}).waitFor();}
  const focusGate=await beforePost(`**/api/v1/sections/${target.section}/generate`);let admitted;
  try{const result=page.waitForResponse(r=>r.url().endsWith(`/sections/${target.section}/generate`)&&r.request().method()==='POST');await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await focusGate.arrival;
   if(interaction==='Tab')await page.keyboard.press('Tab');else if(interaction==='stop')await key(page,d.getByRole('button',{name:'停止试听：温柔女声·标准',exact:true}));
   await focusGate.release();const r=await result;assert.equal(r.status(),201);admitted=await r.json();
  }finally{await focusGate.release();}
  await d.waitFor({state:'hidden'});if(interaction==='none')await page.waitForFunction(id=>document.activeElement?.id==='audio-job-'+id,admitted.id);else{await page.waitForTimeout(400);assert.notEqual(await page.evaluate(()=>document.activeElement?.id),'audio-job-'+admitted.id);}
  receipts.push({kind:'single-initiated-focus-ownership',interaction,job:admitted.id,active:await page.evaluate(()=>({tag:document.activeElement?.tagName,id:document.activeElement?.id}))});
 }
 await api(page,'POST','/queue/resume');checks.push('Normal sheet captures delayed focus ownership before POST: no later interaction reaches the job, while genuine Tab and stopping audition suppress that handoff; modal close restoration remains active.');
 // Lost accepted responses retry the exact admitted body/key even after preset deletion.
 for(const [batchMode,malformed] of [[false,false],[false,true],[true,false]]){
  const presetValue=await preset(page,f.mm,'speech-2.8-hd','Calm_Woman',batchMode?'批量丢回包合成预设':'单节丢回包合成预设');
  const target=await structure(page,batchMode?'批量丢回包合成书':'单节丢回包合成书');d=await open(target,presetValue,batchMode);
  if(!batchMode)await d.getByRole('checkbox',{name:'设为本书默认',exact:true}).uncheck();else await d.getByText(/将为 1 节排队/).waitFor();
  const endpoint=batchMode?`/books/${target.id}/generate-batch`:`/sections/${target.section}/generate`,pattern='**/api/v1'+endpoint,wires=[];let committed;
  const handler=async route=>{const request=route.request();wires.push({body:request.postDataJSON(),key:request.headers()['idempotency-key'],version:request.headers()['x-preset-version']});const response=await route.fetch({timeout:10000});assert.equal(response.status(),201);committed=await response.json();if(malformed)await route.fulfill({response,body:JSON.stringify({id:''})});else await route.abort('failed');};
  await page.route(pattern,handler);try{await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await d.getByRole('button',{name:'重试确认入队',exact:true}).waitFor();}finally{await page.unroute(pattern,handler);}
  assert.ok(committed);if(batchMode)await d.getByText(/将为 1 节排队/).waitFor();
  await remove(presetValue);
  const replay=page.waitForResponse(r=>r.url().endsWith(endpoint)&&r.request().method()==='POST');await key(page,d.getByRole('button',{name:'重试确认入队',exact:true}));const replayed=await replay;assert.equal(replayed.status(),201);assert.deepEqual(await replayed.json(),committed);
  const request=replayed.request();assert.deepEqual(request.postDataJSON(),wires[0].body);assert.equal(request.headers()['idempotency-key'],wires[0].key);assert.equal(request.headers()['x-preset-version'],wires[0].version);await d.waitFor({state:'hidden'});
  receipts.push({kind:batchMode?'lost-batch-response':malformed?'malformed-single-success':'lost-single-response',original:wires[0],replayStatus:201,committed});save();
 }
 checks.push('Single and batch recover a committed but dropped 201 after preset deletion with the original body, key and version; batch retry retains its admitted summary.');
 // Pending catalogue reads cannot continue old-section work after in-app history navigation.
 const nav=await structure(page,'导航围栏合成书');await page.goto(origin+`/books/${nav.id}`);await page.locator(`a[href$="/sections/${nav.section}"]`).first().click();
 await page.getByRole('button',{name:'生成本节',exact:true}).click();await single().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();await row(single(),f.standard).click();
 const held=await hold(page,'**/api/v1/tts/presets');let posts=0;const listener=request=>{if(request.method()==='POST'&&request.url().endsWith(`/sections/${nav.section}/generate`))posts++;};page.on('request',listener);
 try{await key(page,single().getByRole('button',{name:'加入生成队列',exact:true}));await held.arrival;await page.goBack();await single().waitFor({state:'hidden'});await held.release();await page.waitForTimeout(200);assert.equal(posts,0);}finally{page.off('request',listener);await held.release();}
 checks.push('An in-app history navigation during a held single preflight sends no old-section generation POST.');
 // Default persistence failure keeps the known job and frozen choice, without generating twice.
 const defaultsBook=await structure(page,'默认保存重试合成书');d=await open(defaultsBook,f.standard);let generated=0;
 const count=request=>{if(request.method()==='POST'&&request.url().endsWith(`/sections/${defaultsBook.section}/generate`))generated++;};page.on('request',count);
 const defaultsPattern=`**/api/v1/books/${defaultsBook.id}/tts-defaults`,fail=route=>route.request().method()==='PUT'?route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成保存失败'}})}):route.continue();
 await page.route(defaultsPattern,fail);try{await key(page,d.getByRole('button',{name:'加入生成队列',exact:true}));await d.getByText(/已加入队列，本书默认声音未保存/).waitFor();}finally{await page.unroute(defaultsPattern,fail);}
 await d.getByRole('checkbox',{name:'设为本书默认',exact:true}).uncheck();await key(page,d.getByRole('button',{name:'继续',exact:true}));await d.waitFor({state:'hidden'});page.off('request',count);assert.equal(generated,1);
 checks.push('A failed default save retains its known job and supports continuation without a second generation.');
 // Deletion and disabled defaults have distinct scoped responses; neither silently authorizes a fallback quick action.
 const chosen=await preset(page,f.mm,'speech-2.8-hd','Calm_Woman','删除默认合成预设'),deleted=await structure(page,'删除默认合成书');await api(page,'PUT',`/books/${deleted.id}/tts-defaults`,{preset_id:chosen.id});await remove(chosen);
 const fallback=await api(page,'GET',`/books/${deleted.id}/tts-defaults`);assert.equal(fallback.is_explicit,false);assert.equal(fallback.preset_id,null);assert.equal(fallback.effective_preset_id,f.standard.id);
 await page.goto(readUrl(deleted));await key(page,page.getByRole('button',{name:'生成本节音频',exact:true}));await single().getByRole('radiogroup',{name:'选择声音',exact:true}).waitFor();assert.equal(await row(single(),f.standard).getAttribute('aria-checked'),'true');await single().getByRole('button',{name:'关闭',exact:true}).first().click();
 checks.push('Deleting an explicit default releases it to a sheet-only site fallback; the reader opens confirmation instead of automatically enqueueing.');
 // A confirmed old-section POST may finish, but cannot begin a default write after an SPA history move.
 const departed=await structure(page,'已受理导航围栏合成书');await page.goto(origin+`/books/${departed.id}`);await page.locator(`a[href$="/sections/${departed.section}"]`).first().click();await page.getByRole('button',{name:'生成本节',exact:true}).click();await single().getByRole('radiogroup',{name:'选择声音'}).waitFor();await row(single(),f.standard).click();
 const accepted=await hold(page,`**/api/v1/sections/${departed.section}/generate`,'POST');let defaultsWrites=0;const observe=request=>{if(request.method()==='PUT'&&request.url().endsWith(`/books/${departed.id}/tts-defaults`))defaultsWrites++;};page.on('request',observe);
 try{await key(page,single().getByRole('button',{name:'加入生成队列',exact:true}));await accepted.arrival;await page.goBack();await single().waitFor({state:'hidden'});await accepted.release();await page.waitForTimeout(200);assert.equal(defaultsWrites,0);assert.equal((await api(page,'GET',`/books/${departed.id}/tts-defaults`)).is_explicit,false);}finally{page.off('request',observe);await accepted.release();}
 checks.push('A held accepted single POST released after SPA history navigation cannot issue an old-book default PUT.');
 // Re-reading an explicitly changed default cannot silently generate the new configuration.
 const quickBook=await structure(page,'快捷默认更换合成书');await api(page,'PUT',`/books/${quickBook.id}/tts-defaults`,{preset_id:f.standard.id});await page.goto(readUrl(quickBook));await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).waitFor();
 const defaultGate=await beforePost(`**/api/v1/books/${quickBook.id}/tts-defaults`,'GET');let quickPosts=0;const observeQuick=request=>{if(request.method()==='POST'&&request.url().endsWith(`/sections/${quickBook.section}/generate`))quickPosts++;};page.on('request',observeQuick);
 try{await key(page,page.getByRole('button',{name:'用本书默认声音生成',exact:true}));await defaultGate.arrival;await api(page,'PUT',`/books/${quickBook.id}/tts-defaults`,{preset_id:f.slow.id});await defaultGate.release();await single().getByRole('radiogroup',{name:'选择声音'}).waitFor();assert.equal(quickPosts,0);assert.equal(await row(single(),f.slow).getAttribute('aria-checked'),'true');await single().getByRole('button',{name:'关闭',exact:true}).first().click();}finally{page.off('request',observeQuick);await defaultGate.release();}
 checks.push('A held quick-default read that observes A changed to B opens the B-preselected confirmation and sends no generation POST.');
 // Quick replay survives a live-default refresh, removal, and arrival of playable audio.
 const recoverPreset=await preset(page,f.mm,'speech-2.8-hd','Calm_Woman','快捷丢回包合成预设');
 const recoverBook=await structure(page,'快捷丢回包合成书');await api(page,'PUT',`/books/${recoverBook.id}/tts-defaults`,{preset_id:recoverPreset.id});await api(page,'POST','/queue/pause');
 await page.goto(readUrl(recoverBook));const quickButton=page.getByRole('button',{name:'用本书默认声音生成',exact:true});await quickButton.waitFor();
 const recoverEndpoint=`/sections/${recoverBook.section}/generate`,recoverPattern='**/api/v1'+recoverEndpoint;let original,wire;
 const drop=async route=>{wire={body:route.request().postDataJSON(),key:route.request().headers()['idempotency-key'],version:route.request().headers()['x-preset-version']};const r=await route.fetch({timeout:10000});assert.equal(r.status(),201);original=await r.json();await route.abort('failed');};
 await page.route(recoverPattern,drop);try{await key(page,quickButton);await page.getByRole('button',{name:'重试确认入队',exact:true}).first().waitFor();}finally{await page.unroute(recoverPattern,drop);}
 await remove(recoverPreset);await page.getByRole('button',{name:'重新读取',exact:true}).first().click();await page.getByRole('button',{name:'重试确认入队',exact:true}).first().waitFor();
 await api(page,'POST','/queue/resume');await done(page,original.id);await page.getByRole('button',{name:/播放本节|从 .*继续/}).first().waitFor({timeout:15000});
 const recovered=page.waitForResponse(r=>r.url().endsWith(recoverEndpoint)&&r.request().method()==='POST');await key(page,page.getByRole('button',{name:'重试确认入队',exact:true}).first());const rr=await recovered;assert.equal(rr.status(),201);assert.deepEqual(await rr.json(),original);assert.deepEqual(rr.request().postDataJSON(),wire.body);assert.equal(rr.request().headers()['idempotency-key'],wire.key);assert.equal(rr.request().headers()['x-preset-version'],wire.version);
 receipts.push({kind:'quick-lost201-refresh-removal-playback-replay',wire,job:original.id,status:201});checks.push('Quick recovery remains independently reachable after defaults reread/removal and completed audio; it replays the original admitted body, key and version.');
 // Actual fetch aborts on SPA navigation during either quick freshness read or POST.
 for(const method of ['GET','POST']){
  const navQuick=await structure(page,'快捷导航取消 '+method);await api(page,'PUT',`/books/${navQuick.id}/tts-defaults`,{preset_id:f.standard.id});
  await page.goto(origin+`/books/${navQuick.id}`);await page.locator(`a[href$="/sections/${navQuick.section}"]`).first().click();await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).waitFor();
  const path=method==='GET'?`/books/${navQuick.id}/tts-defaults`:`/sections/${navQuick.section}/generate`,g=await beforePost('**/api/v1'+path,method);
  try{await key(page,page.getByRole('button',{name:'用本书默认声音生成',exact:true}));await g.arrival;const aborted=page.waitForEvent('requestfailed',r=>r===g.request);await page.goBack();const failed=await aborted;assert.match(failed.failure().errorText,/ERR_ABORTED/);await g.release();assert.equal((await api(page,'GET',`/sections/${navQuick.section}/audio`)).active_jobs.length,0);receipts.push({kind:'quick-navigation-abort',method,failure:failed.failure().errorText});}finally{await g.release();}
 }
 checks.push('Quick GET and POST use genuine AbortSignals during SPA navigation and leave no admitted old-section job.');
 // A quick write rejected by the version fence remains a no-write and recovers from fresh defaults.
 const qp=await preset(page,f.mm,'speech-2.8-hd','Calm_Woman','快捷版本确认合成预设'),qb=await structure(page,'快捷版本确认合成书');await api(page,'PUT',`/books/${qb.id}/tts-defaults`,{preset_id:qp.id});await page.goto(readUrl(qb));await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).waitFor();const qgate=await beforePost(`**/api/v1/sections/${qb.section}/generate`);
 try{const result=page.waitForResponse(r=>r.url().endsWith(`/sections/${qb.section}/generate`)&&r.request().method()==='POST');await key(page,page.getByRole('button',{name:'用本书默认声音生成',exact:true}));await qgate.arrival;await patch(page,qp,{options:{speed:.9}});const refreshed=page.waitForResponse(r=>r.url().endsWith(`/books/${qb.id}/tts-defaults`)&&r.request().method()==='GET');await qgate.release();assert.equal((await result).status(),412);await refreshed;assert.equal((await api(page,'GET',`/sections/${qb.section}/audio`)).active_jobs.length,0);}finally{await qgate.release();}
 const freshQuick=page.waitForResponse(r=>r.url().endsWith(`/sections/${qb.section}/generate`)&&r.request().method()==='POST');await until(page,()=>page.getByRole('button',{name:'用本书默认声音生成',exact:true}).isEnabled(),Boolean);await key(page,page.getByRole('button',{name:'用本书默认声音生成',exact:true}));const qr=await freshQuick;assert.equal(qr.status(),201);assert.equal((await qr.json()).options.speed,.9);await remove(qp);checks.push('Quick 412 writes nothing, rereads the explicit default and admits only the subsequently confirmed current configuration.');
 await remove(p);
 fs.writeFileSync(path.join(process.env.EVIDENCE_DIR,'admission-races.json'),JSON.stringify({checks,receipts},null,2));save();
};
