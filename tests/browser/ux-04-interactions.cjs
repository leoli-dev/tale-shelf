const assert=require('node:assert/strict');
function latch(){let resolve;const promise=new Promise(r=>resolve=r);return {promise,resolve,wait:()=>new Promise((done,reject)=>{const timer=setTimeout(()=>reject(Error('Held mutation did not drain in 10s')),10000);promise.then(()=>{clearTimeout(timer);done();});})};}
async function interactionProof(page,url,width,log){
 await page.goto(url);await page.locator('.p0-body').waitFor();
 const gutter=page.getByRole('button',{name:'为第 2 段添加书签',exact:true}),header=page.getByRole('button',{name:'添加书签',exact:true});
 const seen=latch(),gate=latch(),drained=latch();let writes=0,error;
 const hold=async route=>{if(route.request().method()!=='POST'){await route.continue();return;}writes++;try{seen.resolve();await gate.promise;await route.fulfill({response:await route.fetch({timeout:10000})});}catch(e){error=e;}finally{drained.resolve();}};
 await page.route('**/api/v1/bookmarks',hold);
 try{
  await gutter.press('Enter');await seen.wait();await page.waitForFunction(()=>document.querySelector('button[aria-label="添加书签"]').disabled);
  assert.equal(await gutter.getAttribute('aria-disabled'),'true');assert.equal(await gutter.locator('.ui-icon').evaluate(n=>getComputedStyle(n).opacity),'0.5');assert.equal(await gutter.getAttribute('aria-description'),'正在处理，请稍候');assert.equal(await header.getAttribute('aria-description'),'正在处理，请稍候');assert.equal(await gutter.evaluate(n=>n===document.activeElement),true);
  await page.keyboard.press('Enter');await page.keyboard.press('Space');assert.equal(writes,1);
  gate.resolve();await drained.wait();if(error)throw error;
  await page.waitForFunction(()=>!document.querySelector('button[aria-label="添加书签"]').disabled);await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));assert.equal(await page.getByRole('dialog',{name:'书签已添加'}).count(),0);assert.equal(await gutter.evaluate(n=>n===document.activeElement),true);
  log(`held-gutter-busy-one-write-source-focus-${width}`,{writes});
 }finally{gate.resolve();if(writes)await drained.wait();await page.unroute('**/api/v1/bookmarks',hold);}
 const open=async()=>{if(width>=1024)await page.getByRole('radio',{name:/^书签 /}).check();else await page.getByRole('button',{name:/^本节书签（/}).click();};
 await open();const panel=page.locator(width>=1024?'.section-reader-side':'.section-bookmarks-sheet[open]');await panel.locator('[data-bookmark-id]').first().waitFor();
 // Delete may reconcile its row after the user has moved focus elsewhere.
 const row=panel.locator('[data-bookmark-id]').first(),id=await row.getAttribute('data-bookmark-id'),deleted=latch(),deleteGate=latch(),deleteDrained=latch();let deleteError;
 const holdDelete=async route=>{if(route.request().method()!=='DELETE'){await route.continue();return;}try{deleted.resolve();await deleteGate.promise;await route.fulfill({response:await route.fetch({timeout:10000})});}catch(e){deleteError=e;}finally{deleteDrained.resolve();}};
 await page.route(`**/api/v1/bookmarks/${id}`,holdDelete);
 try{await row.getByRole('button',{name:'书签操作：编辑备注、删除'}).click();await page.getByRole('menuitem',{name:'删除书签',exact:true}).click();await deleted.wait();const destination=panel.getByRole('link',{name:'查看全部书签 ›',exact:true});await destination.focus();deleteGate.resolve();await deleteDrained.wait();if(deleteError)throw deleteError;await panel.locator(`[data-bookmark-id="${id}"]`).waitFor({state:'detached'});await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));assert.equal(await destination.evaluate(n=>n===document.activeElement),true);log(`delete-respects-new-focus-${width}`);}finally{deleteGate.resolve();await page.unroute(`**/api/v1/bookmarks/${id}`,holdDelete);}
 if(width<1024){
  const remaining=panel.locator('[data-bookmark-id]').first();await remaining.getByRole('button',{name:'书签操作：编辑备注、删除'}).click();await page.getByRole('menuitem',{name:'编辑备注',exact:true}).click();const note=page.getByRole('dialog',{name:'编辑备注',exact:true});await note.waitFor();await page.setViewportSize({width:1100,height:900});await page.getByRole('dialog',{name:'本节书签',exact:true}).waitFor({state:'hidden'});assert.equal(await note.evaluate(n=>n.contains(document.activeElement)),true);await page.keyboard.press('Shift+Tab');assert.equal(await note.evaluate(n=>n.contains(document.activeElement)),true);await page.keyboard.press('Escape');await page.waitForFunction(()=>document.activeElement?.getClientRects().length>0&&document.activeElement!==document.body);assert.equal(await page.locator('#main').evaluate(n=>n===document.activeElement)||await header.evaluate(n=>n===document.activeElement),true);await page.setViewportSize({width,height:width<=390?844:900});log(`nested-note-resize-visible-fallback-${width}`);
 }
}
async function rapidProof(page,url,first,last,old,revision,log){
 for(const ending of ['current','old','return-current']){
  await page.goto(url);await page.locator('.p0-body').waitFor();await page.getByRole('radio',{name:/^书签 /}).check();await page.locator(`[data-bookmark-id="${old.id}"]>a`).waitFor();await page.emulateMedia({reducedMotion:'reduce'});
  await page.evaluate(({first,last,old,ending})=>{
   window.__rapid=[];document.addEventListener('taleshelf:bookmark-jump',e=>window.__rapid.push({offset:e.detail,revision:document.querySelector('.section-main')?.dataset.readerRevision}),true);
   const link=id=>document.querySelector(`[data-bookmark-id="${id}"]>a`);
   const a=link(first),b=link(last),o=link(old);const current=b.href;
   a.click();if(ending==='old')o.click();else if(ending==='return-current'){o.click();const target=document.createElement('a');target.href=current;document.body.append(target);target.click();target.remove();}else b.click();
  },{first:first.id,last:last.id,old:old.id,ending});
  if(ending==='old')await page.locator('#bookmark-revision').waitFor();else await page.locator('.bookmark-flash').waitFor();
  await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));await page.waitForTimeout(120);
  const events=await page.evaluate(()=>window.__rapid);
  assert.deepEqual(events,ending==='old'?[]:[{offset:last.char_offset,revision}]);log(`rapid-jump-supersession-${ending}`,{events});
 }
}
module.exports={interactionProof,rapidProof};
