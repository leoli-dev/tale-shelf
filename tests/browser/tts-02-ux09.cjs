const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
async function verify({page,api,add,waitJob,row,state,browser,out}){
 const running=await add(page,state.b,state.source.slow,'七、截图进行中','截图运行测试'.repeat(800)),queued=await add(page,state.b,state.source.slow,'八、截图排队中','截图队列测试'.repeat(800));await waitJob(page,running.id,j=>j.status==='running');
 await page.goto('https://gateway/queue');await row(page,running.id).waitFor();const records=[];
 for(const width of [320,390,768,1023,1024,1100,1440])for(const theme of ['dark','light']){
  await page.setViewportSize({width,height:width===390?844:900});await page.emulateMedia({colorScheme:theme});await page.waitForFunction(t=>document.documentElement.dataset.theme===t,theme);
  const metrics=await row(page,queued.id).evaluate(n=>{const rect=s=>{const r=n.querySelector(s).getBoundingClientRect();return{x:r.x,y:r.y,width:r.width,height:r.height,right:r.right,bottom:r.bottom}};return {viewport:innerWidth,scrollWidth:document.documentElement.scrollWidth,title:rect('.what'),status:rect('.status'),ops:rect('.ops'),section:n.querySelector('.queue-section-link').getAttribute('href'),links:[...n.querySelectorAll('.what small a')].map(a=>a.getAttribute('href'))};});
  assert.equal(metrics.scrollWidth,width);assert.equal(metrics.links.length,2);assert.ok(metrics.section.includes('/sections/'));records.push({width,theme,...metrics});
  await row(page,queued.id).locator('.queue-section-link').focus();assert.equal(await row(page,queued.id).locator('.queue-section-link').evaluate(n=>n===document.activeElement),true);
  await page.screenshot({path:path.join(out,`queue-active-${width}-${theme}.png`),fullPage:true});
 }
 await page.getByRole('radio',{name:/已完成/}).check();await page.locator('.p0-job[data-status=completed]').first().waitFor();assert.equal(await page.locator('.p0-job[data-status=running]').count(),0);
 const completed=page.locator('.p0-job[data-status=completed]').first();assert.equal(await completed.locator('.queue-section-link').count(),1);assert.ok(await completed.locator('.queue-play-hit').count()<=1);await page.screenshot({path:path.join(out,'queue-completed-tab.png'),fullPage:true});
 await page.getByRole('radio',{name:/失败/}).check();await page.locator('.p0-job[data-status=failed]').first().waitFor();assert.ok(await page.locator('.p0-job[data-status=failed]').first().getByRole('button',{name:/重试/}).count());
 fs.writeFileSync(path.join(out,'queue-geometry.json'),JSON.stringify({source:process.env.SOURCE_SHA,adaptation:'Saved presets, new queue labels and tabs; retired combined completed-list geometry replaced by actual hierarchy-link/responsive checks. Runtime lifecycle and monitor assertions unchanged.',records},null,2));
}
module.exports={verify};
