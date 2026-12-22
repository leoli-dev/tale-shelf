const assert=require('node:assert/strict');
const {api,generate,done,playing,origin,out}=require('./tts-09-support.cjs');
module.exports=async({page,makeBook,model,media,ready,log})=>{
 const d=await makeBook('跨节传输合成验证'),updates=[];
 const observe=request=>{if(request.method()==='PUT'&&request.url().includes('/playback/progress'))updates.push(request.postDataJSON());};
 page.on('request',observe);
 const count=id=>updates.filter(p=>p.rendition_id===id).length;
 const full=()=>page.getByRole('dialog',{name:'播放器',exact:true});
 const expand=async()=>{await page.getByRole('button',{name:'展开播放器',exact:true}).click();await full().waitFor();};
 const close=()=>full().getByRole('button',{name:'收起播放器',exact:true}).click();
 const library=async()=>{await page.evaluate(()=>{const link=document.createElement('a');link.href='/library';document.body.append(link);link.click();link.remove();});await page.locator('.library-toolbar').waitFor();};
 try{
  const detail=await api(page,'GET',`/sections/${d.missing.id}`);
  await api(page,'POST',`/sections/${d.missing.id}/revisions`,{base_revision_id:detail.current_revision.id,text:Array.from({length:100},(_,i)=>`${i+1}、下一节合成正文与原节使用独立修订，灯塔边的海风仍在吹。`).join('\n')});
  await page.setViewportSize({width:390,height:844});await page.goto(d.url(d.section));await ready();await expand();
  await full().getByRole('button',{name:'下一节',exact:true}).click();
  const waiting=full().locator('[data-waiting-state=missing]');await waiting.waitFor();
  for(const name of ['生成','跳过这一节','重试'])assert.equal(await waiting.getByRole('button',{name,exact:true}).isVisible(),true);
  assert.equal(count(d.rid),0);assert.equal(await media().getAttribute('src'),null);await page.screenshot({path:out+'/transport-next-missing.png'});
  await close();await library();assert.equal(await page.locator('.p0-player [data-waiting-state=missing]').count(),1);assert.equal(count(d.rid),0);
  log('ready-expanded-next-missing-retains-waiting-actions-after-reader-leaves');
  const job=await generate(page,d.missing,model);await done(page,job.id);
  const target=(await api(page,'GET',`/sections/${d.missing.id}/audio`)).effective_rendition_id;
  await page.goto(d.url(d.section));await ready();await expand();await full().getByRole('button',{name:'下一节',exact:true}).click();await playing(page);
  assert.equal(await media().getAttribute('data-rendition'),target);assert.equal(await full().isVisible(),true);assert.equal(count(d.rid),0);log('ready-expanded-next-plays-target-own-revision-without-source-progress');
  // Hold the actual target read, then leave the original reader before it resolves.
  await page.goto(d.url(d.section));await ready();let release,seen;const gate=new Promise(r=>release=r),observed=new Promise(r=>seen=r),pattern=`**/api/v1/sections/${d.missing.id}/audio`;
  await page.route(pattern,async route=>{seen();await gate;await route.continue();});
  try{
   await expand();await full().getByRole('button',{name:'下一节',exact:true}).click();await observed;await close();await library();
   assert.equal(await page.locator('.p0-player').count(),1);release();await playing(page);assert.equal(await media().getAttribute('data-rendition'),target);assert.equal(count(d.rid),0);
   log('ready-expanded-next-loading-survives-original-reader-cleanup');
  }finally{release();await page.unroute(pattern);}
  // Target load failure is a global recoverable selection, even after leaving.
  await page.goto(d.url(d.section));await ready();await page.route(pattern,route=>route.fulfill({status:503,contentType:'application/json',body:JSON.stringify({error:{code:'UNAVAILABLE',message:'合成目标暂不可用'}})}));
  try{
   await expand();await full().getByRole('button',{name:'下一节',exact:true}).click();await full().locator('[role=status]').filter({hasText:'请求未完成，请稍后再试。'}).waitFor();
   await close();await library();assert.equal(await page.locator('.p0-player').count(),1);assert.equal(await media().evaluate(a=>a.paused),true);assert.equal(count(d.rid),0);
  }finally{await page.unroute(pattern);}
  await page.locator('.p0-player').getByRole('button',{name:'重试',exact:true}).click();await playing(page);assert.equal(await media().getAttribute('data-rendition'),target);assert.equal(count(d.rid),0);log('ready-expanded-next-failure-retains-target-and-retry-after-reader-leaves');
  // The reverse direction leaves the second reader's unplayed prepared source.
  await page.goto(d.url(d.missing));await ready();await page.waitForTimeout(300);const before=count(target);await expand();await full().getByRole('button',{name:'上一节',exact:true}).click();await playing(page);await page.waitForTimeout(200);
  assert.equal(await media().getAttribute('data-rendition'),d.rid);assert.equal(count(target),before);log('ready-expanded-previous-plays-target-own-revision-without-source-progress');
  await page.goto(d.url(d.missing));await ready();await page.waitForTimeout(300);await api(page,'DELETE',`/audio/${d.rid}`);const missingBefore=count(target);
  await expand();await full().getByRole('button',{name:'上一节',exact:true}).click();await full().locator('[data-waiting-state=missing]').waitFor();assert.equal(count(target),missingBefore);
  assert.equal(await full().getByRole('button',{name:'生成',exact:true}).isVisible(),true);await page.screenshot({path:out+'/transport-previous-missing.png'});log('ready-expanded-previous-missing-retains-waiting-without-source-progress');
 }finally{page.off('request',observe);}
};
