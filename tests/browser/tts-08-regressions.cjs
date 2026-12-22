// Ordinary synthetic reproductions of the independent Viewer's three P2s.
const assert=require('node:assert/strict');
async function numeric(page,api,model,checks){
 const endpoint=`/admin/tts/providers/${model.provider_id}/models`;
 const before=(await api(page,'GET',endpoint)).items.find(m=>m.id===model.id).model_demo;
 const session=await(await page.request.get('https://gateway/api/v1/auth/session')).json();
 for(const speed of ['1','1.0','1e0']){
  const response=await page.request.post('https://gateway/api/v1/tts/demos',{headers:{Origin:'https://gateway','X-CSRF-Token':session.csrf_token,'Content-Type':'application/json'},data:JSON.stringify({model_id:model.id,voice_key:model.default_voice_key}).slice(0,-1)+',"options":{"speed":'+speed+'}}'});
  assert.equal(response.status(),200);assert.equal((await response.json()).id,before.id);
 }
 assert.equal((await api(page,'GET',endpoint)).items.find(m=>m.id===model.id).model_demo.id,before.id);
 checks.push('Viewer P2: explicit 1/1.0/1e0 reuse the automatic default cache without admitting jobs');
}
async function ownership(page,dialog,checks){
 const audio=page.locator('audio[data-preview-audio]'),search=dialog.getByRole('searchbox',{name:'声音',exact:true});
 const model=dialog.getByRole('button',{name:/^(试听|停止试听)：Speech 2.8 HD · 旁白_温柔$/});
 const voice=dialog.getByRole('button',{name:/^(试听|停止试听)：Speech 2.8 HD · 温柔旁白$/});
 async function filter(){await search.fill('低沉男声');await voice.waitFor({state:'hidden'});}
 async function clear(){await search.fill('');await voice.waitFor();}
 async function hold(){await audio.evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return new Promise((resolve,reject)=>{window.releaseSyntheticDemo=()=>play().then(resolve,reject);});};});}
 async function release(){await page.evaluate(async()=>{const release=window.releaseSyntheticDemo;delete window.releaseSyntheticDemo;await release();});}
 await voice.waitFor();await filter();
 assert.equal(await audio.evaluate(a=>a.paused),false);
 await model.click();assert.equal(await audio.evaluate(a=>a.paused),true);await clear();
 await hold();await model.click();await page.waitForFunction(()=>typeof window.releaseSyntheticDemo==='function');
 await voice.click();await dialog.getByRole('button',{name:'停止试听：Speech 2.8 HD · 温柔旁白',exact:true}).waitFor();
 await release();assert.equal(await audio.evaluate(a=>a.paused),false);
 await voice.click();assert.equal(await audio.evaluate(a=>a.paused),true);
 for(const removeOwner of [false,true]){
  // Hold the browser play call before it settles, then unmount either view.
  await hold();
  await model.click();await page.waitForFunction(()=>typeof window.releaseSyntheticDemo==='function');
  if(removeOwner){await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});}
  else await filter();
  await release();
  await page.waitForFunction(expected=>document.querySelector('audio[data-preview-audio]').paused===expected,removeOwner);
  if(!removeOwner){await model.click();await clear();}
 }
 checks.push('Viewer P2: unmounting a same-clip voice control preserves active and pending model playback; owning sheet cleanup fences delayed play settlement');
}
async function retryProjection(page,api,mock,until,checks){
 await mock(page,{latency_ms:2000,fail_next:[]});
 const p=await api(page,'POST','/admin/tts/providers',{kind:'minimax',label:'合成重试投影',base_url:'http://mock-tts:8101',secret:'mock-key',max_concurrency:1});
 const model=(await api(page,'GET',`/admin/tts/providers/${p.id}/models`)).items.find(m=>m.model_key==='speech-2.8-hd');
 await api(page,'PATCH',`/admin/tts/models/${model.id}`,{enabled:true});
 await until(page,()=>api(page,'GET',`/admin/tts/providers/${p.id}/models`),v=>v.items.find(m=>m.id===model.id).model_demo?.status==='ready');
 let book=await api(page,'POST','/books',{title:'合成重试投影'});
 book=await api(page,'POST',`/books/${book.id}/chapters`,{title:'合成章'},{'If-Match':`"${book.version}"`});
 const chapter=book.chapters[0],section=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:'合成节',text:'这是一段合成测试正文。'},{'If-Match':`"${chapter.version}"`});
 const generate=()=>api(page,'POST',`/sections/${section.id}/generate`,{model_id:model.id,voice_key:model.default_voice_key,options:{}},{'Idempotency-Key':require('node:crypto').randomUUID()});
 const baseline=await generate();await until(page,()=>api(page,'GET',`/jobs/${baseline.id}`),j=>j.status==='completed');
 const calls=async()=>await(await page.request.get('http://mock-tts:8199/__mock/requests?target=minimax')).json();
 const before=JSON.stringify(await calls());
 await mock(page,{latency_ms:0,fail_next:[{kind:'http_429',times:1}]});
 const demo=await api(page,'POST','/tts/demos',{model_id:model.id,voice_key:model.default_voice_key,options:{speed:0.75}});
 await until(page,calls,v=>JSON.stringify(v)!==before);await page.waitForTimeout(500);
 const after=await generate();assert.equal(after.position,baseline.position);assert.equal(after.eta_seconds,baseline.eta_seconds);
 await until(page,()=>api(page,'GET',`/jobs/${after.id}`),j=>j.status==='completed');
 assert.equal((await api(page,'GET',`/tts/demos/${demo.id}`)).status,'pending');
 await api(page,'PATCH',`/admin/tts/providers/${p.id}`,{enabled:false},{'If-Match':`"${p.version}"`});
 await mock(page,{latency_ms:0,fail_next:[]});
 checks.push(`Viewer P2: retry-backoff demo leaves section position ${after.position} and ETA ${after.eta_seconds}s equal to baseline; section completes while demo remains pending`);
}
async function mobileInterpretation(page,out,checks){
 const fs=require('node:fs'),observations=[],table=page.locator('.provider-models');
 const select=table.getByRole('combobox',{name:'Speech 2.8 HD 的默认声音'}),demo=table.getByRole('button',{name:/^(试听|停止试听)：Speech 2.8 HD · 温柔旁白$/}),menu=table.getByRole('button',{name:'模型操作：Speech 2.8 HD'});
 for(const width of [320,390,767,768,1440])for(const theme of ['dark','light']){
  await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
  await select.focus();await page.keyboard.press('Tab');if(width>=768)await page.keyboard.press('Tab');
  assert.ok(await demo.evaluate(n=>n===document.activeElement&&getComputedStyle(n).outlineStyle!=='none'));
  await page.keyboard.press('Tab');assert.ok(await menu.evaluate(n=>n===document.activeElement));await page.keyboard.press('Enter');
  assert.ok(await table.getByRole('menuitem',{name:'重新生成试听'}).evaluate(n=>n===document.activeElement));await page.keyboard.press('Escape');assert.ok(await menu.evaluate(n=>n===document.activeElement));
  const measured=await select.evaluate(n=>({width:n.clientWidth,text:n.selectedOptions[0].text,layout:getComputedStyle(n.closest('table')).tableLayout}));
  assert.equal(measured.layout,width<768?'fixed':'auto');assert.equal(measured.text,'温柔旁白');
  await table.screenshot({path:out+`/provider-boundary-${width}-${theme}.png`});observations.push({width,theme,...measured,keyboard:true});
 }
 fs.writeFileSync(out+'/provider-keyboard-boundaries.json',JSON.stringify(observations,null,2));
 await page.setViewportSize({width:1440,height:900});await page.emulateMedia({colorScheme:'dark'});
 checks.push('Approved geometry independently checked at 320/390/767/768/1440 in both themes; native select, audition, menu and Escape reachable; boundary clipping retained');
}
module.exports={numeric,ownership,retryProjection,mobileInterpretation};

