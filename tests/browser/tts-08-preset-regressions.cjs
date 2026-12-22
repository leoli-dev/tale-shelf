const assert=require('node:assert/strict'),fs=require('node:fs');
const {api,mock,until,configurePreset}=require('./tts-09-support.cjs');
const bounded=(p,label)=>new Promise((resolve,reject)=>{const t=setTimeout(()=>reject(Error(label+' timed out')),15000);p.then(v=>{clearTimeout(t);resolve(v);},e=>{clearTimeout(t);reject(e);});});
module.exports=async({page,admin,model,url,dialog,checks})=>{
 const observations=[],audio=page.locator('audio[data-preview-audio]'),standard=dialog.getByRole('button',{name:'试听：标准试听合成预设',exact:true});
 await mock(page,'minimax',{latency_ms:0,seconds_per_char:.001});
 for(const [i,action]of ['audition','main','unmount','media'].entries()){
  const configured=await configurePreset(admin,model,{voice_key:'Deep_Voice_Man',options:{speed:.8+i*.05},name:'延迟缓存 '+action,warm:false});
  await page.goto(url);await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.loop=true);await page.getByRole('button',{name:/播放本节|从 .*继续/}).first().click();await page.waitForFunction(()=>!document.querySelector('audio:not([data-preview-audio])').paused);await page.locator('.player-play').click();await page.getByRole('button',{name:'生成另一版',exact:true}).click();await dialog.getByRole('radiogroup',{name:'选择声音'}).waitFor();
  const button=dialog.getByRole('button',{name:'试听：延迟缓存 '+action,exact:true});await button.waitFor();
  const clip=await api(page,'POST','/tts/demos',{preset_id:configured.generation_preset_id});await until(page,()=>api(page,'GET',`/tts/demos/${clip.id}`),d=>d.status==='ready');await page.waitForTimeout(3400);
  let release,arrive,finish,request,error,used=false;
  const gate=new Promise(r=>release=r),arrival=new Promise(r=>arrive=r),terminal=new Promise(r=>finish=r);
  const handler=async route=>{
   if(used||route.request().method()!=='POST')return route.continue();used=true;request=route.request();
   try{const response=await route.fetch({timeout:10000});assert.equal(response.status(),200);assert.equal((await response.json()).id,clip.id);arrive();await gate;await route.fulfill({response});}
   catch(e){if(!request.failure()?.errorText?.includes('ERR_ABORTED'))error=e;arrive();}finally{finish();}
  };
  await page.route('**/api/v1/tts/demos',handler);
  try{
   if(action==='media'){
    // Start the older media promise before creating the newer failed/retry intent.
    await audio.evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return new Promise((resolve,reject)=>{window.releaseOldMedia=()=>play().then(resolve,reject);});};});
    await standard.click();await page.waitForFunction(()=>typeof window.releaseOldMedia==='function');
   }
   // A ready control's real Retry POST returns the genuine cached HTTP 200.
   await audio.evaluate(a=>{const play=a.play.bind(a);a.play=()=>{a.play=play;return Promise.reject(Error('synthetic cold-cache retry'));};});
   await button.click();const retry=dialog.getByRole('button',{name:'试听生成失败，点击重试：延迟缓存 '+action,exact:true});await retry.waitFor();
   await retry.click();await bounded(arrival,'cache response arrival');if(error)throw error;
   const aborted=action==='unmount'?page.waitForEvent('requestfailed',r=>r===request):null;
   if(action==='audition'){await standard.click();await page.waitForFunction(()=>!document.querySelector('audio[data-preview-audio]').paused);}
   else if(action==='main'){await page.locator('.player-play').evaluate(n=>n.click());await page.waitForFunction(()=>!document.querySelector('audio:not([data-preview-audio])').paused);}
   else if(action==='media'){await page.evaluate(async()=>{await window.releaseOldMedia();delete window.releaseOldMedia;});assert.equal(await audio.evaluate(a=>a.paused),true);}
   else{await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});}
   const before=await audio.evaluate(a=>({src:a.getAttribute('src'),paused:a.paused}));release();await bounded(terminal,'cache response terminal');if(error)throw error;
   if(aborted)assert.match((await aborted).failure().errorText,/ERR_ABORTED/);
   if(action==='media'){await dialog.getByRole('button',{name:'停止试听：延迟缓存 '+action,exact:true}).waitFor();assert.equal(await audio.evaluate(a=>a.paused),false);}
   else{await page.waitForTimeout(150);assert.deepEqual(await audio.evaluate(a=>({src:a.getAttribute('src'),paused:a.paused})),before);}
   if(action==='audition'){let posts=0;const count=r=>{if(r.method()==='POST'&&r.url().endsWith('/tts/demos'))posts++;};page.on('request',count);try{await button.click();await dialog.getByRole('button',{name:'停止试听：延迟缓存 '+action,exact:true}).waitFor();assert.equal(posts,0);}finally{page.off('request',count);}}
   observations.push({action,status:200,clip:clip.id,requestFailure:request.failure(),before,after:await audio.evaluate(a=>({src:a.getAttribute('src'),paused:a.paused}))});fs.writeFileSync(process.env.EVIDENCE_DIR+'/delayed-cache-settlement.json',JSON.stringify(observations,null,2));
  }finally{release();if(used)await bounded(terminal,'cache cleanup');await page.unroute('**/api/v1/tts/demos',handler);}
 }
 // A held ready poll from an old effective configuration cannot relabel the edited preset.
 const changing=await configurePreset(admin,model,{voice_key:'Calm_Woman',options:{speed:.7},name:'延迟轮询配置',warm:false});
 await page.goto(url);await page.getByRole('button',{name:'生成另一版',exact:true}).click();const oldButton=dialog.getByRole('button',{name:'试听：延迟轮询配置',exact:true});await oldButton.waitFor();
 await mock(page,'minimax',{latency_ms:1200,seconds_per_char:.001});await oldButton.click();const pendingClip=(await until(page,()=>api(page,'GET','/tts/presets'),v=>v.items.find(p=>p.id===changing.generation_preset_id)?.demo)).items.find(p=>p.id===changing.generation_preset_id).demo;
 await until(page,()=>api(page,'GET',`/tts/demos/${pendingClip.id}`),d=>d.status==='ready');
 let releasePoll,arrivePoll,finishPoll,pollError,usedPoll=false,pollRequest;
 const gatePoll=new Promise(r=>releasePoll=r),seenPoll=new Promise(r=>arrivePoll=r),terminalPoll=new Promise(r=>finishPoll=r);
 const pollHandler=async route=>{if(usedPoll)return route.continue();usedPoll=true;pollRequest=route.request();try{const response=await route.fetch({timeout:10000});assert.equal((await response.json()).status,'ready');arrivePoll();await gatePoll;await route.fulfill({response});}catch(e){if(!pollRequest.failure()?.errorText?.includes('ERR_ABORTED'))pollError=e;arrivePoll();}finally{finishPoll();}};
 await page.route('**/api/v1/tts/demos/'+pendingClip.id,pollHandler);
 try{
  await bounded(seenPoll,'old ready poll');if(pollError)throw pollError;
  const current=(await api(admin,'GET',`/admin/tts/providers/${model.provider_id}/presets`)).items.flatMap(g=>g.presets).find(p=>p.id===changing.generation_preset_id);
  await api(admin,'PATCH',`/admin/tts/presets/${current.id}`,{options:{speed:.9}},{'If-Match':`"${current.version}"`});
  await dialog.locator(`[data-preset="${current.id}"]`).getByText(/语速 0.9/).waitFor({timeout:10000});
  releasePoll();await bounded(terminalPoll,'old poll terminal');if(pollError)throw pollError;
  assert.equal(await dialog.getByRole('button',{name:'停止试听：延迟轮询配置',exact:true}).count(),0);
  await mock(page,'minimax',{latency_ms:0,seconds_per_char:.001});await oldButton.click();const fresh=(await until(page,()=>api(page,'GET','/tts/presets'),v=>v.items.find(p=>p.id===current.id)?.demo?.status==='ready')).items.find(p=>p.id===current.id).demo;assert.notEqual(fresh.id,pendingClip.id);assert.equal(fresh.options.speed,.9);
  await oldButton.waitFor();await oldButton.click();await dialog.getByRole('button',{name:'停止试听：延迟轮询配置',exact:true}).waitFor();assert.equal(await audio.evaluate(a=>a.getAttribute('src')),fresh.file_url);
  observations.push({action:'stale-ready-poll-after-config-edit',oldClip:pendingClip.id,newClip:fresh.id,options:fresh.options});
 }finally{releasePoll();if(usedPoll)await bounded(terminalPoll,'poll cleanup');await page.unroute('**/api/v1/tts/demos/'+pendingClip.id,pollHandler);}
 await page.goto(url);await page.getByRole('button',{name:'生成另一版',exact:true}).click();await standard.waitFor();
 checks.push('Independent held genuine cached POST cannot replace newer audition/main playback or survive owning unmount; stale result is cached, and older play settlement stays paused until the newer HTTP intent settles.');
};
