const assert=require('node:assert/strict'),path=require('node:path');
const origin='https://gateway',endpoint='**/api/v1/me/preferences';
async function preferenceRaces(env){
 const {page,reset,heldPatch,keyboardRange,prefs,remote,slider,saved,choose,log,until}=env;
 await reset();let held=await heldPatch();const trace=[];const record=r=>{if(r.url().endsWith('/me/preferences'))trace.push({method:r.method(),body:r.method()==='PATCH'?r.postDataJSON():null,at:Date.now()});};page.on('request',record);
 await keyboardRange(page,'正文字号（像素）',4);await held.seen;await keyboardRange(page,'正文字号（像素）',-4);
 const versions=[];for(const size of [22,24,22]){if(size!==22||versions.length)await remote(page,{font_size:size});const r=await page.request.get(origin+'/api/v1/me/preferences');versions.push({etag:r.headers().etag,prefs:await r.json()});}
 const patchCount=trace.filter(r=>r.method==='PATCH').length;await page.reload();await slider.waitFor();await page.getByText('设置已在别处修改，已更新为最新',{exact:true}).waitFor();await page.waitForTimeout(450);
 assert.equal(await slider.inputValue(),'22');assert.equal((await prefs(page)).font_size,22);assert.equal(trace.filter(r=>r.method==='PATCH').length,patchCount);held.release();await held.remove();page.off('request',record);log('same-account peer 22→24→22 at a later ETag is authoritative and never replays the old revert',{versions,trace});

 await reset();held=await heldPatch({failed:true});const failureTrace=[];const failingRecord=r=>{if(r.url().endsWith('/me/preferences'))failureTrace.push({method:r.method(),at:Date.now()});};page.on('request',failingRecord);
 await keyboardRange(page,'正文字号（像素）',4);await held.seen;await choose(page,'正文字体','黑体');held.release();await page.getByRole('button',{name:'没能保存，重试',exact:true}).waitFor();const count=failureTrace.length;
 await page.waitForTimeout(700);assert.equal(failureTrace.length,count);assert.equal(await page.getByRole('button',{name:'没能保存，重试',exact:true}).isVisible(),true);await held.remove();
 await page.getByRole('button',{name:'没能保存，重试',exact:true}).click();await saved(page);await until(async()=>(await prefs(page)).font_family==='sans');page.off('request',failingRecord);log('a failed held write cancels the already armed queued timer and waits for explicit retry',{failureTrace});await reset();
}
async function playbackReadFailure(env){
 const {page,remote,defaults,book,chapter,section,otherBook,otherChapter,otherSection,prefs,visit,choose,saved,keyboardRange,slider,log,until}=env;
 await remote(page,{...defaults,playback_rate:1.5});
 const reject=async route=>route.request().method()==='GET'?route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成设置读取失败'}})}):route.continue();
 await page.route(endpoint,reject);await page.goto(`${origin}/books/${book}/chapters/${chapter}/sections/${section}`);await page.locator('.section-audio-main > button').click();const audio=page.locator('audio:not([data-preview-audio])');
 await page.locator('.p0-player .p0-notice').filter({hasText:'阅读与播放设置未能读取，请重试。'}).waitFor({timeout:5000});assert.equal(await audio.evaluate(a=>a.getAttribute('src')),null);
 const retry=page.locator('.p0-player').getByRole('button',{name:'重试',exact:true});assert.equal(await retry.isEnabled(),true);
 for(const width of [390,1440])for(const theme of ['dark','light']){await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.locator('.p0-player .p0-notice').filter({hasText:'阅读与播放设置未能读取，请重试。'}).waitFor();await page.screenshot({path:path.join(env.out,`player-preference-read-failure-${width}-${theme}.png`),fullPage:true});}
 await env.evidence.matrix(page,'UX05 failed initial preference read at ordinary Play');await page.setViewportSize({width:1440,height:900});await page.unroute(endpoint,reject);await retry.click();await until(async()=>audio.evaluate(a=>a.readyState>=2));assert.equal(await audio.evaluate(a=>a.playbackRate),1.5);await audio.evaluate(a=>a.pause());
 log('ordinary Play exposes an actionable retry when only initial preference GET fails and resumes at saved 1.5×');
 // A native modal makes the dock inert; cold read failure needs its own Retry.
 await page.setViewportSize({width:390,height:844});await page.route(endpoint,reject);await page.goto(`${origin}/books/${book}/chapters/${chapter}/sections/${section}`);await page.locator('.section-audio-main > button').click();
 await page.locator('.p0-player .p0-notice').filter({hasText:'阅读与播放设置未能读取，请重试。'}).waitFor();await page.getByRole('button',{name:'展开播放器',exact:true}).click();
 const full=page.getByRole('dialog',{name:'播放器',exact:true}),mobileRetry=full.getByRole('button',{name:'重试',exact:true});
 assert.equal(await full.getByRole('status').count(),1);assert.equal(await mobileRetry.count(),1);assert.equal(await mobileRetry.isEnabled(),true);assert.equal(await audio.evaluate(a=>a.getAttribute('src')),null);
 await full.getByRole('button',{name:'收起播放器',exact:true}).focus();let reached=false;for(let i=0;i<30;i++){await page.keyboard.press('Tab');if(await mobileRetry.evaluate(n=>n===document.activeElement)){reached=true;break;}}assert.equal(reached,true,'cold preference-read Retry must be reachable inside the mobile modal');
 for(const theme of ['dark','light']){await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.screenshot({path:path.join(env.out,`player-preference-read-failure-mobile-full-${theme}.png`),fullPage:true});}
 await page.unroute(endpoint,reject);const recovered=page.waitForResponse(r=>r.url().endsWith('/me/preferences')&&r.request().method()==='GET'&&r.ok());await page.keyboard.press('Enter');await recovered;
 await until(async()=>audio.evaluate(a=>a.readyState>=2));assert.equal(await audio.evaluate(a=>a.playbackRate),1.5);await audio.evaluate(a=>a.pause());assert.equal(await full.isVisible(),true);assert.equal(await full.getByRole('status').count(),0);
 await full.getByRole('button',{name:'收起播放器',exact:true}).click();await page.setViewportSize({width:1440,height:900});log('mobile full-player cold preference-read Retry is reachable and resumes at saved 1.5×');
 await page.getByLabel('播放速度',{exact:true}).selectOption('1.35');await until(async()=>(await prefs(page)).playback_rate===1.35);await visit(page,'/settings');await slider.waitFor();await choose(page,'默认播放速度','2×');await saved(page);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
 await failedSettingsRate({...env,audio});
 await remote(page,{font_size:20});await page.route(endpoint,reject);await keyboardRange(page,'正文字号（像素）',1);await page.getByRole('button',{name:'没能保存，重试',exact:true}).waitFor();assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
 const open=async(b,c,s)=>{await visit(page,`/books/${b}/chapters/${c}/sections/${s}`);await page.locator('.section-audio-main > button').click();await until(async()=>audio.evaluate(a=>a.readyState>=2&&!a.paused));await audio.evaluate(a=>a.pause());};
 await open(otherBook,otherChapter,otherSection);assert.equal(await audio.evaluate(a=>a.playbackRate),2);await open(book,chapter,section);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
 await page.unroute(endpoint,reject);await visit(page,'/settings');await slider.waitFor();await page.getByRole('button',{name:'没能保存，重试',exact:true}).click();await until(async()=>await slider.inputValue()==='20');assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
 log('later preference read failure preserves current 1.35×, a new book default 2× and remembered book history across retry');
}
async function failedSettingsRate(env){
 const {page,audio,prefs,keyboardRange,saved,choose,log,until,out,evidence}=env;
 for(const [kind,field,rate]of [['settings','正文字号（像素）','1.5'],['player','正文行高','1.25']]){
  const before=await prefs(page),failure=async route=>route.request().method()==='PATCH'?route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成设置写入失败'}})}):route.continue();await page.route(endpoint,failure);await keyboardRange(page,field,1);await page.getByRole('button',{name:'没能保存，重试',exact:true}).waitFor();await page.unroute(endpoint,failure);
  const calls=[];const record=r=>{if(r.url().endsWith('/me/preferences'))calls.push({method:r.method(),body:r.method()==='PATCH'?r.postDataJSON():null});};page.on('request',record);await page.getByLabel('播放速度',{exact:true}).selectOption(rate);await page.locator('.p0-player .p0-notice').filter({hasText:'当前速度已调整，默认速度还没保存。请重试设置。'}).waitFor();assert.equal(await audio.evaluate(a=>a.playbackRate),Number(rate));await page.waitForTimeout(650);assert.deepEqual(calls,[]);assert.equal((await prefs(page)).playback_rate,before.playback_rate);assert.equal(await page.getByRole('button',{name:'没能保存，重试',exact:true}).isVisible(),true);
  for(const theme of ['dark','light']){await page.setViewportSize({width:390,height:844});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.screenshot({path:path.join(out,`local-rate-with-failed-settings-${kind}-390-${theme}.png`),fullPage:true});}await evidence.matrix(page,`UX05 local rate with failed Settings before ${kind} retry`);await page.setViewportSize({width:1440,height:900});assert.deepEqual(calls,[]);
  if(kind==='settings')await page.getByRole('button',{name:'没能保存，重试',exact:true}).click();else await page.locator('.p0-player .p0-notice').getByRole('button',{name:'重试',exact:true}).click();await saved(page);await until(async()=>{const p=await prefs(page);return p.playback_rate===Number(rate)&&(kind==='settings'?p.font_size===before.font_size+1:Math.abs(p.line_height-(before.line_height+.1))<.01);});await until(async()=>await page.locator('.p0-player .p0-notice').filter({hasText:'当前速度已调整'}).count()===0);assert.ok(calls.some(c=>c.method==='PATCH'));page.off('request',record);log('ordinary rate stays local and pending while Settings error remains; explicit '+kind+' Retry persists both intents',{before,rate,calls});
 }
 await page.getByLabel('播放速度',{exact:true}).selectOption('1.35');await until(async()=>(await prefs(page)).playback_rate===1.35);await choose(page,'默认播放速度','2×');await saved(page);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);
}
module.exports={preferenceRaces,playbackReadFailure};
