const assert = require('node:assert/strict');
const fs = require('node:fs');
const {chromium} = require('playwright-core');
const {executablePath, compare} = require('./design-compare.cjs');
const viewerRegressions = require('./fe00-viewer-regressions.cjs');
const {api, login, until, mock, done, generate, origin, out} = require('./tts-09-support.cjs');

(async () => {
 const browser = await chromium.launch({executablePath, args: ['--no-sandbox', '--disable-dev-shm-usage']});
 const checks = [], manifest = [], errors = [], responsive = [];
 try {
  assert.equal(browser.version(), '138.0.7204.303');
  const context = await browser.newContext({viewport: {width: 390, height: 844}, deviceScaleFactor: 2, ignoreHTTPSErrors: true, colorScheme: 'dark'});
  const page = await context.newPage(); page.setDefaultTimeout(15000);
  page.on('pageerror', e => errors.push(e.message));
  const check = text => {checks.push(text); console.log(text); fs.writeFileSync(`${out}/checks.json`, JSON.stringify({checks, errors}, null, 2));};
  async function shots(name, locator, referenceSelector) {
   for (const width of [390, 1440]) for (const theme of ['dark', 'light']) {
    await page.setViewportSize({width, height: width === 390 ? 844 : 900});
    await page.emulateMedia({colorScheme: theme});
    await page.waitForFunction(t => document.documentElement.dataset.theme === t, theme);
    await page.evaluate(() => document.fonts.ready);
    const actual = `${out}/${name}-${width}-${theme}.png`;
    await locator.screenshot({path: actual});
    const refContext = await browser.newContext({viewport: {width, height: width === 390 ? 844 : 900}, deviceScaleFactor: 2, colorScheme: theme});
    const ref = await refContext.newPage(); await ref.goto('http://references:8000/p0-rebuild/states.html');
    if (theme === 'light') await ref.evaluate(() => {document.documentElement.dataset.theme = 'light';});
    await ref.evaluate(() => document.fonts.ready);
    const design = `${out}/${name}-${width}-${theme}-reference.png`;
    await ref.locator(referenceSelector).screenshot({path: design});
    manifest.push({name: `${name}-${width}-${theme}`, actual, design, scoped: true, viewport: {width, height: width === 390 ? 844 : 900}, theme,
     caption: 'DESIGN-08 states.html scoped component; synthetic object names/counts and truthful queued-work variants. Context widths differ between gallery and app.'});
    await refContext.close();
   }
   for (const width of [320, 768]) {
    await page.setViewportSize({width, height: 900});
    const geometry = await page.evaluate(() => ({width: innerWidth, document: document.documentElement.scrollWidth, dialogs: [...document.querySelectorAll('dialog[open]')].map(d => ({scroll: d.scrollWidth, client: d.clientWidth}))}));
    assert.ok(geometry.document <= width, JSON.stringify(geometry));
    assert.ok(geometry.dialogs.every(d => d.scroll <= d.client), JSON.stringify(geometry));
    responsive.push({name, ...geometry});
   }
   fs.writeFileSync(`${out}/responsive.json`, JSON.stringify(responsive, null, 2));
   await page.setViewportSize({width:1440, height:900});
   await page.emulateMedia({colorScheme:'dark'});
  }
  await login(page); await page.locator('.library-toolbar').waitFor();
  const models = [], providers = [];
  for (const [kind, label, port, key] of [['minimax', 'MiniMax', 8101, 'speech-2.8-hd'], ['xai', 'Grok', 8102, 'grok-tts'], ['voicestudio', '家里 PC VoiceStudio', 3901, 'omnivoice']]) {
   await mock(page, kind);
   const p = await api(page, 'POST', '/admin/tts/providers', {kind, label, base_url: `http://mock-tts:${port}`, secret: 'mock-key'});
   await api(page, 'POST', `/admin/tts/providers/${p.id}/test`);
   await api(page, 'POST', `/admin/tts/providers/${p.id}/refresh`);
   const m = (await api(page, 'GET', `/admin/tts/providers/${p.id}/models`)).items.find(m => m.model_key === key);
   await api(page, 'PATCH', `/admin/tts/models/${m.id}`, {enabled: true});
   const ready = await until(page, () => api(page, 'GET', `/admin/tts/providers/${p.id}/models`), v => v.items.find(x => x.id === m.id)?.model_demo?.status === 'ready');
   models.push(ready.items.find(x => x.id === m.id)); providers.push(p);
  }
  async function fixture(title = '合成故障状态') {
   let b = await api(page, 'POST', '/books', {title});
   b = await api(page, 'POST', `/books/${b.id}/chapters`, {title: '合成章'}, {'If-Match': `"${b.version}"`});
   const c = b.chapters[0];
   const s = await api(page, 'POST', `/chapters/${c.id}/sections`, {title: '合成节', text: '合成正文。海边的灯塔亮起。'}, {'If-Match': `"${c.version}"`});
   return {b, c, s, url: `${origin}/books/${b.id}/chapters/${c.id}/sections/${s.id}`};
  }
  if(process.env.FE00_VIEWER_READER_ONLY==='1'){await viewerRegressions.readerTargets({page,fixture,check});await context.close();return;}
  await require('./fe00-late-subscriber.cjs')({page,fixture,models,providers,check});
  await require('./fe00-shared-retry.cjs')({page,fixture,models,providers,check});
  await require('./fe00-catalog-order.cjs')({page,fixture,models,providers,check});
  if(process.env.FE00_CATALOG_ONLY==='1'){await context.close();return;}
  await require('./fe00-generation-races.cjs')({page,fixture,models,providers,check});
  if(process.env.FE00_GENERATION_ONLY==='1'){await context.close();return;}
  await require('./fe00-regeneration-owner.cjs')({page,fixture,models,providers,check});
  if(process.env.FE00_REGEN_ONLY==='1'){await context.close();return;}
  const f = await fixture();
  const other = await fixture('合成队列任务');
  await viewerRegressions.previews({page, fixture, models, providers, check});
  await mock(page, 'voicestudio', {offline: true});
  const offlineJob = await generate(page, f.s, models[2]);
  let p = await api(page, 'GET', `/admin/tts/providers/${providers[1].id}`);
  await api(page, 'PATCH', `/admin/tts/providers/${p.id}`, {secret: 'synthetic-wrong-key'}, {'If-Match': `"${p.version}"`});
  const authJob = await generate(page, other.s, models[1]);
  await until(page, () => api(page, 'GET', '/queue'), q => q.providers.some(p => p.health_status === 'offline') && q.providers.some(p => p.health_status === 'auth_failed'));
  await page.goto(origin + '/queue');
  const authBanner = page.getByRole('alert').filter({hasText: 'Grok 的 API key 无效'});
  const offlineBanner = page.getByRole('alert').filter({hasText: '家里 PC VoiceStudio 离线。'});
  await authBanner.waitFor(); await offlineBanner.waitFor();
  assert.match(await authBanner.innerText(), /相关任务已暂停排队/);
  assert.match(await offlineBanner.innerText(), /确认来源已启用/);
  await shots('queue-auth', authBanner, '.p0-banner.warn >> nth=0');
  await shots('queue-offline', offlineBanner, '.p0-banner.warn >> nth=1');
  let disabledProvider=await api(page,'GET',`/admin/tts/providers/${providers[2].id}`);
  await api(page,'PATCH',`/admin/tts/providers/${disabledProvider.id}`,{enabled:false},{'If-Match':`"${disabledProvider.version}"`});
  const disabledQueue=await api(page,'GET','/queue');assert.ok(disabledQueue.providers.some(p=>p.provider_id===disabledProvider.id));
  assert.doesNotMatch(await offlineBanner.innerText(),/自动继续/);
  assert.doesNotMatch(await page.locator('.p0-qhead').innerText(),/自动继续/);
  assert.doesNotMatch(await page.locator(`[data-job-id="${offlineJob.id}"]`).innerText(),/自动继续/);
  disabledProvider=await api(page,'GET',`/admin/tts/providers/${disabledProvider.id}`);
  await api(page,'PATCH',`/admin/tts/providers/${disabledProvider.id}`,{enabled:true},{'If-Match':`"${disabledProvider.version}"`});
  check('An administratively disabled offline provider remains in the owned Queue without automatic-resume promises in its banner, chip or row.');
  await api(page, 'POST', `/jobs/${offlineJob.id}/pause`);
  await until(page, () => offlineBanner.innerText(), t => t.includes('确认来源已启用'));
  await api(page, 'POST', '/queue/pause');
  await until(page, () => authBanner.innerText(), t => t.includes('暂不能开始新任务'));
  check('Real simultaneous provider faults produce named warn banners; paused jobs and paused queues do not claim automatic continuation.');

  // A second real user sees shared health, but no claim about the first user's jobs.
  await api(page, 'POST', '/admin/users', {username: 'fault-listener', display_name: '合成听者', password: 'synthetic-listener-password', role: 'user'});
  const secondContext = await browser.newContext({ignoreHTTPSErrors: true}); const second = await secondContext.newPage();
  await login(second, 'fault-listener', 'synthetic-listener-password');
  await second.getByRole('heading', {name: '需要修改密码', exact: true}).waitFor();
  await api(second, 'POST', '/auth/password', {current_password: 'synthetic-listener-password', new_password: 'synthetic-listener-changed'});
  await second.goto(origin + '/queue');
  const secondBanner = second.getByRole('alert').filter({hasText: 'Grok 的 API key 无效'});
  await secondBanner.waitFor(); assert.doesNotMatch(await secondBanner.innerText(), /相关任务/);
  assert.equal((await api(second, 'GET', '/queue')).active.length, 0);
  assert.equal((await second.request.get(origin + `/api/v1/books/${f.b.id}`)).status(), 404);
  await secondContext.close(); check('Two real sessions share provider health while queue jobs and book access remain isolated.');

  await page.goto(f.url); await page.getByRole('button', {name: '生成本节音频', exact: true}).click();
  const sheet = page.getByRole('dialog', {name: '生成本节音频', exact: true});
  await sheet.getByRole('alert').filter({hasText: 'Grok 的 API key 无效'}).waitFor();
  await shots('generate-auth', sheet.getByRole('alert').filter({hasText: 'Grok 的 API key 无效'}), '.p0-banner.warn >> nth=0');
  await shots('generate-offline', sheet.getByRole('alert').filter({hasText: '家里 PC VoiceStudio 离线。'}), '.p0-banner.warn >> nth=1');
  assert.equal(await sheet.locator(`[data-model="${models[1].id}"]`).getAttribute('aria-disabled'), 'true');
  assert.equal(await sheet.locator(`[data-model="${models[0].id}"]`).getAttribute('aria-disabled'), 'false');
  // A catalog snapshot can mark an automatic demo pending while its source is blocked.
  const modelPattern = '**/api/v1/tts/models';
  await page.route(modelPattern, async route => {
   const response = await route.fetch(), v = await response.json();
   for (const m of v.items) if (m.provider_health !== 'ok') m.model_demo = {...m.model_demo, status: 'pending', file_url: null};
   await route.fulfill({response, json: v});
  });
  await page.keyboard.press('Escape'); await page.getByRole('button', {name: '生成本节音频', exact: true}).click();
  const blockedDemo = sheet.locator(`[data-model="${models[1].id}"] .p0-demo`);
  await blockedDemo.waitFor(); assert.equal(await blockedDemo.isDisabled(), true);
  assert.equal(await blockedDemo.getAttribute('aria-busy'), 'false');
  assert.doesNotMatch(await blockedDemo.getAttribute('aria-label'), /生成中/);
  assert.equal(await blockedDemo.locator('.ui-icon').count(), 1);
  await blockedDemo.screenshot({path: `${out}/blocked-model-preview.png`});
  check('A parked initial pending demo on a blocked provider remains disabled without a generating label or spinner.');
  await page.unroute(modelPattern);
  p = await api(page, 'GET', `/admin/tts/providers/${providers[1].id}`);
  await api(page, 'PATCH', `/admin/tts/providers/${p.id}`, {secret: 'mock-key'}, {'If-Match': `"${p.version}"`});
  await api(page, 'POST', `/admin/tts/providers/${p.id}/test`);
  await mock(page, 'voicestudio'); await api(page, 'POST', `/admin/tts/providers/${providers[2].id}/test`);
  await until(page, () => sheet.locator('.p0-banner.warn').count(), n => n === 0);
  await until(page, () => sheet.locator(`[data-model="${models[1].id}"]`).getAttribute('aria-disabled'), v => v === 'false');
  assert.equal(await sheet.locator(`[data-model="${models[0].id}"]`).getAttribute('aria-checked'), 'true');
  await page.keyboard.press('Escape');
  await api(page, 'POST', '/queue/resume'); await api(page, 'POST', `/jobs/${offlineJob.id}/resume`);
  await done(page, offlineJob.id); await done(page, authJob.id);
  await page.goto(origin + '/queue'); assert.equal(await page.locator('.p0-banner.warn').count(), 0);
  check('Open Generate health polling removes resolved warnings, reenables recovered models and preserves the healthy selected model; Queue clears resolved warnings.');

  // Genuine healthy pending demos still spin, including after a later provider block.
  await mock(page, 'minimax', {latency_ms: 10000});
  await page.goto(f.url); await page.getByRole('button', {name: '生成另一版', exact: true}).click();
  const voice = sheet.getByRole('radiogroup', {name: '声音', exact: true}).getByRole('radio').last();
  const demo = voice.locator('.p0-demo'); await demo.click();
  await until(page, () => demo.getAttribute('aria-busy'), v => v === 'true');
  assert.match(await demo.getAttribute('class'), /pending/);
  await page.keyboard.press('Escape'); await mock(page, 'minimax');
  check('A genuinely requested healthy voice preview retains its pending spinner.');

  // Preserve a pending model demo already observed while its source was healthy.
  let blockHealthy = false;
  const pendingClip = {...models[0].model_demo, status: 'pending', file_url: null};
  await page.route(modelPattern, async route => {
   const response = await route.fetch(), v = await response.json();
   for (const m of v.items) if (m.model_id === models[0].id) {m.model_demo = pendingClip; if (blockHealthy) m.provider_health = 'offline';}
   await route.fulfill({response, json: v});
  });
  const demoPattern = `**/api/v1/tts/demos/${pendingClip.id}`;
  await page.route(demoPattern, route => route.fulfill({json: pendingClip}));
  await page.getByRole('button', {name: '生成另一版', exact: true}).click();
  const modelDemo = sheet.locator(`[data-model="${models[0].id}"] .p0-demo`);
  await until(page, () => modelDemo.getAttribute('aria-busy'), v => v === 'true');
  blockHealthy = true;
  await until(page, () => sheet.locator(`[data-model="${models[0].id}"]`).getAttribute('aria-disabled'), v => v === 'true');
  assert.equal(await modelDemo.getAttribute('aria-busy'), 'true');
  await page.keyboard.press('Escape'); await page.unroute(modelPattern); await page.unroute(demoPattern);
  check('A model pending snapshot first observed healthy retains its genuine pending presentation across a later blocked-source refresh (controlled catalog/demo fixtures).');

  // Revision conflict: Escape closes only the conflict and retains the draft workspace.
  await page.goto(f.url); await page.getByRole('button', {name: '本节操作', exact: true}).click();
  await page.getByRole('menuitem', {name: '编辑正文', exact: true}).click();
  await page.locator('#section-text').fill('合成未保存的草稿。');
  const current = await api(page, 'GET', `/sections/${f.s.id}`);
  await api(page, 'POST', `/sections/${f.s.id}/revisions`, {base_revision_id: current.current_revision.id, text: '合成另一处的新正文。'});
  await page.getByRole('button', {name: '预览差异', exact: true}).click();
  const submit = page.getByRole('button', {name: '提交正文', exact: true}); await submit.click();
  const conflict = page.getByRole('dialog', {name: '这一节已在别处保存了新版本', exact: true});
  await conflict.waitFor(); assert.equal(await conflict.getByRole('button').count(), 2);
  assert.equal(await conflict.getByRole('button', {name: '关闭', exact: true}).count(), 0);
  await shots('revision-conflict', conflict, 'section[aria-labelledby="d4"]');
  await page.keyboard.press('Escape'); await conflict.waitFor({state: 'hidden'});
  assert.equal(await page.getByRole('dialog', {name: '编辑正文', exact: true}).isVisible(), true);
  await until(page, () => page.locator('#section-text').evaluate(el => el === document.activeElement), Boolean);
  assert.equal(await page.locator('#section-text').inputValue(), '合成未保存的草稿。');
  await page.getByRole('button', {name: '预览差异', exact: true}).click(); await submit.click(); await conflict.waitFor();
  await conflict.getByRole('button', {name: /为基础，用我的内容保存/}).click();
  await until(page, () => api(page, 'GET', `/sections/${f.s.id}/text`), v => v.text === '合成未保存的草稿。');
  check('409 has exactly two actions; Escape returns focus to the retained editor and preserves the draft; explicit rebase saves it.');

  await page.getByRole('button', {name: '本节操作', exact: true}).click();
  await page.getByRole('menuitem', {name: '编辑正文', exact: true}).click();
  await page.locator('#section-text').fill('合成将被放弃的草稿。');
  const nextBase = await api(page, 'GET', `/sections/${f.s.id}`);
  await api(page, 'POST', `/sections/${f.s.id}/revisions`, {base_revision_id: nextBase.current_revision.id, text: '合成明确保留的最新正文。'});
  await page.getByRole('button', {name: '预览差异', exact: true}).click(); await submit.click(); await conflict.waitFor();
  await conflict.getByRole('button', {name: /放弃我的修改，查看/}).click();
  await conflict.waitFor({state: 'hidden'});
  assert.equal(await page.locator('.section-workspace[open]').count(), 0);
  assert.equal((await api(page, 'GET', `/sections/${f.s.id}/text`)).text, '合成明确保留的最新正文。');
  check('Explicit conflict discard closes the draft workspace and retains the latest server revision.');

  // The worker publishes new audio without changing directory versions.
  for (const kind of ['section', 'chapter']) {
   const target = await fixture(`合成${kind}删除核对`);
   await done(page, (await generate(page, target.s, models[0])).id);
   // Keep a historical rendition and a current rendition in the same count.
   const old = await api(page, 'GET', `/sections/${target.s.id}`);
   await api(page, 'POST', `/sections/${target.s.id}/revisions`, {base_revision_id: old.current_revision.id, text: '合成第二版正文。'});
   await page.goto(`${origin}/books/${target.b.id}`);
   const trigger = page.getByRole('button', {name: kind === 'chapter' ? '合成章 的操作' : '合成节 的操作', exact: true});
   await trigger.click(); await page.getByRole('menuitem', {name: kind === 'chapter' ? '删除这一章' : '删除这一节', exact: true}).click();
   const dialog = page.getByRole('dialog', {name: kind === 'chapter' ? '永久删除这一章？' : '永久删除这一节？', exact: true});
   const cancel = dialog.getByRole('button', {name: '取消', exact: true});
   await until(page, () => cancel.isEnabled(), Boolean);
   await until(page, () => cancel.evaluate(el => el === document.activeElement), Boolean);
   await page.keyboard.press('Escape'); await dialog.waitFor({state: 'hidden'});
   await until(page, () => trigger.evaluate(el => el === document.activeElement), Boolean);
   await trigger.click(); await page.getByRole('menuitem', {name: kind === 'chapter' ? '删除这一章' : '删除这一节', exact: true}).click();
   await until(page, () => cancel.isEnabled(), Boolean);
   assert.match(await dialog.innerText(), /1 个音频/);
   const before = await api(page, 'GET', `/books/${target.b.id}`);
   await done(page, (await generate(page, target.s, models[0])).id);
   const after = await api(page, 'GET', `/books/${target.b.id}`);
   assert.equal(before.version, after.version); assert.equal(before.chapters[0].version, after.chapters[0].version);
   let deletes = 0; const watch = request => {if (request.method() === 'DELETE') deletes++;}; page.on('request', watch);
   await dialog.getByRole('button', {name: '永久删除', exact: true}).click();
   await dialog.getByRole('alert').waitFor(); assert.match(await dialog.innerText(), /2 个音频/); assert.equal(deletes, 0);
   assert.equal(await dialog.getByRole('button', {name: '永久删除', exact: true}).isDisabled(), true);
   await shots(`delete-${kind}-reconfirm`, dialog, kind === 'chapter' ? 'section[aria-labelledby="d2"]' : 'section[aria-labelledby="d1"]');
   await dialog.getByRole('button', {name: '重新读取并确认', exact: true}).click();
   await until(page, () => dialog.getByRole('button', {name: '永久删除', exact: true}).isEnabled(), Boolean);
   await shots(`delete-${kind}-confirmed`, dialog, kind === 'chapter' ? 'section[aria-labelledby="d2"]' : 'section[aria-labelledby="d1"]');
   await dialog.getByRole('button', {name: '永久删除', exact: true}).click(); await dialog.waitFor({state: 'hidden'});
   page.off('request', watch); assert.equal(deletes, 1);
   assert.equal((await page.request.get(origin + `/api/v1/sections/${target.s.id}`)).status(), 404);
   check(`${kind} deletion refreshes worker-published all-revision audio counts, blocks the first DELETE, requires explicit reconfirmation and then deletes.`);
  }
  await viewerRegressions.readerTargets({page,fixture,check});
  assert.deepEqual(errors, []);
  await compare(browser, manifest); fs.writeFileSync(`${out}/manifest.json`, JSON.stringify(manifest, null, 2));
  check('Pinned Thorium finished with no page errors; generated scoped design comparison artifacts at both widths and themes.');
  await context.close();
 } catch (e) {fs.writeFileSync(`${out}/failure.txt`, e.stack); throw e;}
 finally {await browser.close();}
})().catch(e => {console.error(e.stack); process.exitCode = 1;});
