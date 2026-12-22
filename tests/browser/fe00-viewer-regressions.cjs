const assert = require('node:assert/strict');
const fs = require('node:fs');
const {api, mock, until, origin, out} = require('./tts-09-support.cjs');

exports.previews = async ({page, fixture, models, providers, check}) => {
 const f = await fixture('合成试听停止回归'), model = models[0], provider = providers[0];
 await page.goto(f.url); await page.getByRole('button', {name: '生成本节音频', exact: true}).click();
 const sheet = page.getByRole('dialog', {name: '生成本节音频', exact: true});
 const row = sheet.locator(`[data-model="${model.id}"]`), modelButton = row.locator('.p0-demo');
 const voiceButton = sheet.locator('.p0-voices .p0-choice').filter({hasText: '模型默认'}).locator('.p0-demo');
 await row.click();
 await until(page,()=>voiceButton.getAttribute('aria-label'),s=>s.includes(model.display_name));
 for (const [kind, button] of [['model', modelButton], ['voice', voiceButton]]) {
  await button.click(); await until(page, () => button.getAttribute('aria-label'), s => s.startsWith('停止试听'));
  await page.locator('audio[data-preview-audio]').evaluate(a => {a.loop = true;});
  await mock(page, 'minimax', {offline: true}); await api(page, 'POST', `/admin/tts/providers/${provider.id}/test`);
  await until(page, () => row.getAttribute('aria-disabled'), s => s === 'true');
  assert.equal(await button.isEnabled(), true,JSON.stringify(await button.evaluate(n=>({html:n.outerHTML,parent:n.closest('[role=radio]')?.outerHTML.slice(0,600)})))); assert.match(await button.getAttribute('aria-label'), /^停止试听/);
  await button.focus(); await page.keyboard.press('Enter');
  assert.equal(await page.locator('audio[data-preview-audio]').evaluate(a => a.paused), true);
  await mock(page, 'minimax'); await api(page, 'POST', `/admin/tts/providers/${provider.id}/test`);
  await until(page, () => row.getAttribute('aria-disabled'), s => s === 'false');
  check(`${kind} cached preview keeps keyboard Stop after an actual provider health drop.`);
 }
 await page.keyboard.press('Escape');
 // Two generations on the same control must not share pending provenance.
 let blocked = false;
 const clip = id => ({...model.model_demo, id, status: 'pending', file_url: null});
 const pendingA = clip('synthetic-pending-a'), pendingB = clip('synthetic-pending-b');
 const modelPattern = '**/api/v1/tts/models', voicePattern = `**/api/v1/tts/models/${model.id}/voices*`;
 const pendingPattern = '**/api/v1/tts/demos/synthetic-pending-*', voiceResponses = [];
 await page.route(pendingPattern, route => route.fulfill({json: route.request().url().endsWith(pendingA.id) ? pendingA : pendingB}));
 await page.route(modelPattern, async route => {
  const response = await route.fetch(), v = await response.json();
  for (const m of v.items) if (m.model_id === model.id) {m.model_demo = blocked ? pendingB : pendingA; m.provider_health = blocked ? 'offline' : 'ok';}
  await route.fulfill({response, json: v});
 });
 await page.route(voicePattern, async route => {
  const response = await route.fetch(), v = await response.json();
  for (const voice of v.items) voice.demo = {...pendingB, voice_key: voice.voice_key};
  voiceResponses.push({query:new URL(route.request().url()).searchParams.get('q'),keys:v.items.map(v=>v.voice_key)});
  fs.writeFileSync(`${out}/voice-pending-overlay.json`,JSON.stringify(voiceResponses,null,2));
  await route.fulfill({response, json: v});
 });
 await page.getByRole('button', {name: '生成本节音频', exact: true}).click();
 await until(page, () => modelButton.getAttribute('aria-busy'), s => s === 'true');
 await row.click();
 await until(page,()=>voiceButton.getAttribute('aria-label'),s=>s.includes(model.display_name));
 blocked = true;
 await until(page, () => row.getAttribute('aria-disabled'), s => s === 'true');
 await until(page, () => modelButton.getAttribute('aria-busy'), s => s === 'false');
 // Reload voice rows while the selected source is blocked, without changing models.
 await sheet.getByPlaceholder('搜索声音').fill(model.default_voice_key);
 const blockedVoice = sheet.locator('.p0-voices .p0-demo').first();
 try{await blockedVoice.waitFor();}catch(e){fs.writeFileSync(`${out}/blocked-voice-failure.html`,await sheet.innerHTML());throw e;} assert.ok(voiceResponses.some(r=>r.query===model.default_voice_key&&r.keys.includes(model.default_voice_key))); assert.equal(await blockedVoice.isDisabled(), true);
 assert.equal(await blockedVoice.getAttribute('aria-busy'), 'false');
 assert.doesNotMatch(await blockedVoice.getAttribute('aria-label'), /生成中/);
 await blockedVoice.screenshot({path: `${out}/blocked-voice-preview.png`});
 await page.keyboard.press('Escape');
 await page.unroute(modelPattern); await page.unroute(voicePattern); await page.unroute(pendingPattern);
 check('A blocked replacement clip drops prior pending provenance; an initial blocked voice pending clip has no false spinner.');
};

