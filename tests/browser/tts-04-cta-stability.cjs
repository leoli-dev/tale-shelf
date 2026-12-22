const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');

// Real server responses are held at the browser boundary; no synthetic listening payloads.
async function ctaStability({browser,page,book,playing,api}){
 assert.equal(browser.version(),'138.0.7204.303');
 const originalTitle=(await api(page,'GET',`/books/${book}`)).title,out=process.env.EVIDENCE_DIR,records=[],pattern='**/api/v1/playback/progress**',cta=page.locator('.book-resume-action');
 const geometry=()=>page.evaluate(()=>Object.fromEntries(['.p0-bookhero','.p0-actions','.p0-tree','.book-resume-action'].map(selector=>{const r=document.querySelector(selector).getBoundingClientRect();return[selector,{x:r.x,y:r.y,width:r.width,height:r.height}];})));
 const settle=()=>page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
 for(const width of [390,1440])for(const theme of ['dark','light']){
  await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);await page.evaluate(()=>document.fonts.ready);
  if(!await page.locator('audio:not([data-preview-audio])').evaluate(a=>a.paused)){await page.locator('.p0-player').getByRole('button',{name:'暂停',exact:true}).click();await page.waitForTimeout(100);}
  await page.evaluate(()=>{const node=document.querySelector('.book-resume-action');window.__ctaStability={node,removals:0,busySeen:false};window.__ctaObserver=new MutationObserver(mutations=>{const state=window.__ctaStability;for(const m of mutations)for(const removed of m.removedNodes)if(removed===node||removed.contains?.(node))state.removals++;if(node.getAttribute('aria-busy')==='true')state.busySeen=true;});window.__ctaObserver.observe(document.body,{subtree:true,childList:true,attributes:true,attributeFilter:['aria-busy']});});
  for(const action of ['enter','pause','click','pause-again','play']){
   let release,arrive;const held=new Promise(r=>release=r),arrived=new Promise(r=>arrive=r),reads=[];
   const handler=async route=>{if(route.request().method()!=='GET')return route.continue();const response=await route.fetch(),start=Date.now();arrive();await held;await page.waitForTimeout(Math.max(0,450-(Date.now()-start)));const heldMs=Date.now()-start;assert.ok(heldMs>=400);reads.push({status:response.status(),heldMs});await route.fulfill({response});};
   await page.route(pattern,handler);const before=await geometry(),label=await cta.getAttribute('aria-label');
   try{
    if(action==='enter'){await cta.focus();await page.keyboard.press('Enter');}
    else if(action==='click')await cta.click();
    else await page.locator('.p0-player').getByRole('button',{name:action.startsWith('pause')?'暂停':'播放',exact:true}).click();
    if(action==='enter'||action==='click')await arrived;await page.waitForTimeout(450);const during=await geometry();assert.deepEqual(during,before,`${width}/${theme}/${action}: held GET geometry`);assert.equal(await cta.getAttribute('aria-label'),label);
    const focusDuring=await cta.evaluate(n=>n===document.activeElement);if(action==='enter')assert.equal(focusDuring,true,'Enter retains CTA focus during revalidation');
    await page.screenshot({path:path.join(out,`cta-${width}-${theme}-${action}-held.png`),fullPage:true});
    const resolved=action==='enter'||action==='click'?page.waitForResponse(r=>r.request().method()==='GET'&&new URL(r.url()).pathname==='/api/v1/playback/progress'):Promise.resolve();release();await resolved;await settle();
    if(!action.startsWith('pause'))await playing(page);
    await page.waitForFunction(()=>document.querySelector('.book-resume-action')?.getAttribute('aria-busy')==='false');
    const after=await geometry();assert.deepEqual(after,before,`${width}/${theme}/${action}: resolved GET geometry`);
    const observation=await page.evaluate(()=>({removals:window.__ctaStability.removals,sameNode:window.__ctaStability.node===document.querySelector('.book-resume-action'),busySeen:window.__ctaStability.busySeen}));assert.equal(observation.removals,0);assert.equal(observation.sameNode,true);
    if(action==='enter'||action==='click')assert.equal(observation.busySeen,true,'loading updates busy state on the retained button');
    const focusAfter=await cta.evaluate(n=>n===document.activeElement);if(action==='enter')assert.equal(focusAfter,true,'Enter retains CTA focus after revalidation');
    records.push({width,theme,action,before,during,after,reads,focusDuring,focusAfter,...observation});
   }finally{release();await page.unrouteAll({behavior:'wait'});}
  }
  await page.evaluate(()=>window.__ctaObserver.disconnect());
 }
 // A failed superseded scoped resolver must not replace a newer resolved label.
 const resumePattern=`**/api/v1/books/${book}/resume`;
 const refresh=async title=>{await page.getByRole('button',{name:'书的操作',exact:true}).click();await page.getByRole('menuitem',{name:'编辑书名和作者',exact:true}).click();await page.getByRole('dialog').locator('input[name=title]').fill(title);await page.getByRole('dialog').getByRole('button',{name:'保存',exact:true}).click();await page.waitForFunction(()=>!document.querySelector('dialog[open]'));};
 let release,arrive;const held=new Promise(r=>release=r),arrived=new Promise(r=>arrive=r);let first=true;
 await page.route(resumePattern,async route=>{const response=await route.fetch();if(first){first=false;arrive();await held;await route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成过期读取'}})});}else await route.fulfill({response});});
 await refresh('合成入口已更新');await arrived;
 const newer=page.waitForResponse(r=>r.request().method()==='GET'&&r.url().endsWith('/resume'));await refresh('合成入口再次更新');await newer;await cta.waitFor();const label=await cta.getAttribute('aria-label');
 const obsolete=page.waitForResponse(r=>r.status()===503&&r.url().endsWith('/resume'));release();await obsolete;await settle();assert.equal(await cta.getAttribute('aria-label'),label);assert.equal(await page.getByRole('button',{name:'重新读取',exact:true}).count(),0);await page.unroute(resumePattern);
 records.push({case:'superseded scoped-resume failure cannot replace newer resolved CTA',label});
 // Change the book through app navigation while a genuine old-scope read is pending.
 const empty=await api(page,'POST','/books',{title:'合成 CTA 作用域隔离'});let scopeRelease,scopeArrive,scopeDeliver,scopeFirst=true;const scopeHeld=new Promise(r=>scopeRelease=r),scopeArrived=new Promise(r=>scopeArrive=r),scopeDelivered=new Promise(r=>scopeDeliver=r);
 await page.route(resumePattern,async route=>{const response=await route.fetch();if(scopeFirst){scopeFirst=false;scopeArrive();await scopeHeld;await route.fulfill({response});scopeDeliver();}else await route.fulfill({response});});
 await refresh('合成入口作用域');await scopeArrived;
 await page.locator('#book-search').click();await page.locator(`a[href="/books/${empty.id}"]`).click();await page.getByRole('heading',{name:empty.title,exact:true}).waitFor();
 assert.equal(await cta.count(),0,'new book must not inherit the last book CTA');scopeRelease();await scopeDelivered;await page.unrouteAll({behavior:'wait'});await settle();assert.equal(await cta.count(),0);
 records.push({case:'book scope change clears resolved entry and excludes late old-scope response',book:empty.id});
 await page.locator('#book-search').click();await page.locator(`a[href="/books/${book}"]`).click();await cta.waitFor();await refresh(originalTitle);await cta.click();await playing(page);
 fs.writeFileSync(path.join(out,'cta-stability-results.json'),JSON.stringify({source_sha:process.env.SOURCE_SHA,browser:browser.version(),records},null,2));
 await page.setViewportSize({width:1440,height:900});await page.emulateMedia({colorScheme:'dark'});
}
module.exports={ctaStability};
