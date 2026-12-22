const assert=require('node:assert/strict'),fs=require('node:fs');
const {api,mock,until,out}=require('./tts-09-support.cjs');
module.exports=async({page,fixture,models,check})=>{
 const model=models[0],records=[],sheet=page.getByRole('dialog',{name:'生成本节音频',exact:true});
 const row=sheet.locator(`[data-model="${model.id}"]`),modelButton=row.locator('.p0-demo'),voiceButton=sheet.locator('.p0-voices .p0-choice').filter({hasText:'模型默认'}).locator('.p0-demo'),audio=page.locator('audio[data-preview-audio]');
 const save=()=>fs.writeFileSync(`${out}/shared-retry.json`,JSON.stringify(records,null,2));
 const flush=()=>page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
 for(const mode of ['success','failure','unmount']){
  await mock(page,'minimax',{latency_ms:20000});const pending=await api(page,'POST',`/admin/tts/models/${model.id}/demo/regenerate`);assert.equal(pending.status,'pending');
  const f=await fixture(`合成共享重试${mode}`),status=`**/api/v1/tts/demos/${pending.id}`,post='**/api/v1/tts/demos',voices=`**/api/v1/tts/models/${model.id}/voices*`;
  let reads=0,during=0,held=false,captured=null,release,delivered=false,aborted=false,voiceHandlers=0;const gate=new Promise(r=>{release=r;}),abandonedVoices=[];
  const voiceHandler=async route=>{voiceHandlers++;try{await new Promise(r=>setTimeout(r,1100));await route.continue();}catch(error){if(!error.message.includes('Route is already handled'))throw error;const failure=await until(page,async()=>route.request().failure(),Boolean,2000).catch(()=>null);if(!failure?.errorText.includes('ERR_ABORTED'))throw error;abandonedVoices.push(failure.errorText);}finally{voiceHandlers--;}};
  const statusHandler=async route=>{const number=++reads;if(number<=(mode==='unmount'?2:1)||held){const response=await route.fetch(),body=await response.json();assert.equal(body.status,'pending');if(held)during++;return route.fulfill({status:503,json:{error:{code:'UNAVAILABLE',message:'合成共享读取失败'}}});}return route.continue();};
  const postHandler=async route=>{const response=await route.fetch(),body=await response.json();captured={http:response.status(),id:body.id,status:body.status};assert.deepEqual(captured,{http:200,id:pending.id,status:'pending'});held=true;await gate;held=false;try{if(mode==='failure')await route.fulfill({status:503,json:{error:{code:'UNAVAILABLE',message:'合成共享重试失败'}}});else await route.fulfill({response,json:body});}catch(e){if(mode!=='unmount'||!e.message.includes('Route is already handled')||!route.request().failure()?.errorText.includes('ERR_ABORTED'))throw e;}delivered=true;};
  const failed=request=>{if(request.method()==='POST'&&new URL(request.url()).pathname==='/api/v1/tts/demos')aborted=true;};
  await page.route(voices,voiceHandler);await page.route(status,statusHandler);await page.route(post,postHandler);page.on('requestfailed',failed);const deadline=setTimeout(()=>release(),30000);
  try{
   await page.goto(f.url);await page.getByRole('button',{name:'生成本节音频',exact:true}).click();await row.click();await voiceButton.waitFor();
   await until(page,()=>modelButton.getAttribute('aria-label'),s=>s.includes('点击重试'));
   const actor=mode==='unmount'?voiceButton:modelButton;if(mode==='unmount')await until(page,()=>voiceButton.getAttribute('aria-label'),s=>s.includes('点击重试'));
   await actor.click();await until(page,async()=>captured,Boolean);
   // The delayed voice row already mounted and armed its timer before Retry.
   // Holding beyond two intervals exposes a sibling dispatched inside Retry.
   await page.evaluate(()=>new Promise(r=>setTimeout(r,4500)));assert.equal(held,true);assert.equal(during,0);
   for(const button of [modelButton,voiceButton]){assert.equal(await button.isEnabled(),false);assert.equal(await button.getAttribute('aria-busy'),'true');assert.doesNotMatch(await button.getAttribute('aria-label'),/点击重试/);}
   const before=reads;
   if(mode==='unmount'){
    const other=sheet.locator(`[data-model="${models[1].id}"]`);await other.click();await until(page,async()=>aborted,Boolean);assert.equal(await modelButton.getAttribute('aria-busy'),'true');
    const newer=other.locator('.p0-demo');await newer.click();await until(page,()=>newer.getAttribute('aria-label'),s=>s.startsWith('停止试听'));await audio.evaluate(a=>{a.loop=true;});const source=await audio.getAttribute('src');
    release();await until(page,async()=>delivered,Boolean);await until(page,async()=>reads,n=>n>before);await flush();assert.equal(await audio.getAttribute('src'),source);assert.equal(await audio.evaluate(a=>a.paused),false);assert.match(await newer.getAttribute('aria-label'),/^停止试听/);await newer.click();
    records.push({mode,id:pending.id,during,aborted,readsAfterRelease:reads-before,newerOwnerPreserved:true,abandonedVoices});
   }else{
    release();await until(page,async()=>delivered,Boolean);await flush();
    if(mode==='failure'){await until(page,()=>modelButton.getAttribute('aria-label'),s=>s.includes('点击重试'));assert.doesNotMatch(await voiceButton.getAttribute('aria-label'),/点击重试/);}
    else for(const button of [modelButton,voiceButton])assert.doesNotMatch(await button.getAttribute('aria-label'),/点击重试/);
    await until(page,()=>Promise.all([modelButton.getAttribute('aria-label'),voiceButton.getAttribute('aria-label')]),labels=>labels.every(s=>s.startsWith('试听：')),60000);assert.ok(reads>before);
    await modelButton.click();await until(page,()=>audio.evaluate(a=>!a.paused),Boolean);assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${pending.id}/file`);await until(page,()=>Promise.all([modelButton.getAttribute('aria-label'),voiceButton.getAttribute('aria-label')]),labels=>labels.every(s=>s.startsWith('停止试听')),5000);await modelButton.click();
    records.push({mode,id:pending.id,during,readsAfterRelease:reads-before,bothControlsPlayable:true});
   }
   save();await page.keyboard.press('Escape');check(`Shared Retry ${mode} fences a scheduled sibling GET and releases pending polling without stale failure or ownership loss.`);
  }finally{clearTimeout(deadline);release();await until(page,async()=>voiceHandlers,n=>n===0,5000);await page.unroute(voices,voiceHandler);await page.unroute(status,statusHandler);await page.unroute(post,postHandler);page.off('requestfailed',failed);await mock(page,'minimax');}
  // Keep the following suites' initial catalog authoritative after this fixture.
  await until(page,async()=>api(page,'GET',`/tts/demos/${pending.id}`),clip=>clip.status==='ready',60000);
 }
 model.model_demo=await api(page,'GET',`/tts/demos/${records.at(-1).id}`);
};
