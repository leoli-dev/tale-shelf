const assert=require('node:assert/strict'),fs=require('node:fs');
const {api,login,mock,until,origin,out}=require('./tts-09-support.cjs');
module.exports=async({page,fixture,models,providers,check})=>{
 const model=models[0],provider=providers[0],records=[];
 const context=await page.context().browser().newContext({ignoreHTTPSErrors:true}),admin=await context.newPage();
 const sheet=page.getByRole('dialog',{name:'生成本节音频',exact:true}),row=sheet.locator(`[data-model="${model.id}"]`),modelButton=row.locator('.p0-demo');
 const voiceButton=sheet.locator('.p0-voices .p0-choice').filter({hasText:'模型默认'}).locator('.p0-demo'),audio=page.locator('audio[data-preview-audio]');
 const save=()=>fs.writeFileSync(`${out}/catalog-order.json`,JSON.stringify(records,null,2));
 const flush=()=>page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
 const read=async()=>(await api(page,'GET',`/admin/tts/providers/${provider.id}/models`)).items.find(m=>m.id===model.id);
 async function open(title){const f=await fixture(title);await page.goto(f.url);await page.getByRole('button',{name:'生成本节音频',exact:true}).click();await row.click();await voiceButton.waitFor();}
 let adminRow;
 async function regenerate(){const pending=admin.waitForResponse(r=>r.request().method()==='POST'&&r.url().endsWith(`/models/${model.id}/demo/regenerate`));await adminRow.getByRole('button',{name:`模型操作：${model.display_name}`,exact:true}).click();await adminRow.getByRole('menuitem',{name:'重新生成试听',exact:true}).click();const response=await pending;assert.equal(response.status(),202);return response.json();}
 async function catalogReady(id){for(let i=0;i<2;i++){let found=false;while(!found){const response=await page.waitForResponse(r=>r.request().method()==='GET'&&new URL(r.url()).pathname==='/api/v1/tts/models');const value=await response.json();found=value.items.some(m=>m.model_id===model.id&&m.model_demo?.id===id&&m.model_demo.status==='ready');}}await flush();}
 try{
  await login(admin);await admin.locator('.library-toolbar').waitFor();await admin.goto(`${origin}/admin/providers/${provider.id}`);
  adminRow=admin.locator('.provider-models tr').filter({has:admin.getByRole('button',{name:`模型操作：${model.display_name}`,exact:true})});await adminRow.waitFor();

  // The transport fails, not the demo job. Retry must accept this same ID pending.
  await mock(page,'minimax',{latency_ms:20000});await open('合成临时读取失败');
  const inventory=(await api(page,'GET',`/tts/models/${model.id}/voices`)).items;
  const voice=inventory.find(v=>v.voice_key!==model.default_voice_key&&v.voice_key!=='旁白_温柔');assert.ok(voice);
  const button=sheet.getByRole('button',{name:`试听：${model.display_name} · ${voice.display_name}`,exact:true});
  let transient=false,pollRequests=0,retryHeld=false,pollsDuringRetry=0,releaseRetry,heldRetry=null;const polls='**/api/v1/tts/demos/*',post='**/api/v1/tts/demos',retryGate=new Promise(r=>{releaseRetry=r;});
  const handler=async route=>{pollRequests++;if(!transient||retryHeld){const response=await route.fetch(),clip=await response.json();assert.equal(clip.status,'pending');if(retryHeld)pollsDuringRetry++;transient=true;return route.fulfill({status:503,json:{error:{code:'UNAVAILABLE',message:'合成临时读取失败'}}});}return route.continue();};
  const postHandler=async route=>{const response=await route.fetch(),body=await response.json();heldRetry={status:response.status(),body};retryHeld=true;await retryGate;retryHeld=false;await route.fulfill({response,json:body});};
  const retryDeadline=setTimeout(()=>releaseRetry(),30000);
  await page.route(polls,handler);
  try{
   const first=page.waitForResponse(r=>r.request().method()==='POST'&&new URL(r.url()).pathname==='/api/v1/tts/demos');await button.click();const created=await first;assert.equal(created.status(),202);const pending=await created.json();
   const retry=sheet.getByRole('button',{name:`试听生成失败，点击重试：${model.display_name} · ${voice.display_name}`,exact:true});await retry.waitFor();assert.equal(await retry.isEnabled(),true);
   await page.route(post,postHandler);const second=page.waitForResponse(r=>r.request().method()==='POST'&&new URL(r.url()).pathname==='/api/v1/tts/demos');await retry.click();await until(page,async()=>heldRetry,Boolean);assert.equal(heldRetry.status,200);assert.equal(heldRetry.body.id,pending.id);assert.equal(heldRetry.body.status,'pending');
   // More than two status intervals: on the regression, the new GET receives
   // another 503 while the real same-ID pending POST is still held.
   await page.evaluate(()=>new Promise(r=>setTimeout(r,4500)));assert.equal(retryHeld,true);assert.equal(pollsDuringRetry,0);assert.equal(pollRequests,1);releaseRetry();const response=await second,coalesced=await response.json();assert.equal(response.status(),200);assert.equal(coalesced.id,pending.id);assert.equal(coalesced.status,'pending');
   await until(page,()=>sheet.getByRole('button',{name:`试听：${model.display_name} · ${voice.display_name}`,exact:true}).count(),n=>n===1,60000);
   assert.ok(pollRequests>=2);await button.click();await until(page,()=>audio.evaluate(a=>!a.paused),Boolean);assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${pending.id}/file`);await sheet.getByRole('button',{name:`停止试听：${model.display_name} · ${voice.display_name}`,exact:true}).click();
   records.push({kind:'transient nondefault poll failure',id:pending.id,retryStatus:response.status(),retryClipStatus:coalesced.status,retryHeldMs:4500,pollsDuringRetry,pollRequests,playable:true});save();
  }finally{clearTimeout(retryDeadline);releaseRetry();await page.unroute(post,postHandler);await page.unroute(polls,handler);await mock(page,'minimax');}
  await page.keyboard.press('Escape');check('A nondefault voice recovers from GET 503 via held same-ID 200 pending Retry; no status GET overlaps its POST and polling restarts.');

  // The matching model/default-voice controls can already have two GETs in
  // flight. The other control's older 503 must not poison a successful Retry.
  await mock(page,'minimax',{latency_ms:20000});const overlapping=await regenerate();
  let reads=0,oldRead=false,oldDelivered=false,oldAborted=false,releaseOld;const oldGate=new Promise(r=>{releaseOld=r;}),oldPattern=`**/api/v1/tts/demos/${overlapping.id}`;
  const oldFailed=request=>{if(request.method()==='GET'&&request.url().endsWith(`/tts/demos/${overlapping.id}`)&&request.failure()?.errorText.includes('ERR_ABORTED'))oldAborted=true;};page.on('requestfailed',oldFailed);
  const oldHandler=async route=>{const order=++reads;if(order>2)return route.continue();const response=await route.fetch(),body=await response.json();assert.equal(body.status,'pending');if(order===2){oldRead=true;await oldGate;}await route.fulfill({status:503,json:{error:{code:'UNAVAILABLE',message:'合成重试前读取失败'}}});if(order===2)oldDelivered=true;};
  await page.route(oldPattern,oldHandler);const oldDeadline=setTimeout(()=>releaseOld(),30000);
  try{
   await open('合成重试前旧读取');await until(page,async()=>oldRead,Boolean);
   const failed=sheet.getByRole('button',{name:/^试听生成失败，点击重试：/}).first();await failed.waitFor();const label=(await failed.getAttribute('aria-label')).replace('试听生成失败，点击重试：','');
   const post=page.waitForResponse(r=>r.request().method()==='POST'&&new URL(r.url()).pathname==='/api/v1/tts/demos');await failed.click();const response=await post,body=await response.json();assert.equal(response.status(),200);assert.equal(body.id,overlapping.id);assert.equal(body.status,'pending');
   releaseOld();await until(page,async()=>oldDelivered,Boolean);await flush();assert.equal(await sheet.getByRole('button',{name:`试听生成失败，点击重试：${label}`,exact:true}).count(),0);
   const ready=sheet.getByRole('button',{name:`试听：${label}`,exact:true});await ready.waitFor({timeout:60000});assert.ok(reads>2);await ready.click();await until(page,()=>audio.evaluate(a=>!a.paused),Boolean);assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${overlapping.id}/file`);await sheet.getByRole('button',{name:`停止试听：${label}`,exact:true}).click();
   records.push({kind:'in-flight pre-Retry status failure',id:overlapping.id,retryStatus:response.status(),retryClipStatus:body.status,oldFailureDelivered:oldDelivered&&!oldAborted,oldReadAborted:oldAborted,reads,playable:true});save();
  }finally{clearTimeout(oldDeadline);releaseOld();await page.unroute(oldPattern,oldHandler);page.off('requestfailed',oldFailed);await mock(page,'minimax');}
  await page.keyboard.press('Escape');check('An in-flight pre-Retry model/voice status failure cannot poison a successful same-ID pending Retry or stall polling.');

  for(const kind of ['model','voice']){
   await open(`合成迟到目录B到C${kind}`);const actor=kind==='model'?modelButton:voiceButton;
   const a=(await read()).model_demo,oldFile='**'+a.file_url;
   await page.route(oldFile,r=>r.abort('failed'));await actor.click();await until(page,()=>actor.getAttribute('aria-label'),s=>s.includes('点击重试'));await page.unroute(oldFile);
   let readyB,release,captured=null,firstRead=true,delivered=false;
   const serverReady=new Promise(r=>{readyB=r;}),gate=new Promise(r=>{release=r;});
   const catalog='**/api/v1/tts/models';
   const catalogHandler=async route=>{if(!firstRead)return route.continue();firstRead=false;await serverReady;const response=await route.fetch();captured=await response.json();await gate;await route.fulfill({response,json:captured});delivered=true;};
   await page.route(catalog,catalogHandler);const deadline=setTimeout(()=>{readyB();release();},45000);
   let staleFiles=0,b;
   const observe=request=>{if(b&&request.url().endsWith(`/tts/demos/${b.id}/file`))staleFiles++;};
   try{
    b=await regenerate();await until(page,read,m=>m.model_demo?.id===b.id&&m.model_demo.status==='ready');readyB();await until(page,async()=>captured,Boolean,15000);
    assert.ok(captured.items.some(m=>m.model_id===model.id&&m.model_demo?.id===b.id&&m.model_demo.status==='ready'));
    const c=await regenerate();assert.notEqual(c.id,b.id);await until(page,read,m=>m.model_demo?.id===c.id&&m.model_demo.status==='ready');
    const post=page.waitForResponse(r=>r.request().method()==='POST'&&new URL(r.url()).pathname==='/api/v1/tts/demos');await actor.click();const result=await post,owned=await result.json();assert.equal(result.status(),200);assert.equal(owned.id,c.id);
    await until(page,()=>actor.getAttribute('aria-label'),s=>s.startsWith('停止试听'));await audio.evaluate(a=>{a.loop=true;});assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${c.id}/file`);
    page.on('request',observe);release();await until(page,async()=>delivered,Boolean);await flush();
    for(const control of [modelButton,voiceButton])assert.match(await control.getAttribute('aria-label'),/^停止试听/);
    assert.equal(await audio.evaluate(a=>a.paused),false);assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${c.id}/file`);assert.equal(staleFiles,0);
    await catalogReady(c.id);assert.equal(await audio.evaluate(a=>a.paused),false);assert.equal(staleFiles,0);await actor.click();
    await actor.click();await until(page,()=>actor.getAttribute('aria-label'),s=>s.startsWith('停止试听'));assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${c.id}/file`);await actor.click();
    // A genuinely later generation must still converge after ignoring old B.
    const d=await regenerate();await until(page,read,m=>m.model_demo?.id===d.id&&m.model_demo.status==='ready');await catalogReady(d.id);await actor.click();await until(page,()=>actor.getAttribute('aria-label'),s=>s.startsWith('停止试听'));assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${d.id}/file`);await actor.click();
    assert.equal(staleFiles,0);records.push({kind:`held B after owned C ${kind}`,a:a.id,b:b.id,c:c.id,later:d.id,staleFiles,bothControlsPreserved:true,laterReplacementPlayable:true});save();
   }finally{clearTimeout(deadline);readyB();release();await page.unroute(catalog,catalogHandler);page.off('request',observe);}
   await page.keyboard.press('Escape');check(`A pre-Retry B catalog cannot replace owned C for ${kind} or default voice; fresh C and a later replacement remain playable.`);
  }
  model.model_demo=(await read()).model_demo;
 }finally{await mock(page,'minimax');await context.close();}
};