// Hold genuine cache-hit HTTP responses after the sheet has loaded stale catalogs.
async function delayedCache(page,api,mock,until,model,url,checks,admin){
 await mock(page,{latency_ms:0,fail_next:[]});
 const observations=[];
 for(const [voice,key,action] of [['低沉男声','Deep_Voice_Man','audition'],['平静女声','Calm_Woman','main'],['my-clone-01','my-clone-01','unmount'],['低沉男声','Deep_Voice_Man','media']]){
  if(action==='media'){await api(admin,'PATCH',`/admin/tts/models/${model.id}`,{default_options:{speed:1.1}});await until(page,()=>api(admin,'GET',`/admin/tts/providers/${model.provider_id}/models`),v=>v.items.find(m=>m.id===model.id).model_demo?.status==='ready');}
  await page.goto(url);
  if(action==='main'){await page.getByRole('button',{name:/播放本节|从 .*继续/}).first().click();await page.waitForFunction(()=>!document.querySelector('audio:not([data-preview-audio])').paused);await page.locator('.player-play').click();}
  await page.getByRole('button',{name:'生成另一版',exact:true}).click();
  const dialog=page.getByRole('dialog',{name:'生成本节音频'});
  await dialog.getByRole('radio').filter({hasText:model.display_name}).click();
  const button=dialog.getByRole('button',{name:`试听：${model.display_name} · ${voice}`,exact:true});await button.waitFor();
  const warm=await api(page,'POST','/tts/demos',{model_id:model.id,voice_key:key});
  await until(page,()=>api(page,'GET',`/tts/demos/${warm.id}`),c=>c.status==='ready');
  let release,notice,heldRequest,finish;const held=new Promise(r=>notice=r),gate=new Promise(r=>release=r),finished=new Promise(r=>finish=r);
  const handler=async route=>{heldRequest=route.request();const response=await route.fetch();const clip=await response.json();assert.equal(response.status(),200);assert.equal(clip.id,warm.id);notice();await gate;try{await route.fulfill({response});}catch(error){if(action!=='unmount'||!error.message.includes('Route is already handled')||!heldRequest.failure()?.errorText.includes('ERR_ABORTED'))throw error;}finally{finish();}};
  await page.route('**/api/v1/tts/demos',handler);
  if(action==='media'){await page.locator('audio[data-preview-audio]').evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return new Promise((resolve,reject)=>{window.releaseOldMedia=()=>play().then(resolve,reject);});};});await dialog.getByRole('button',{name:`试听：${model.display_name} · 旁白_温柔`,exact:true}).click();await page.waitForFunction(()=>typeof window.releaseOldMedia==='function');}
  await button.click();await held;
  const canceled=action==='unmount'?page.waitForEvent('requestfailed',request=>request===heldRequest):null;
  const audio=page.locator('audio[data-preview-audio]');
  if(action==='audition'){
   await dialog.getByRole('button',{name:`试听：${model.display_name} · 旁白_温柔`,exact:true}).click();
   await page.waitForFunction(()=>!document.querySelector('audio[data-preview-audio]').paused);
  }else if(action==='main'){
   await page.locator('.player-play').evaluate(button=>button.click());
   await page.waitForFunction(()=>!document.querySelector('audio:not([data-preview-audio])').paused);
  }else if(action==='media'){await page.evaluate(async()=>{await window.releaseOldMedia();delete window.releaseOldMedia;});assert.equal(await audio.evaluate(a=>a.paused),true);}
  else {await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});}
  const before=await audio.evaluate(a=>({src:a.getAttribute('src'),paused:a.paused}));
  let outcome;
  if(canceled){release();const request=await canceled;assert.match(request.failure().errorText,/ERR_ABORTED/);outcome={kind:'canceled',failure:request.failure().errorText};}
  else{const delivered=page.waitForResponse(r=>r.request()===heldRequest);release();const response=await delivered;assert.equal(response.status(),200);outcome={kind:'delivered',status:response.status()};}
  await finished;
  if(action!=='unmount'&&action!=='media')await dialog.getByRole('button',{name:`试听：${model.display_name} · ${voice}`,exact:true}).waitFor();
  if(action==='media'){await dialog.getByRole('button',{name:`停止试听：${model.display_name} · ${voice}`,exact:true}).waitFor();assert.equal(await audio.evaluate(a=>a.paused),false);}
  else {await page.waitForTimeout(150);assert.deepEqual(await audio.evaluate(a=>({src:a.getAttribute('src'),paused:a.paused})),before);}
  await page.unroute('**/api/v1/tts/demos',handler);
  observations.push({action,clip:warm.id,genuineHeldStatus:200,...outcome,playbackBefore:before,playbackAfter:await audio.evaluate(a=>({src:a.getAttribute('src'),paused:a.paused}))});require('node:fs').writeFileSync(process.env.EVIDENCE_DIR+'/delayed-cache-settlement.json',JSON.stringify(observations,null,2));
  if(action==='audition'){
   // A stale response still populates this control's cache; the next click uses it.
   let posts=0;const count=r=>{if(r.method()==='POST'&&r.url().endsWith('/api/v1/tts/demos'))posts++;};page.on('request',count);
   await button.click();await dialog.getByRole('button',{name:`停止试听：${model.display_name} · ${voice}`,exact:true}).waitFor();assert.equal(posts,0);page.off('request',count);
  }
  console.log(`Delayed genuine cached response passed: ${action}`);
 }
 // Keep the subsequent five-job admission case on an uncached voice identity.
 await api(admin,'PATCH',`/admin/tts/models/${model.id}`,{default_options:{speed:1.2}});
 await until(page,()=>api(admin,'GET',`/admin/tts/providers/${model.provider_id}/models`),v=>v.items.find(m=>m.id===model.id).model_demo?.status==='ready');
 checks.push('Delayed genuine cached HTTP 200 cannot replace newer audition/main playback or survive owning unmount; stale results populate the control cache, and older media settlement stays paused while a newer HTTP intent is pending');
}
module.exports.delayedCache=delayedCache;

