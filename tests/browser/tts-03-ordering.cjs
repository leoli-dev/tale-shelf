const assert=require('node:assert/strict');
const frames=page=>page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
async function afterPoll(page,section){await page.waitForResponse(r=>r.request().method()==='GET'&&r.url().endsWith(`/sections/${section}/audio`)&&r.status()===200);await frames(page);}
const row=(page,id)=>page.locator(`[data-rendition-id="${id}"]`);
async function menu(page,id,label){await row(page,id).locator('.action-menu>button').click();await page.getByRole('menuitem',{name:label,exact:true}).click();}
async function holdReads(page,section,count){
 const pattern=`**/api/v1/sections/${section}/audio`,held=[];let ready;const captured=new Promise(r=>ready=r);
 await page.route(pattern,async route=>{if(route.request().method()!=='GET'||held.length>=count)return route.continue();const response=await route.fetch(),body=await response.body();let release,done;const wait=new Promise(r=>release=r),finished=new Promise(r=>done=r);held.push({snapshot:JSON.parse(body),release,finished});if(held.length===count)ready();await wait;try{await route.fulfill({response,body});}finally{done();}});
 await captured;return {held,async release(){for(const h of [...held].reverse()){h.release();await h.finished;}await frames(page);await page.unroute(pattern);}};
}
async function mainTarget(page,expected){const audio=page.locator('audio:not([data-preview-audio])');if(!await audio.evaluate(n=>n.paused))await page.getByRole('button',{name:'暂停本节',exact:true}).click();await page.locator('.section-audio-main > button').click();await page.waitForFunction(id=>{const a=document.querySelector('audio:not([data-preview-audio])');return a&&!a.paused&&a.dataset.rendition===id;},expected);await page.getByRole('button',{name:'暂停本节',exact:true}).click();}
async function ordering({page,api,section,old,latest,firstUrl,nextUrl,nextSection,records}){
 await page.setViewportSize({width:1440,height:900});
 for(const clear of [false,true]){
  const pending=await holdReads(page,section,2);assert.ok(pending.held.every(h=>h.snapshot.selected_rendition_id===(clear?old:null)));
  await menu(page,old,clear?'取消选定':'设为本节播放版本');
  if(clear)await page.getByText('已取消选定，将自动播放当前正文最新生成的版本。',{exact:true}).waitFor();else await row(page,old).getByText('已选定',{exact:true}).waitFor();
  await pending.release();assert.equal(await row(page,old).getByText('已选定',{exact:true}).count(),clear?0:1);
  const server=await api(page,'GET',`/sections/${section}/audio`);assert.equal(server.selected_rendition_id,clear?null:old);await mainTarget(page,clear?latest:old);await afterPoll(page,section);assert.equal(await row(page,old).getByText('已选定',{exact:true}).count(),clear?0:1);
  records.push({step:`revision real pre-write GET snapshots cannot undo ${clear?'clear':'select'}`,snapshots:pending.held.map(h=>({selected:h.snapshot.selected_rendition_id,effective:h.snapshot.effective_rendition_id})),server});
 }
 // Leave the section while both a real pre-write read and a committed PUT
 // response are held, then deliver both to the detached reader.
 const reads=await holdReads(page,section,1);let release,ready;const sent=new Promise(r=>ready=r),wait=new Promise(r=>release=r);const putPattern=`**/api/v1/sections/${section}/audio/selection`;
 await page.route(putPattern,async route=>{const response=await route.fetch(),body=await response.body();ready();await wait;await route.fulfill({response,body});});
 await menu(page,old,'设为本节播放版本');await sent;await page.locator('.reader-pager a:visible,.p0-pager a:visible').last().click();await page.waitForURL(nextUrl);await page.locator('.section-audio-main > button').waitFor();release();await reads.release();await page.unroute(putPattern);await frames(page);
 const next=await api(page,'GET',`/sections/${nextSection}/audio`);assert.equal(await page.getByRole('alert').count(),0);assert.equal(await page.getByText('已设为本节播放版本。',{exact:true}).count(),0);await mainTarget(page,next.effective_rendition_id);
 await api(page,'PUT',`/sections/${section}/audio/selection`,{rendition_id:null});await page.goto(firstUrl);await row(page,old).waitFor();records.push({step:'revision delayed GET and selection PUT stay with the departed section'});
}
async function feedback({page,api,section,old,firstUrl,nextUrl,records,out}){
 await page.setViewportSize({width:390,height:844});
 const panel=page.getByRole('dialog',{name:'本节音频',exact:true}),toggle=page.getByRole('button',{name:'本节音频面板',exact:true});
 const failed=route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成暂不可用'}})});
 const generation=`**/api/v1/sections/${section}/generate`;
 await page.route(generation,failed);await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).click();await page.getByRole('alert').waitFor();await afterPoll(page,section);assert.equal(await page.getByRole('alert').count(),1);
 await page.screenshot({path:require('node:path').join(out,'revision-mobile-generation-error-closed.png'),fullPage:true});
 await toggle.click();await panel.waitFor();await panel.getByRole('alert').waitFor();await menu(page,old,'设为本节播放版本');await row(page,old).getByText('已选定',{exact:true}).waitFor();await panel.getByRole('alert').waitFor();await menu(page,old,'取消选定');await page.getByText('已取消选定。当前正文还没有音频。',{exact:true}).waitFor();await panel.getByRole('alert').waitFor();await page.keyboard.press('Escape');await page.getByRole('alert').waitFor();
 await page.unroute(generation);await api(page,'POST','/queue/pause');await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).click();await panel.waitFor();await panel.locator('.p0-jobcard[data-status="queued"]').waitFor();assert.equal(await panel.getByRole('alert').count(),0);
 const state=await api(page,'GET',`/sections/${section}/audio`),job=state.active_jobs.find(j=>j.status==='queued');
 const control=`**/api/v1/jobs/${job.id}/pause`;await page.route(control,failed);await panel.getByRole('button',{name:'暂停',exact:true}).click();await panel.getByRole('alert').waitFor();await afterPoll(page,section);await page.keyboard.press('Escape');await page.getByRole('alert').waitFor();await toggle.click();await panel.getByRole('alert').waitFor();await page.unroute(control);await panel.getByRole('button',{name:'暂停',exact:true}).click();await panel.getByRole('button',{name:'继续',exact:true}).waitFor();assert.equal(await panel.getByRole('alert').count(),0);
 // Cancel and Pause on one job must recover independently. The owner queue
 // stays paused so the real queued job cannot finish before these controls.
 const card=panel.locator(`[data-job-id="${job.id}"]`),cancel=`**/api/v1/jobs/${job.id}/cancel`;
 await card.getByRole('button',{name:'继续',exact:true}).click();await card.getByRole('button',{name:'暂停',exact:true}).waitFor();
 assert.equal((await api(page,'GET',`/jobs/${job.id}`)).status,'queued');
 await page.route(cancel,failed);await card.getByRole('button',{name:'取消',exact:true}).click();await panel.getByRole('alert').waitFor();await page.keyboard.press('Escape');await page.getByRole('alert').waitFor();await afterPoll(page,section);
 const failedCancel={serverStatus:(await api(page,'GET',`/jobs/${job.id}`)).status,visibleAlerts:await page.getByRole('alert').count()};assert.equal(failedCancel.serverStatus,'queued');assert.equal(failedCancel.visibleAlerts,1);
 await page.screenshot({path:require('node:path').join(out,'job-cancel-failure-mobile-closed-raw.png'),fullPage:true});
 await toggle.click();await card.getByRole('button',{name:'暂停',exact:true}).click();await card.getByRole('button',{name:'继续',exact:true}).waitFor();await afterPoll(page,section);
 const afterPause={serverStatus:(await api(page,'GET',`/jobs/${job.id}`)).status,visibleAlerts:await panel.getByRole('alert').count(),cancelStillAvailable:await card.getByRole('button',{name:'取消',exact:true}).isEnabled()};assert.equal(afterPause.serverStatus,'paused');assert.equal(afterPause.visibleAlerts,1);assert.equal(afterPause.cancelStillAvailable,true);
 await page.screenshot({path:require('node:path').join(out,'job-cancel-warning-after-pause-raw.png'),fullPage:true});
 await page.unroute(cancel);await card.getByRole('button',{name:'取消',exact:true}).click();await card.waitFor({state:'detached'});await afterPoll(page,section);
 const afterCancel={serverStatus:(await api(page,'GET',`/jobs/${job.id}`)).status,visibleAlerts:await panel.getByRole('alert').count()};assert.equal(afterCancel.serverStatus,'canceled');assert.equal(afterCancel.visibleAlerts,0);
 await page.screenshot({path:require('node:path').join(out,'job-cancel-retry-recovered-raw.png'),fullPage:true});
 const controlFeedback={source_sha:process.env.SOURCE_SHA,fixture:'disposable fake queued job; only first Cancel response is synthetic page.route 503',failedCancel,afterPause,afterCancel};require('node:fs').writeFileSync(require('node:path').join(out,'job-action-feedback.json'),JSON.stringify(controlFeedback,null,2));records.push({step:'job Cancel error survives same-job Pause and healthy polls; exact Cancel retry recovers',...controlFeedback});
 await api(page,'POST','/queue/resume');await page.keyboard.press('Escape');
 const selection=`**/api/v1/sections/${section}/audio/selection`;
 for(const clear of [false,true]){await toggle.click();await panel.waitFor();await page.route(selection,failed);await menu(page,old,clear?'取消选定':'设为本节播放版本');await panel.getByRole('alert').filter({hasText:'播放版本没有保存，请重试。'}).waitFor();await afterPoll(page,section);await page.keyboard.press('Escape');await page.getByRole('alert').filter({hasText:'播放版本没有保存，请重试。'}).waitFor();await page.unroute(selection);await toggle.click();await menu(page,old,clear?'取消选定':'设为本节播放版本');if(clear)await page.getByText('已取消选定。当前正文还没有音频。',{exact:true}).waitFor();else await row(page,old).getByText('已选定',{exact:true}).waitFor();assert.equal(await panel.getByRole('alert').count(),0);await page.keyboard.press('Escape');assert.equal(await page.getByRole('alert').count(),0);}
 // A read error recovers from a successful read; operation errors above did not.
 const read=`**/api/v1/sections/${section}/audio`;await page.route(read,failed);await page.reload();await page.getByRole('alert').waitFor();await page.unroute(read);await afterPoll(page,section);assert.equal(await page.getByRole('alert').count(),0);
 // Delayed failure from a departed section cannot add feedback to the next one.
 let release,ready,finished;const done=new Promise(r=>finished=r),sent=new Promise(r=>ready=r),wait=new Promise(r=>release=r);await page.route(generation,async route=>{ready();await wait;try{await failed(route);}finally{finished();}});await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).click();await sent;await page.locator('.reader-pager a:visible,.p0-pager a:visible').last().click();await page.waitForURL(nextUrl);release();await done;await frames(page);await page.unroute(generation);assert.equal(await page.getByRole('alert').count(),0);await page.goto(firstUrl);await page.getByRole('button',{name:'用本书默认声音生成',exact:true}).waitFor();assert.equal(await page.getByRole('alert').count(),0);await page.setViewportSize({width:1440,height:900});await row(page,old).waitFor();records.push({step:'revision mobile feedback survives polls and panel close; action-specific retries recover; late navigation errors are ignored'});
}
module.exports={ordering,feedback};
