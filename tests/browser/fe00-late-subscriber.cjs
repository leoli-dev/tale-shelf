const assert=require('node:assert/strict'),fs=require('node:fs');
const {api,login,until,out}=require('./tts-09-support.cjs');
module.exports=async({page:parent,fixture,models,check})=>{
 const context=await parent.context().browser().newContext({ignoreHTTPSErrors:true}),page=await context.newPage();
 const model=models[0],f=await fixture('合成同次挂载与目录抢占'),record={};let releasePost,heldPost=null;const postGate=new Promise(r=>{releasePost=r;});
 const first=(await api(parent,'GET','/tts/models')).items.find(m=>m.model_id===model.id).model_demo;assert.equal(first.status,'ready');record.first=first.id;
 await page.addInitScript(({modelId,firstId})=>{
  const original=window.fetch.bind(window);let releaseVoice,releaseCatalog,initial;
  const voiceGate=new Promise(r=>{releaseVoice=r;}),state=window.syntheticLateMount={voice:false,catalog:false,release(){releaseVoice();releaseCatalog?.();}};
  const responseWith=(response,body)=>new Response(JSON.stringify(body),{status:response.status,headers:response.headers});
  window.fetch=async(input,options)=>{const path=new URL(input,location.origin).pathname,response=await original(input,options);
   if(path===`/api/v1/tts/models/${modelId}/voices`){const body=await response.json();state.voice=true;await voiceGate;return responseWith(response,body);}
   if(path!=='/api/v1/tts/models')return response;
   const body=await response.json(),clip=body.items.find(m=>m.model_id===modelId)?.model_demo;
   if(!initial){initial=body;return responseWith(response,body);}
   if(state.catalog)return responseWith(response,body);
   if(clip?.id===firstId||clip?.status!=='ready')return responseWith(response,initial);
   state.catalog=true;await new Promise(r=>{releaseCatalog=r;});return responseWith(response,body);
  };
 },{modelId:model.id,firstId:first.id});
 const post='**/api/v1/tts/demos',file='**'+first.file_url;
 await page.route(file,r=>r.abort('failed'));
 await page.route(post,async route=>{const response=await route.fetch();heldPost=await response.json();assert.equal(response.status(),200);assert.equal(heldPost.id,first.id);await postGate;await route.fulfill({response,json:heldPost});});
 const deadline=setTimeout(()=>releasePost(),30000);
 try{
  await login(page);await page.locator('.library-toolbar').waitFor();await page.goto(f.url);await page.getByRole('button',{name:'生成本节音频',exact:true}).click();
  const sheet=page.getByRole('dialog',{name:'生成本节音频',exact:true}),row=sheet.locator(`[data-model="${model.id}"]`),button=row.locator('.p0-demo'),voice=sheet.locator('.p0-voices .p0-choice').filter({hasText:'模型默认'}).locator('.p0-demo'),audio=page.locator('audio[data-preview-audio]');
  const snapshot=()=>Promise.all([button,voice].map(async b=>({label:await b.getAttribute('aria-label'),busy:await b.getAttribute('aria-busy'),enabled:await b.isEnabled()})));
  await row.click();await until(page,()=>page.evaluate(()=>window.syntheticLateMount.voice),Boolean);assert.equal(await voice.count(),0);
  await button.click();await until(page,()=>button.getAttribute('aria-label'),s=>s.includes('点击重试'));await button.click();await until(page,async()=>heldPost,Boolean);assert.equal(await button.getAttribute('aria-busy'),'true');
  const replacement=await api(page,'POST',`/admin/tts/models/${model.id}/demo/regenerate`);assert.notEqual(replacement.id,first.id);record.replacement=replacement.id;
  await until(page,()=>page.evaluate(()=>window.syntheticLateMount.catalog),Boolean,15000);assert.equal(await voice.count(),0);
  await page.evaluate(()=>window.syntheticLateMount.release());await voice.waitFor();record.afterMount=await until(page,snapshot,buttons=>buttons.every(b=>b.busy==='false'&&b.enabled),10000);
  const delivered=page.waitForResponse(r=>r.request().method()==='POST'&&new URL(r.url()).pathname==='/api/v1/tts/demos');releasePost();await delivered;
  for(let i=0;i<2;i++)await page.waitForResponse(r=>r.request().method()==='GET'&&new URL(r.url()).pathname==='/api/v1/tts/models');
  record.afterOldPostAndCatalogs=await snapshot();for(const b of record.afterOldPostAndCatalogs){assert.equal(b.busy,'false');assert.equal(b.enabled,true);assert.match(b.label,/^试听：/);}
  await voice.click();await until(page,()=>audio.evaluate(a=>!a.paused),Boolean);assert.equal(await audio.getAttribute('src'),`/api/v1/tts/demos/${replacement.id}/file`);await until(page,snapshot,buttons=>buttons.every(b=>b.label.startsWith('停止试听')));await voice.click();record.playable=true;
  fs.writeFileSync(`${out}/late-subscriber.json`,JSON.stringify(record,null,2));model.model_demo=await api(page,'GET',`/tts/demos/${replacement.id}`);
  check('A default voice mounting with real ready catalog preemption reconciles shared Retry and clip immediately, survives old POST and identical polls, and plays the replacement.');
 }finally{clearTimeout(deadline);releasePost();await context.close();}
};