async function adminIdentity(page,api,until,model,checks){
 const table=page.locator('.provider-models'),choose=table.getByRole('combobox',{name:`${model.display_name} 的默认声音`});
 const row=table.locator('tr').filter({has:page.getByRole('combobox',{name:`${model.display_name} 的默认声音`})}),audio=page.locator('audio[data-preview-audio]');
 const button=()=>row.locator('.p0-demo');
 const read=async()=>(await api(page,'GET',`/admin/tts/providers/${model.provider_id}/models`)).items.find(m=>m.id===model.id);
 async function saved(voice){await until(page,read,m=>m.default_voice_key===voice&&m.model_demo?.status==='ready');await page.waitForFunction(()=>!document.querySelector('.provider-models select').disabled);await button().getAttribute('aria-label');await page.waitForFunction(()=>document.querySelector('.provider-models .p0-demo').getAttribute('aria-busy')==='false');return read();}
 async function playStop(expected){await button().click();await row.getByRole('button',{name:/^停止试听：/}).waitFor();assert.equal(await audio.evaluate(a=>a.getAttribute('src')),expected.file_url);assert.equal(await audio.evaluate(a=>a.paused),false);await button().click();assert.equal(await audio.evaluate(a=>a.paused),true);}
 await audio.evaluate(a=>a.loop=true);
 await button().click();await row.getByRole('button',{name:/^停止试听：/}).waitFor();
 // Refresh identical effective parameters without disposing the active owner.
 await page.getByRole('button',{name:'刷新目录',exact:true}).click();await page.getByRole('button',{name:'刷新目录',exact:true}).waitFor();
 assert.equal(await audio.evaluate(a=>a.paused),false);await row.getByRole('button',{name:/^停止试听：/}).waitFor();
 await choose.selectOption('Deep_Voice_Man');const deep=(await saved('Deep_Voice_Man')).model_demo;
 assert.equal(await audio.evaluate(a=>a.paused),true);assert.equal(await row.getByRole('button',{name:/^停止试听：/}).count(),0);await playStop(deep);
 // One ordinary synthetic play rejection exposes Retry, whose POST is a real
 // cached HTTP 200. Hold that response across a server-confirmed default save.
 await audio.evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return Promise.reject(Error('synthetic media load failure'));};});
 await button().click();await row.getByRole('button',{name:/^试听生成失败，点击重试：/}).waitFor();
 let release,held;const gate=new Promise(r=>release=r),hit=new Promise(r=>held=r);
 const handler=async route=>{const response=await route.fetch();const clip=await response.json();assert.equal(response.status(),200);assert.equal(clip.id,deep.id);held();await gate;await route.fulfill({response});};
 await page.route('**/api/v1/tts/demos',handler);await button().click();await hit;
 await choose.selectOption('旁白_温柔');const gentle=(await saved('旁白_温柔')).model_demo;
 const delivered=page.waitForResponse(r=>r.url().endsWith('/api/v1/tts/demos')&&r.request().method()==='POST');release();await delivered;await page.unroute('**/api/v1/tts/demos',handler);await page.waitForTimeout(150);
 assert.equal(await audio.evaluate(a=>a.paused),true);assert.equal(await row.getByRole('button',{name:/^停止试听：/}).count(),0);
 assert.match(await button().getAttribute('aria-label'),/^试听：.*温柔旁白$/);assert.equal((await read()).default_voice_key,'旁白_温柔');await playStop(gentle);
 // An unresolved media play must also lose its reservation on an options save.
 await audio.evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return new Promise((resolve,reject)=>{window.releaseIdentityMedia=()=>play().then(resolve,reject);});};});
 await button().click();await page.waitForFunction(()=>typeof window.releaseIdentityMedia==='function');
 await row.getByRole('button',{name:'编辑',exact:true}).filter({visible:true}).click();
 const sheet=page.getByRole('dialog',{name:'模型设置'});await sheet.locator('input[data-field="speed"]').fill('1.05');await sheet.getByRole('button',{name:'保存',exact:true}).click();await sheet.waitFor({state:'hidden'});
 await saved('旁白_温柔');await page.evaluate(async()=>{await window.releaseIdentityMedia();delete window.releaseIdentityMedia;});
 assert.equal(await audio.evaluate(a=>a.paused),true);assert.equal(await row.getByRole('button',{name:/^停止试听：/}).count(),0);
 const changed=(await read()).model_demo;await playStop(changed);
 // Restore the original effective options for the existing cache assertions.
 await row.getByRole('button',{name:'编辑',exact:true}).filter({visible:true}).click();await sheet.locator('input[data-field="speed"]').fill('1');await sheet.getByRole('button',{name:'保存',exact:true}).click();await sheet.waitFor({state:'hidden'});await saved('旁白_温柔');
 checks.push('Admin identity: identical refresh preserves playback; default change stops owned active clip; held genuine prior-voice HTTP 200 cannot publish or restart; options change fences obsolete media settlement; new identity plays and stops');
}
module.exports.adminIdentity=adminIdentity;

