const assert=require('node:assert/strict'),fs=require('node:fs');
const {api,login,mock,until,origin,out}=require('./tts-09-support.cjs');
module.exports=async({page,fixture,models,providers,check})=>{
 const context=await page.context().browser().newContext({ignoreHTTPSErrors:true,viewport:{width:1440,height:900}}),admin=await context.newPage();
 const model=models[0],provider=providers[0],records=[],catalog='**/api/v1/tts/models',post='**/api/v1/tts/demos';
 const sheet=page.getByRole('dialog',{name:'生成本节音频',exact:true}),row=sheet.locator(`[data-model="${model.id}"]`),modelButton=row.locator('.p0-demo');
 const voiceButton=sheet.locator('.p0-voices .p0-choice').filter({hasText:'模型默认'}).locator('.p0-demo'),audio=page.locator('audio[data-preview-audio]');
 const read=async()=>(await api(page,'GET',`/admin/tts/providers/${provider.id}/models`)).items.find(m=>m.id===model.id);
 const flush=()=>page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
 const save=()=>fs.writeFileSync(`${out}/generation-races.json`,JSON.stringify(records,null,2));
 let adminRow;
 async function regenerate(){const response=admin.waitForResponse(r=>r.request().method()==='POST'&&r.url().endsWith(`/models/${model.id}/demo/regenerate`));await adminRow.getByRole('button',{name:`模型操作：${model.display_name}`,exact:true}).click();await adminRow.getByRole('menuitem',{name:'重新生成试听',exact:true}).click();const r=await response;assert.equal(r.status(),202);return r.json();}
 async function open(title){const f=await fixture(title);await page.goto(f.url);await page.getByRole('button',{name:'生成本节音频',exact:true}).click();await row.click();await voiceButton.waitFor();return f;}
 async function readyCatalog(id,status='ready'){
  for(let i=0;i<2;i++){let found=false;while(!found){const response=await page.waitForResponse(r=>r.request().method()==='GET'&&new URL(r.url()).pathname==='/api/v1/tts/models');const v=await response.json();const clip=v.items.find(m=>m.model_id===model.id)?.model_demo;found=clip?.id===id&&clip.status===status;}}
  await flush();
 }
 async function failPlayback(button,clip){const pattern='**'+clip.file_url;await page.route(pattern,r=>r.abort('failed'));await button.click();await until(page,()=>button.getAttribute('aria-label'),s=>s.includes('点击重试'));await page.unroute(pattern);}
 // Holds real response bytes, with a deadline and unconditional release on failure.
 async function held(pattern,accept,run,mode='success'){
  const captures=[];let release;const gate=new Promise(r=>{release=r;});
  const handler=async route=>{const response=await route.fetch(),body=await response.json();if(!accept(route.request(),body))return route.fulfill({response,json:body});const order=captures.push({body,status:response.status()});await gate;try{if(mode==='reject'||mode==='mixed'&&order%2===0)await route.fulfill({status:503,json:{error:{code:'UNAVAILABLE',message:'合成延迟失败'}}});else await route.fulfill({response,json:body});}catch{/* A retired pending poll may already have been aborted by its control. */}};
  await page.route(pattern,handler);const timer=setTimeout(release,90000);
  try{return await run({captures,release,received:()=>until(page,async()=>captures.length,n=>n>0,15000)});}finally{clearTimeout(timer);release();await page.unroute(pattern,handler);}
 }
 try{
  await login(admin);await admin.locator('.library-toolbar').waitFor();await admin.goto(`${origin}/admin/providers/${provider.id}`);
  adminRow=admin.locator('.provider-models tr').filter({has:admin.getByRole('button',{name:`模型操作：${model.display_name}`,exact:true})});await adminRow.waitFor();
  for(const kind of ['model','voice'])for(const mode of ['success','reject']){
   await mock(page,'minimax');const original=(await read()).model_demo;await open(`合成迟到${kind}${mode}`);
   const button=kind==='model'?modelButton:voiceButton;await failPlayback(button,original);
   let obsolete=0;const observe=r=>{if(r.url().endsWith(original.file_url))obsolete++;};
   await held(post,(request,body)=>request.postDataJSON()?.model_id===model.id,async gate=>{
    await button.click();await gate.received();assert.equal(gate.captures[0].body.id,original.id);
    const replacement=await regenerate();assert.notEqual(replacement.id,original.id);
    await until(page,read,m=>m.model_demo?.id===replacement.id&&m.model_demo.status==='ready');await readyCatalog(replacement.id);
    const obsoleteFileStatus=(await page.request.get(origin+original.file_url)).status();assert.equal(obsoleteFileStatus,404);
    assert.doesNotMatch(await button.getAttribute('aria-label'),/生成中|点击重试/);
    let newerSource;
    if(mode==='reject'){const newer=sheet.locator(`[data-model="${models[1].id}"] .p0-demo`);await newer.click();await until(page,()=>newer.getAttribute('aria-label'),s=>s.startsWith('停止试听'));await audio.evaluate(a=>{a.loop=true;});newerSource=await audio.getAttribute('src');}
    page.on('request',observe);gate.release();await flush();await flush();
    assert.equal(obsolete,0);assert.doesNotMatch(await button.getAttribute('aria-label'),/点击重试/);assert.equal(await sheet.locator('.p0-banner').count(),0);
    if(newerSource){assert.equal(await audio.getAttribute('src'),newerSource);assert.equal(await audio.evaluate(a=>a.paused),false);await sheet.locator(`[data-model="${models[1].id}"] .p0-demo`).click();}
    else{await button.click();await until(page,()=>button.getAttribute('aria-label'),s=>s.startsWith('停止试听'));assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${replacement.id}/file`);await button.click();}
    page.off('request',observe);records.push({kind,mode,old:original.id,replacement:replacement.id,obsoleteFileStatus,obsoleteRequests:obsolete,newerOwnerPreserved:!!newerSource});save();
   },mode);
   await page.keyboard.press('Escape');check(`Generate ${kind} ignores late Retry ${mode==='success'?'ready POST':'POST failure'} after two replacement catalog snapshots.`);
  }

  // Reverse arrival: a genuine new cached retry completes before an old catalog.
  await mock(page,'minimax');const before=(await read()).model_demo;await open('合成反向到达');await failPlayback(modelButton,before);
  await held(catalog,(_request,body)=>body.items.find(m=>m.model_id===model.id)?.model_demo?.id===before.id,async gate=>{
   await gate.received();const replacement=await regenerate();await until(page,read,m=>m.model_demo?.id===replacement.id&&m.model_demo.status==='ready');
   await modelButton.click();await until(page,()=>modelButton.getAttribute('aria-label'),s=>s.startsWith('停止试听'));await audio.evaluate(a=>{a.loop=true;});assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${replacement.id}/file`);
   gate.release();await flush();assert.equal(await audio.evaluate(a=>a.paused),false);assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${replacement.id}/file`);
   await readyCatalog(replacement.id);assert.equal(await audio.evaluate(a=>a.paused),false);assert.match(await modelButton.getAttribute('aria-label'),/^停止试听/);
   await modelButton.click();records.push({kind:'reverse catalog arrival',old:before.id,replacement:replacement.id,ownedPlaybackPreserved:true});save();
  });
  await page.keyboard.press('Escape');check('A real requested playable replacement survives an older catalog response and repeated matching catalog snapshots.');

  // The old native play promise is still waiting for bytes when its catalog
  // generation is retired; its later failure cannot mark a newer owner failed.
  const playingBefore=(await read()).model_demo;await open('合成迟到播放失败');
  let releaseFile,seenFile=false;const fileGate=new Promise(r=>{releaseFile=r;});const filePattern='**'+playingBefore.file_url;
  await page.route(filePattern,async route=>{await route.fetch();seenFile=true;await fileGate;try{await route.fulfill({status:503,body:'synthetic obsolete media failure'});}catch{/* Retiring the old source aborts its media request. */}});
  const fileDeadline=setTimeout(()=>releaseFile(),30000);
  try{
   await modelButton.click();await until(page,async()=>seenFile,Boolean,15000);
   const replacement=await regenerate();await until(page,read,m=>m.model_demo?.id===replacement.id&&m.model_demo.status==='ready');await readyCatalog(replacement.id);
   const newer=sheet.locator(`[data-model="${models[1].id}"] .p0-demo`);await newer.click();await until(page,()=>newer.getAttribute('aria-label'),s=>s.startsWith('停止试听'));await audio.evaluate(a=>{a.loop=true;});const source=await audio.getAttribute('src');
   releaseFile();await flush();assert.equal(await audio.getAttribute('src'),source);assert.equal(await audio.evaluate(a=>a.paused),false);assert.match(await newer.getAttribute('aria-label'),/^停止试听/);assert.equal(await sheet.locator('.p0-banner').count(),0);await newer.click();
   records.push({kind:'obsolete native play failure',old:playingBefore.id,replacement:replacement.id,newerSource:source,newerOwnerPreserved:true});save();
  }finally{clearTimeout(fileDeadline);releaseFile();await page.unroute(filePattern);}
  await page.keyboard.press('Escape');check('An obsolete native play failure cannot overwrite a newer catalog or newer preview owner.');

  // Both model and default-voice controls have pending GETs. Terminal catalog
  // failure must beat their delayed pending bodies, preserving the exact reason.
  await mock(page,'minimax',{fail_next:[{kind:'bad_audio',times:3}]});const pending=await regenerate();
  await held(`**/api/v1/tts/demos/${pending.id}`,(_request,body)=>body.id===pending.id,async gate=>{
   await open('合成失败代际');await gate.received();await until(page,async()=>gate.captures.length,n=>n>=2,15000);
   const failed=(await until(page,read,m=>m.model_demo?.id===pending.id&&m.model_demo.status==='failed',100000)).model_demo;await readyCatalog(failed.id,'failed');
   gate.release();await flush();
   for(const button of [modelButton,voiceButton]){assert.match(await button.getAttribute('aria-label'),/点击重试/);assert.equal(await button.getAttribute('title'),failed.error_message);assert.equal(await button.getAttribute('aria-busy'),'false');}
   await mock(page,'minimax');const request=page.waitForResponse(r=>r.request().method()==='POST'&&new URL(r.url()).pathname==='/api/v1/tts/demos');await voiceButton.click();const response=await request;assert.equal(response.status(),202);const fresh=await response.json();assert.notEqual(fresh.id,failed.id);
   await until(page,()=>voiceButton.getAttribute('aria-busy'),s=>s==='false');assert.doesNotMatch(await voiceButton.getAttribute('aria-label'),/点击重试/);
   await voiceButton.click();await until(page,()=>voiceButton.getAttribute('aria-label'),s=>s.startsWith('停止试听'));assert.equal(await audio.getAttribute('src'),fresh.file_url??`/api/v1/tts/demos/${fresh.id}/file`);await voiceButton.click();
   records.push({kind:'late model and voice polls after failed catalog',failed:failed.id,reason:failed.error_message,polls:gate.captures.length,fresh:fresh.id,freshPendingProgressed:true});save();
  },'mixed');
  await page.keyboard.press('Escape');check('Terminal catalog failure beats late model/voice polls; a fresh real voice generation still progresses from pending to playable.');
  // A failure accepted before a later authoritative generation must also clear,
  // without giving this control permission to clear another owner's notices.
  const noticeBefore=(await read()).model_demo;await open('合成旧失败提示');await readyCatalog(noticeBefore.id);await failPlayback(voiceButton,noticeBefore);
  await held(post,request=>request.postDataJSON()?.model_id===model.id,async gate=>{
   await voiceButton.click();await gate.received();gate.release();await sheet.locator('.p0-banner').waitFor();
   const replacement=await regenerate();await until(page,read,m=>m.model_demo?.id===replacement.id&&m.model_demo.status==='ready');await readyCatalog(replacement.id);
   assert.equal(await sheet.locator('.p0-banner').count(),0);assert.doesNotMatch(await voiceButton.getAttribute('aria-label'),/点击重试/);
   records.push({kind:'retired owned failure notice',old:noticeBefore.id,replacement:replacement.id,noticeCleared:true});save();
  },'reject');
  await page.keyboard.press('Escape');check('A newer authoritative clip clears only its control’s superseded failure notice.');
  model.model_demo=(await read()).model_demo;
 }finally{await mock(page,'minimax');await context.close();}
};
