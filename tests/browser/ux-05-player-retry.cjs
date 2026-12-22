const assert=require('node:assert/strict'),path=require('node:path');
const {login}=require('./tts-09-support.cjs');
const origin='https://gateway',endpoint='**/api/v1/me/preferences';

async function runCase(env,page,mobile){
 const {api,defaults,remote,prefs,visit,keyboardRange,log,until,out,evidence,book,chapter,section,otherBook,otherChapter,otherSection}=env;
 const name=mobile?'mobile-full':'desktop-dock',audio=page.locator('audio:not([data-preview-audio])');
 const open=async(b,c,s,hard=false)=>{
  const url=`${origin}/books/${b}/chapters/${c}/sections/${s}`;if(hard)await page.goto(url);else await visit(page,url);
  await page.locator('.section-audio-main > button').click();const expected=(await api(page,'GET',`/sections/${s}/audio`)).effective_rendition_id;
  await until(async()=>audio.evaluate((a,id)=>a.dataset.rendition===id&&a.readyState>=2,expected));await audio.evaluate(a=>a.pause());
 };
 await remote(page,{...defaults,playback_rate:1.35});await open(otherBook,otherChapter,otherSection,true);await open(book,chapter,section);await visit(page,'/settings');await page.getByRole('slider').first().waitFor();
 const fail=async route=>route.request().method()==='PATCH'?route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成待重试设置'}})}):route.continue();await page.route(endpoint,fail);await keyboardRange(page,'正文字号（像素）',1);await page.getByRole('button',{name:'没能保存，重试',exact:true}).waitFor();await page.unroute(endpoint,fail);
 const calls=[];const record=r=>{if(r.url().endsWith('/me/preferences'))calls.push({method:r.method(),body:r.method()==='PATCH'?r.postDataJSON():null});};page.on('request',record);
 if(mobile){await page.getByRole('button',{name:'展开播放器',exact:true}).click();await page.getByRole('dialog',{name:'播放器',exact:true}).getByLabel('播放速度',{exact:true}).selectOption('1.5');await page.getByRole('dialog').getByRole('status').filter({hasText:'当前速度已调整'}).waitFor();await page.getByRole('button',{name:'收起播放器',exact:true}).click();}
 else await page.getByLabel('播放速度',{exact:true}).selectOption('1.5');
 await page.waitForTimeout(350);assert.equal(await audio.evaluate(a=>a.playbackRate),1.5);assert.deepEqual(calls,[]);assert.equal((await prefs(page)).playback_rate,1.35);
 await open(otherBook,otherChapter,otherSection);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);assert.deepEqual(calls,[]);
 let container=page.locator('.p0-player');if(mobile){await page.getByRole('button',{name:'展开播放器',exact:true}).click();container=page.getByRole('dialog',{name:'播放器',exact:true});}
 const retry=container.getByRole('button',{name:'重试',exact:true});assert.equal(await retry.count(),1,`${name} must provide its own Retry`);
 if(mobile){await container.getByRole('button',{name:'收起播放器',exact:true}).focus();let reached=false;for(let i=0;i<30;i++){await page.keyboard.press('Tab');if(await retry.evaluate(n=>n===document.activeElement)){reached=true;break;}}assert.equal(reached,true,'Retry must be reachable through the native modal focus order');}
 else{await page.keyboard.press('Tab');await retry.focus();}
 const target=await retry.evaluate(n=>{const r=n.getBoundingClientRect(),s=getComputedStyle(n),cx=r.x+r.width/2,cy=r.y+r.height/2;return{x:r.x,y:r.y,width:r.width,height:r.height,radius:s.borderRadius,focus:n.matches(':focus-visible'),outline:parseFloat(s.outlineWidth),inside:!!n.closest('dialog'),owns:[[r.x+2,cy],[r.right-2,cy],[cx,r.y+2],[cx,r.bottom-2],[cx,cy]].every(([x,y])=>n.contains(document.elementFromPoint(x,y)))};});assert.ok(target.width>=44&&target.height>=44,JSON.stringify(target));assert.equal(target.focus,true,JSON.stringify(target));assert.ok(target.outline>=3,JSON.stringify(target));if(mobile)assert.equal(target.owns,true,JSON.stringify(target));
 for(const theme of ['dark','light']){await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.screenshot({path:path.join(out,`pending-rate-from-A-on-B-${name}-${theme}.png`),fullPage:true});}
 await evidence.matrix(page,`UX05 ${name} pending A default on remembered B`);await retry.scrollIntoViewIfNeeded();await retry.focus();assert.deepEqual(calls,[]);
 const response=page.waitForResponse(r=>r.url().endsWith('/me/preferences')&&r.request().method()==='PATCH'&&r.ok());
 if(mobile){const box=await retry.boundingBox();await page.touchscreen.tap(box.x+box.width/2,box.y+box.height/2);}else await page.keyboard.press('Enter');
 const written=await(await response).json();assert.equal(written.playback_rate,1.5,`${name} Retry must preserve A's pending default, not select B's remembered rate`);assert.equal(written.font_size,19);assert.equal(await audio.evaluate(a=>a.playbackRate),1.35);assert.equal(calls.filter(c=>c.method==='PATCH').at(-1).body.playback_rate,1.5);
 await until(async()=>await container.getByRole('status').filter({hasText:'当前速度已调整'}).count()===0);
 if(mobile){assert.equal(await container.isVisible(),true);await page.keyboard.press('Tab');assert.equal(await page.evaluate(()=>!!document.activeElement.closest('dialog[open]')),true);await container.getByRole('button',{name:'收起播放器',exact:true}).click();}
 page.off('request',record);log(`${name} Retry preserves pending A 1.5× while B stays remembered 1.35×`,{target,written,calls});
}