async function batchedIdentity(page,api,mock,until,model,checks){
 const endpoint=`/admin/tts/providers/${model.provider_id}/models`,patchPath=`/api/v1/admin/tts/models/${model.id}`,postPath='/api/v1/tts/demos';
 const read=async()=>(await api(page,'GET',endpoint)).items.find(m=>m.id===model.id);
 const row=page.locator('.provider-models tr').filter({has:page.getByRole('combobox',{name:`${model.display_name} 的默认声音`})});
 const choose=row.getByRole('combobox'),button=row.locator('.p0-demo'),audio=page.locator('audio[data-preview-audio]');
 await page.evaluate(()=>{
  window.originalDemoJson=Response.prototype.json;window.demoGates={};window.demoHeld={};
  Response.prototype.json=async function(...args){const data=await window.originalDemoJson.apply(this,args),path=new URL(this.url,location.href).pathname;if(window.demoGates[path]===data.id&&data.status!=='pending'){window.demoHeld[path]={status:this.status,data};await new Promise(resolve=>window.demoHeld[path].release=resolve);}return data;};
  const audio=document.querySelector('audio[data-preview-audio]'),play=audio.play.bind(audio);window.demoPlayCalls=[];audio.play=function(){window.demoPlayCalls.push(this.getAttribute('src'));return play();};audio.loop=true;
 });
 async function hold(path,id){await page.evaluate(({path,id})=>{window.demoGates[path]=id;delete window.demoHeld[path];},{path,id});}
 async function held(path){await page.waitForFunction(path=>!!window.demoHeld[path]?.release,path);return page.evaluate(path=>({status:window.demoHeld[path].status,data:window.demoHeld[path].data}),path);}
 async function settle(){await page.waitForFunction(()=>!document.querySelector('.provider-models select').disabled);await until(page,read,m=>m.model_demo?.status==='ready');await page.waitForFunction(()=>document.querySelector('.provider-models .p0-demo').getAttribute('aria-busy')==='false');}
 async function playStop(expected){await button.click();await row.getByRole('button',{name:/^停止试听：/}).waitFor();assert.equal(await audio.getAttribute('src'),expected.file_url);assert.equal(await audio.evaluate(a=>a.paused),false);await button.click();assert.equal(await audio.evaluate(a=>a.paused),true);}
 async function release(first,second){await page.evaluate(({first,second})=>{window.demoPlayCalls=[];delete window.demoGates[first];delete window.demoGates[second];window.demoHeld[first].release();window.demoHeld[second].release();},{first,second});await settle();await page.waitForTimeout(150);assert.deepEqual(await page.evaluate(()=>window.demoPlayCalls),[]);assert.equal(await audio.evaluate(a=>a.paused),true);assert.equal(await row.getByRole('button',{name:/^停止试听：/}).count(),0);}
 const observations=[];
 try{
  for(const kind of ['voice','options']){
   const before=await read();await playStop(before.model_demo);
   await audio.evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return Promise.reject(Error('synthetic transient media failure'));};});
   await button.click();await row.getByRole('button',{name:/^试听生成失败，点击重试：/}).waitFor();
   await hold(postPath,before.model_demo.id);await hold(patchPath,model.id);
   const wire=page.waitForRequest(r=>r.method()==='POST'&&r.url().endsWith(postPath));await button.click();
   const request=(await wire).postDataJSON();assert.equal(request.voice_key,before.default_voice_key);assert.deepEqual(request.options,Object.fromEntries(before.option_schema.fields.map(f=>[f.key,before.default_options[f.key]??f.default])));
   const cached=await held(postPath);assert.equal(cached.status,200);assert.equal(cached.data.id,before.model_demo.id);
   if(kind==='voice')await choose.selectOption('Deep_Voice_Man');
   else {await row.getByRole('button',{name:'编辑',exact:true}).filter({visible:true}).click();const sheet=page.getByRole('dialog',{name:'模型设置'});await sheet.locator('input[data-field="speed"]').fill('1.1');await sheet.getByRole('button',{name:'保存',exact:true}).click();}
   const saved=await held(patchPath);assert.equal(saved.status,200);assert.equal((await read()).default_voice_key,saved.data.default_voice_key);
   await release(patchPath,postPath);
   const current=await read();assert.equal(await choose.inputValue(),current.default_voice_key);assert.deepEqual(current.default_options,saved.data.default_options);assert.equal(current.default_voice_key,saved.data.default_voice_key);
   assert.match(await button.getAttribute('aria-label'),/低沉男声$/);assert.ok((await row.innerText()).includes(kind==='options'?'1.1':'Speech 2.8 HD'));await playStop(current.model_demo);
   observations.push({kind,statuses:[saved.status,cached.status],request,default_voice_key:current.default_voice_key,default_options:current.default_options,newPlayStop:true});
  }
  // Poll publication uses the same current request guard, even when the old
  // ready poll and successful default save complete before React commits.
  await mock(page,{latency_ms:2500});
  await row.getByRole('button',{name:'编辑',exact:true}).filter({visible:true}).click();const sheet=page.getByRole('dialog',{name:'模型设置'});await sheet.locator('input[data-field="speed"]').fill('1.15');await sheet.getByRole('button',{name:'保存',exact:true}).click();await sheet.waitFor({state:'hidden'});
  const pending=await read(),pollPath='/api/v1/tts/demos/'+pending.model_demo.id;await hold(pollPath,pending.model_demo.id);
  const poll=await held(pollPath);assert.equal(poll.data.status,'ready');
  await mock(page,{latency_ms:0});await hold(patchPath,model.id);await choose.selectOption('旁白_温柔');assert.equal((await held(patchPath)).status,200);await release(patchPath,pollPath);
  const current=await read();assert.equal(await choose.inputValue(),'旁白_温柔');assert.equal(current.default_voice_key,'旁白_温柔');await playStop(current.model_demo);observations.push({kind:'poll',oldClip:poll.data.id,newClip:current.model_demo.id,newPlayStop:true});
  require('node:fs').writeFileSync(require('node:path').join(process.env.EVIDENCE_DIR,'batched-identity.json'),JSON.stringify(observations,null,2));
  checks.push('Batched genuine PATCH/cache-hit POST and ready poll: accepted voice/options remain in UI and server; no old playback or relabeling; each new identity plays and stops');
 }finally{await page.evaluate(()=>{Response.prototype.json=window.originalDemoJson;for(const held of Object.values(window.demoHeld))held.release?.();});await mock(page,{latency_ms:0});}
}
module.exports.batchedIdentity=batchedIdentity;