exports.readerTargets = async ({page, fixture, check}) => {
 for (const phase of ['open', 'confirm']) for (const action of ['missing', 'moved']) {
  const f = await fixture(`合成读者删除${phase}${action}`);
  let book = await api(page, 'GET', `/books/${f.b.id}`);
  book = await api(page, 'POST', `/books/${f.b.id}/chapters`, {title: '合成目标章'}, {'If-Match': `"${book.version}"`});
  const destination = book.chapters.find(c => c.id !== f.c.id);
  let deletes = 0;
  const observe = request => {if (request.method() === 'DELETE') deletes++;}; page.on('request', observe);
  async function changeTarget() {
   const b = await api(page, 'GET', `/books/${f.b.id}`), source = b.chapters.find(c => c.id === f.c.id), target = b.chapters.find(c => c.id === destination.id);
   if (action === 'missing') await api(page, 'DELETE', `/sections/${f.s.id}?expected_chapter_id=${source.id}`, undefined, {'If-Match': `"${source.version}"`});
   else await api(page, 'POST', `/sections/${f.s.id}/move?expected_chapter_id=${source.id}`, {target_chapter_id: target.id, target_chapter_version: target.version, position: 0}, {'If-Match': `"${source.version}"`});
  }
  await page.goto(f.url); await page.getByRole('button', {name: '本节操作', exact: true}).click();
  const pattern = `**/api/v1/books/${f.b.id}`; let reads = 0, intercepted = false;
  if (phase === 'open') await page.route(pattern, async route => {reads++;if(!intercepted&&new URL(page.url()).searchParams.get('action')==='delete'){intercepted=true;const response=await route.fetch();await changeTarget();await route.fulfill({response});}else await route.continue();});
  await page.getByRole('menuitem', {name: '删除这一节', exact: true}).click();
  if (phase === 'confirm') {
   const dialog = page.getByRole('dialog', {name: '永久删除这一节？', exact: true});
   await until(page, () => dialog.getByRole('button', {name: '永久删除', exact: true}).isEnabled(), Boolean);
   await changeTarget(); await dialog.getByRole('button', {name: '永久删除', exact: true}).click();
  }
  const expected = `/books/${f.b.id}/chapters/${action === 'moved' ? destination.id : f.c.id}`;
  try{await page.waitForURL(origin + expected);}catch(e){fs.writeFileSync(`${out}/reader-target-failure.json`,JSON.stringify({phase,action,reads,expected,url:page.url(),body:await page.locator('body').innerText(),book:await api(page,'GET',`/books/${f.b.id}`)},null,2));throw e;} await page.locator('.book-page').waitFor();
  await until(page, () => page.locator('#main').evaluate(el => el === document.activeElement), Boolean);
  assert.equal(deletes, 0); assert.equal(new URL(page.url()).search, ''); assert.equal(await page.locator('dialog[open]').count(), 0);
  if (phase === 'open') {assert.equal(intercepted,true);await page.unroute(pattern);}
  await page.reload(); await page.locator('.book-page').waitFor();
  assert.equal(await page.getByRole('heading', {name: '找不到这个页面', exact: true}).count(), 0);
  page.off('request', observe);
  check(`Reader ${action} target during ${phase} leaves a resolvable route, main focus and zero UI DELETEs.`);
 }
};