async function overlappingFailure(env,page){
 const {api,defaults,remote,visit,keyboardRange,log,until,out,book,chapter,section,otherBook,otherChapter,otherSection}=env;
 const audio=page.locator('audio:not([data-preview-audio])'),url=(b,c,s)=>`${origin}/books/${b}/chapters/${c}/sections/${s}`;
 await remote(page,{...defaults,playback_rate:1.35});await page.goto(url(book,chapter,section));await page.locator('.section-audio-main > button').click();await until(async()=>audio.evaluate(a=>a.readyState>=2));await audio.evaluate(a=>a.pause());await visit(page,'/settings');await page.getByRole('slider').first().waitFor();
 let release,seen;const held=new Promise(r=>release=r),observed=new Promise(r=>seen=r);
 const fail=async route=>{if(route.request().method()!=='PATCH')return route.continue();seen();await held;await route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成设置写入失败'}})});};
 await page.route(endpoint,fail);await keyboardRange(page,'正文字号（像素）',1);await observed;
 await page.getByRole('button',{name:'展开播放器',exact:true}).click();const full=page.getByRole('dialog',{name:'播放器',exact:true});await full.getByLabel('播放速度',{exact:true}).selectOption('1.5');assert.equal(await audio.evaluate(a=>a.playbackRate),1.5);
 release();await full.getByRole('status').filter({hasText:'播放速度没有保存，请重试。'}).waitFor();await page.unroute(endpoint,fail);await full.getByRole('button',{name:'收起播放器',exact:true}).click();
 await visit(page,url(otherBook,otherChapter,otherSection));await page.locator('.section-audio-main > button').waitFor();
 const bookPattern=`**/api/v1/books/${otherBook}`;let bookReads=0;
 const failBook=async route=>{bookReads++;await route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成书目录读取失败'}})});};await page.route(bookPattern,failBook);
 await page.locator('.section-audio-main > button').click();await page.locator('.p0-player .p0-notice').filter({hasText:'请求未完成，请稍后再试。'}).waitFor();await page.getByRole('button',{name:'展开播放器',exact:true}).click();
 const native=full.getByRole('status').filter({hasText:'请求未完成，请稍后再试。'}),preference=full.getByRole('status').filter({hasText:'播放速度没有保存，请重试。'}),retry=preference.getByRole('button',{name:'重试',exact:true});
 assert.equal(await full.getByRole('status').count(),2);assert.equal(await native.textContent(),'请求未完成，请稍后再试。');assert.equal(await native.getByRole('button').count(),0);assert.equal(await retry.isEnabled(),true);assert.equal(bookReads,1);assert.equal(await audio.evaluate(a=>a.getAttribute('src')),null);
 await full.getByRole('button',{name:'收起播放器',exact:true}).focus();let reached=false;for(let i=0;i<30;i++){await page.keyboard.press('Tab');if(await retry.evaluate(n=>n===document.activeElement)){reached=true;break;}}assert.equal(reached,true,'pending preference Retry stays reachable beside a native load error');
 for(const theme of ['dark','light']){await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.screenshot({path:path.join(out,`pending-rate-with-native-error-mobile-full-${theme}.png`),fullPage:true});}
 const calls=[];const record=r=>{if(r.url().endsWith('/me/preferences')&&r.method()==='PATCH')calls.push(r.postDataJSON());};page.on('request',record);
 const response=page.waitForResponse(r=>r.url().endsWith('/me/preferences')&&r.request().method()==='PATCH'&&r.ok());const box=await retry.boundingBox();await page.touchscreen.tap(box.x+box.width/2,box.y+box.height/2);const written=await(await response).json();
 assert.equal(written.playback_rate,1.5);assert.equal(written.font_size,19);assert.equal(calls.length,1);assert.equal(calls[0].playback_rate,1.5);await until(async()=>await preference.count()===0);assert.equal(bookReads,1,'preference Retry must not retry B book/audio loading');assert.equal(await audio.evaluate(a=>a.getAttribute('src')),null);assert.equal(await native.textContent(),'请求未完成，请稍后再试。');assert.equal(await full.getByRole('status').count(),1);assert.equal(await full.isVisible(),true);
 page.off('request',record);await page.unroute(bookPattern,failBook);await full.getByRole('button',{name:'收起播放器',exact:true}).click();log('mobile modal preference Retry saves queued A 1.5× and font size beside B native error without retrying B audio',{written,calls,bookReads});
}

module.exports=async env=>{
 await env.page.setViewportSize({width:1440,height:900});await runCase(env,env.page,false);
 const context=await env.browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,colorScheme:'dark',ignoreHTTPSErrors:true,hasTouch:true});
 const page=await context.newPage();env.evidence.observe(page);
 try{await login(page);await page.locator('.library-toolbar').waitFor();await runCase(env,page,true);await overlappingFailure(env,page);}finally{await context.close();}
 await env.remote(env.page,env.defaults);await env.page.goto(origin+'/settings');await env.page.getByRole('slider').first().waitFor();
};
module.exports.runCase=runCase;
