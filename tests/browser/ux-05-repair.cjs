const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const origin='https://gateway',endpoint='**/api/v1/me/preferences';
const delay=ms=>new Promise(r=>setTimeout(r,ms));
async function until(fn){for(let n=0;n<200;n++){if(await fn())return;await delay(50);}throw Error('Repair state did not settle');}
const gate=()=>{let resolve;return {promise:new Promise(r=>resolve=r),resolve:()=>resolve()};};
async function drained(promise,label){let timer;try{await Promise.race([promise,new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error(label+' did not drain within 15 seconds')),15000);})]);}finally{clearTimeout(timer);}}

module.exports=async env=>{
 const {page,browser,api,prefs,remote,defaults,choose,keyboardRange,saved,visit,slider,log,out,evidence,book,chapter,section}=env;
 const reset=async()=>{await remote(page,defaults);await page.goto(origin+'/settings');await slider.waitFor();};
 const heldPatch=async({failed=false}={})=>{
  const seen=gate(),release=gate();let once=false;
  const handler=async route=>{
   if(route.request().method()!=='PATCH'||once)return route.continue();once=true;
   const response=await route.fetch();seen.resolve();await release.promise;
   if(failed)await route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成响应丢失'}})}).catch(()=>{});
   else await route.fulfill({response}).catch(()=>{});
  };
  await page.route(endpoint,handler);return {seen:seen.promise,release:release.resolve,remove:()=>page.unroute(endpoint,handler)};
 };
 // The original request really commits, then its success is replaced by an error.
 await reset();let held=await heldPatch({failed:true});await keyboardRange(page,'正文字号（像素）',4);await held.seen;await keyboardRange(page,'正文字号（像素）',-4);held.release();await page.getByRole('button',{name:'没能保存，重试',exact:true}).waitFor();await held.remove();
 assert.equal((await prefs(page)).font_size,22);await page.getByRole('button',{name:'没能保存，重试',exact:true}).click();await saved(page);assert.equal((await prefs(page)).font_size,18);log('ambiguous committed-response failure rereads and persists the latest revert');

 for(const departure of ['navigation','reload']){
  await reset();held=await heldPatch();await keyboardRange(page,'正文字号（像素）',4);await held.seen;await keyboardRange(page,'正文字号（像素）',-4);await choose(page,'正文字体','黑体');
  const journal=await page.evaluate(()=>Object.entries(sessionStorage).filter(([key])=>key.startsWith('taleshelf:preference-intent:')).map(([key,value])=>({key,record:JSON.parse(value)})));
  assert.equal(journal.length,1);assert.deepEqual(Object.keys(journal[0].record).sort(),['attempted','base','etag','intent']);
  if(departure==='navigation'){await page.goto(origin+'/library');await page.locator('.library-toolbar').waitFor();await page.goto(origin+'/settings');}else await page.reload();
  await slider.waitFor();await until(async()=>{const p=await prefs(page);return p.font_size===18&&p.font_family==='sans';});held.release();await held.remove();
  assert.equal(await slider.inputValue(),'18');assert.equal(await page.getByRole('radio',{name:'黑体',exact:true}).isChecked(),true);
  await until(async()=>page.evaluate(()=>Object.keys(sessionStorage).every(k=>!k.startsWith('taleshelf:preference-intent:'))));
  log('real '+departure+' recovers a queued revert and disjoint edit behind a lost document request',{journal});
 }
 await require('./ux-05-rereview.cjs').preferenceRaces({...env,heldPatch,reset,until});
 await require('./ux-05-rereview.cjs').playbackReadFailure({...env,until});
 await require('./ux-05-player-retry.cjs')({...env,until});
 await reset();held=await heldPatch();const trace=[];const request=r=>{if(r.url().endsWith('/me/preferences')&&r.method()==='PATCH')trace.push({at:Date.now(),body:r.postDataJSON()});};page.on('request',request);
 await keyboardRange(page,'正文行高',1);await held.seen;await choose(page,'正文字体','黑体');await page.waitForTimeout(350);await page.waitForTimeout(260);await keyboardRange(page,'正文字号（像素）',1);const commandCompletedAt=Date.now();held.release();await saved(page);assert.equal(trace.length,2);
 const browserClock=await page.evaluate(()=>({inputs:window.preferenceInputs,patches:window.preferenceFetches.filter(r=>r.method==='PATCH')}));const lastInput=browserClock.inputs.filter(r=>r.label==='正文字号（像素）').at(-1),lastPatch=browserClock.patches.at(-1);assert.equal(browserClock.patches.length,2);assert.ok(lastInput?.after200,JSON.stringify(browserClock));assert.equal(lastInput.after200.patches,1,JSON.stringify(browserClock));assert.ok(lastPatch.at-lastInput.at>=300,JSON.stringify(browserClock));await held.remove();page.off('request',request);log('an expired held-flight timer respects the newest 300 ms deadline',{trace,commandCompletedAt,nodeElapsedAfterCommand:trace[1].at-commandCompletedAt,browserClock,browserElapsed:lastPatch.at-lastInput.at});

 // A real section play entry is available before the actor's preferences GET returns.
 await remote(page,{...defaults,playback_rate:1.5});const readSeen=gate(),readRelease=gate(),readDone=gate();let heldRead=false,readError;
 const slowRead=async route=>{if(route.request().method()!=='GET'||heldRead)return route.continue();heldRead=true;try{const response=await route.fetch();readSeen.resolve();await readRelease.promise;await route.fulfill({response});}catch(error){readError=error;}finally{readDone.resolve();}};
 await page.route(endpoint,slowRead);await page.goto(`${origin}/books/${book}/chapters/${chapter}/sections/${section}`);await readSeen.promise;await page.locator('.section-audio-main > button').click();
 const audio=page.locator('audio:not([data-preview-audio])');assert.equal(await audio.evaluate(a=>a.getAttribute('src')),null);await page.waitForTimeout(150);assert.equal(await audio.evaluate(a=>a.getAttribute('src')),null);
 readRelease.resolve();await drained(readDone.promise,'cold preference read');if(readError)throw readError;await page.unroute(endpoint,slowRead);await until(async()=>audio.evaluate(a=>a.readyState>=2));assert.equal(await audio.evaluate(a=>a.playbackRate),1.5);await audio.evaluate(a=>a.pause());log('cold real playback waits for the saved 1.5× preference rather than adopting the 1× fallback');
 await page.getByRole('button',{name:'阅读设置',exact:true}).click();const aa=[];
 for(const width of [390,1440]){await page.setViewportSize({width,height:width===390?844:900});const actual=await page.getByRole('dialog').evaluate(n=>{const r=n.getBoundingClientRect();return{x:r.x,y:r.y,width:r.width,height:r.height,rows:[...n.querySelectorAll('.reader-settings-field')].map(n=>{const r=n.getBoundingClientRect();return{x:r.x,y:r.y,width:r.width,height:r.height};})};});const reference=require('./core-05-aa-references.json').files[`reader-settings-${width}-dark-normal.png`].dialog;aa.push({width,actual,reference,deltas:Object.fromEntries(['x','y','width','height'].map(k=>[k,actual[k]-reference[k]]))});}
 fs.writeFileSync(path.join(out,'aa-geometry.json'),JSON.stringify(aa,null,2));await page.keyboard.press('Escape');await reset();

 const geometry=[];
 for(const [width,theme]of [[1440,'dark'],[1440,'light'],[390,'dark']]){
  await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
  const reference=await browser.newPage({viewport:page.viewportSize(),deviceScaleFactor:2,colorScheme:theme});await reference.goto('http://references:8000/ui-reference/settings.html');await reference.evaluate(theme=>{document.documentElement.dataset.theme=theme;document.documentElement.classList.add('clean');},theme);await reference.evaluate(()=>document.fonts.ready);
  const measure=async(p,selector)=>p.locator(selector).evaluate(n=>{const r=n.getBoundingClientRect(),s=getComputedStyle(n);return{x:r.x,y:r.y,width:r.width,height:r.height,font:s.font,padding:s.padding,margin:s.margin};});
  const previewLine=await page.locator('.reader-settings-preview-text p').first().evaluate(n=>{const s=getComputedStyle(n);return{size:parseFloat(s.fontSize),line:parseFloat(s.lineHeight)};});assert.ok(Math.abs(previewLine.line-previewLine.size*defaults.line_height)<.1,JSON.stringify(previewLine));
  const rows=[];for(const [name,actualSelector,referenceSelector]of [['settings','.reading-settings-page>.account-card:first-of-type','.p0-main>.p0-card:first-of-type'],['account','.reading-settings-page>.account-card:nth-of-type(2)','.p0-main>.p0-card:nth-of-type(2)'],['preview','.reader-settings-preview','.ux-preview'],['preview text','.reader-settings-preview-text','.ux-preview .txt'],['controls','.reader-settings-controls','.ux-settings>div'],['account button','.reading-settings-page>.account-card:nth-of-type(2)>.ts-button','.p0-main>.p0-card:nth-of-type(2) .ts-button']]){const actual=await measure(page,actualSelector),ref=await measure(reference,referenceSelector);rows.push({name,actual,reference:ref,deltas:Object.fromEntries(['x','y','width','height'].map(k=>[k,actual[k]-ref[k]]))});}
  geometry.push({width,theme,rows});await reference.close();
 }
 fs.writeFileSync(path.join(out,'settings-geometry.json'),JSON.stringify(geometry,null,2));
 for(const width of [320,390,768,1024,1152,1280,1440]){
  await page.setViewportSize({width,height:width===390?844:900});
  const columns=await page.evaluate(()=>{const controls=document.querySelector('.reader-settings-controls').getBoundingClientRect();return [...document.querySelectorAll('.reader-settings-field .ts-segmented')].map(n=>{const r=n.getBoundingClientRect();return{left:r.left,right:r.right,controlLeft:controls.left,controlRight:controls.right};});});assert.ok(columns.every(r=>r.left>=r.controlLeft-.5&&r.right<=r.controlRight+.5),JSON.stringify({width,columns}));
  const inputTargets=await page.locator('.reader-settings input').evaluateAll(ns=>ns.map(n=>{const r=n.getBoundingClientRect();return{value:n.value,width:r.width,height:r.height};}));assert.ok(inputTargets.every(r=>r.width>=44&&r.height>=44),JSON.stringify({width,inputTargets}));
  log('repair breakpoint columns and 44 px targets',{width,columns,inputTargets});
 }
 for(const width of [320,390]){
  await page.setViewportSize({width,height:844});await reset();held=await heldPatch();await keyboardRange(page,'正文字号（像素）',1);await held.seen;
  const feedback=async name=>{const samples=[];for(const theme of ['dark','light']){await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);const status=await page.locator('.reader-settings-status').evaluate(n=>{const r=n.getBoundingClientRect();return{text:n.textContent,x:r.x,y:r.y,width:r.width,height:r.height,header:n.closest('header').getBoundingClientRect().height,documentOverflow:document.documentElement.scrollWidth>innerWidth};});assert.equal(status.documentOverflow,false);assert.ok(status.x>=0&&status.x+status.width<=width);if(name==='success')assert.equal(status.text,'已保存');if(name==='saving')assert.equal(status.text,'正在保存…');if(name==='conflict')assert.equal(status.text,'设置已在别处修改，已更新为最新');if(name==='retry')assert.equal(status.text,'没能保存，重试');if(name==='loading')await page.getByText('正在读取设置…',{exact:true}).waitFor();await page.screenshot({path:path.join(out,`${name}-${width}${theme==='light'?'-light':''}.png`),fullPage:true});samples.push({theme,status});}await evidence.matrix(page,`UX05 ${name}`);log('active narrow '+name,{width,samples});};
  await feedback('saving');held.release();await saved(page);await feedback('success');await held.remove();
  await remote(page,{...defaults,font_size:20});await choose(page,'正文字体','黑体');await page.getByText('设置已在别处修改，已更新为最新',{exact:true}).waitFor();await feedback('conflict');
  const failure=async route=>route.request().method()==='PATCH'?route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成失败'}})}):route.continue();await page.route(endpoint,failure);await choose(page,'正文宽度','窄');await page.getByRole('button',{name:'没能保存，重试',exact:true}).focus();await feedback('retry');await page.unroute(endpoint,failure);await page.getByRole('button',{name:'没能保存，重试',exact:true}).click();await saved(page);
  const seen=gate(),release=gate(),done=gate();let loadingError;const loading=async route=>{if(route.request().method()!=='GET')return route.continue();try{const response=await route.fetch();seen.resolve();await release.promise;await route.fulfill({response});}catch(error){loadingError=error;}finally{done.resolve();}};await page.route(endpoint,loading);await page.reload();await seen.promise;await page.getByText('正在读取设置…',{exact:true}).waitFor();await feedback('loading');release.resolve();await drained(done.promise,'loading-state preference read');if(loadingError)throw loadingError;await page.unroute(endpoint,loading);await slider.waitFor();
 }
 await page.setViewportSize({width:1440,height:900});await reset();
};
