const assert = require('node:assert/strict');
const fs = require('node:fs');
const {api, login, mock, until, origin, out} = require('./tts-09-support.cjs');

module.exports = async ({page, fixture, models, providers, check}) => {
 const context = await page.context().browser().newContext({ignoreHTTPSErrors: true, viewport: {width:1440,height:900}});
 const admin = await context.newPage(), records = [];
 const model = models[0], other = models[1], provider = providers[0];
 const catalog = '**/api/v1/tts/models';
 try {
  await login(admin); await admin.locator('.library-toolbar').waitFor();
  await admin.goto(`${origin}/admin/providers/${provider.id}`);
  const adminRow = admin.locator('.provider-models tr').filter({has:admin.getByRole('button',{name:`模型操作：${model.display_name}`,exact:true})});
  await adminRow.waitFor();
  const f = await fixture('合成跨客户端试听替换');
  await page.goto(f.url); await page.getByRole('button',{name:'生成本节音频',exact:true}).click();
  const sheet = page.getByRole('dialog',{name:'生成本节音频',exact:true});
  const row = sheet.locator(`[data-model="${model.id}"]`), button = row.locator('.p0-demo');
  const selected = sheet.locator(`[data-model="${other.id}"]`), newer = selected.locator('.p0-demo');
  const audio = page.locator('audio[data-preview-audio]');
  await selected.click();
  const read = async () => (await api(page,'GET',`/admin/tts/providers/${provider.id}/models`)).items.find(m=>m.id===model.id);
  async function play(target) {
   await target.click(); await until(page,()=>target.getAttribute('aria-label'),s=>s.startsWith('停止试听'));
   await audio.evaluate(a=>{a.loop=true;});
  }
  async function regenerate() {
   const response = admin.waitForResponse(r=>r.request().method()==='POST'&&r.url().endsWith(`/models/${model.id}/demo/regenerate`));
   await adminRow.getByRole('button',{name:`模型操作：${model.display_name}`,exact:true}).click();
   await adminRow.getByRole('menuitem',{name:'重新生成试听',exact:true}).click();
   const r = await response; assert.equal(r.status(),202); return r.json();
  }
  // The playing model is deliberately unselected: no voice control can stand in for Stop.
  await mock(page,'minimax',{latency_ms:6000});
  const original = (await read()).model_demo;
  await play(button); assert.equal(await row.getAttribute('aria-checked'),'false');
  const replacement = await regenerate(); assert.notEqual(replacement.id,original.id);
  await until(page,()=>audio.evaluate(a=>({paused:a.paused,src:a.getAttribute('src')})),v=>v.paused&&v.src===null);
  assert.doesNotMatch(await button.getAttribute('aria-label'),/^停止试听/);
  assert.equal(await selected.getAttribute('aria-checked'),'true');
  records.push({case:'replaced active owner',old:original.id,replacement:replacement.id,paused:true,sourceReleased:true,selectionPreserved:true});
  check('Real admin regeneration of a playing unselected model releases the replaced owned clip without changing selection.');
  await until(page,read,m=>m.model_demo?.id===replacement.id&&m.model_demo.status==='ready');
  await until(page,()=>button.getAttribute('aria-busy'),s=>s==='false');

  // Hold a real changed catalog response; a newer owner starts before it commits.
  let captured, seenResolve, releaseResolve, released=false;
  const seen = new Promise(resolve=>{seenResolve=resolve;}), release = new Promise(resolve=>{releaseResolve=resolve;});
  await page.route(catalog,async route=>{
   const response = await route.fetch(), value = await response.json();
   const next = value.items.find(m=>m.model_id===model.id)?.model_demo;
   if(next&&next.id!==replacement.id&&!captured){captured=next;seenResolve();await release;}
   await route.fulfill({response,json:value});
  });
  let deadline;
  try {
   await mock(page,'minimax',{latency_ms:15000});
   await play(button);
   const successor = await regenerate(); assert.notEqual(successor.id,replacement.id);
   await Promise.race([seen,new Promise((_,reject)=>{deadline=setTimeout(()=>reject(Error('Changed catalog was not observed')),15000);})]);
   clearTimeout(deadline); assert.equal(captured.id,successor.id); assert.equal(captured.status,'pending');
   await play(newer);
   const newerSource = await audio.getAttribute('src'); assert.ok(newerSource);
   released=true;releaseResolve();
   await until(page,()=>button.getAttribute('aria-busy'),s=>s==='true');
   assert.match(await newer.getAttribute('aria-label'),/^停止试听/); assert.equal(await newer.isEnabled(),true);
   assert.equal(await audio.evaluate(a=>a.paused),false); assert.equal(await audio.getAttribute('src'),newerSource);
   await newer.focus(); await page.keyboard.press('Enter'); assert.equal(await audio.evaluate(a=>a.paused),true);
   records.push({case:'newer owner survives late replacement',old:replacement.id,replacement:successor.id,newerSource,playingAfterPublication:true,keyboardStop:true});
   check('A late real regenerated catalog clip cannot stop a newer preview owner; its keyboard Stop remains usable.');
   await mock(page,'minimax');
   await until(page,read,m=>m.model_demo?.id===successor.id&&m.model_demo.status==='ready');
   model.model_demo=(await read()).model_demo;
  } finally {
   clearTimeout(deadline);if(!released)releaseResolve();await page.unroute(catalog);
  }
  await page.keyboard.press('Escape');
  fs.writeFileSync(`${out}/regeneration-owner.json`,JSON.stringify(records,null,2));
 } finally {await mock(page,'minimax');await context.close();}
};
