const assert = require('node:assert/strict');
const fs = require('node:fs');
const {chromium} = require('playwright-core');
const {installFetchGates, heldResponse} = require('./chapter-delete-gates.cjs');
const {executablePath} = require('./design-compare.cjs');
const origin = 'https://gateway', out = process.env.EVIDENCE_DIR;
async function api(page, method, endpoint, data, headers = {}) {
 const session = await (await page.request.get(origin + '/api/v1/auth/session')).json();
 const response = await page.request.fetch(origin + '/api/v1' + endpoint, {method,
  headers: {Origin: origin, 'X-CSRF-Token': session.csrf_token, ...headers}, ...(data === undefined ? {} : {data})});
 assert.ok(response.ok(), `${method} ${endpoint}: ${response.status()} ${await response.text()}`);
 return response.status() === 204 ? null : response.json();
}
async function focused(locator) {
 try {await locator.page().waitForFunction(el => document.activeElement === el, await locator.elementHandle(), {timeout: 10000});}
 catch (error) {console.error('Focus mismatch', await locator.page().evaluate(() => ({active: document.activeElement?.outerHTML.slice(0, 300), dialogs: [...document.querySelectorAll('dialog[open]')].map(el => el.textContent)}))); throw error;}
}
(async () => {
 const browser = await chromium.launch({executablePath, args: ['--no-sandbox', '--disable-dev-shm-usage']});
 const results = [], errors = [];
 try {
  assert.match(browser.version(), /^138\./);
  for (const width of [390, 1440]) {
   console.log('Focus regression viewport', width);
   const context = await browser.newContext({viewport: {width, height: width === 390 ? 844 : 900}, ignoreHTTPSErrors: true});
   await installFetchGates(context);
   const page = await context.newPage();
   page.setDefaultTimeout(10000);
   page.on('pageerror', e => errors.push(e.message));
   await page.goto(origin + '/library');
   await page.getByLabel('用户名', {exact: true}).fill('admin');
   await page.getByLabel('密码', {exact: true}).fill('synthetic-admin-password');
   await page.getByRole('button', {name: '登录', exact: true}).click();
   if (await page.getByLabel('当前密码', {exact: true}).isVisible()) {
    await page.getByLabel('当前密码', {exact: true}).fill('synthetic-admin-password');
    await page.getByLabel('新密码', {exact: true}).fill('synthetic-admin-password');
    await page.getByLabel('确认新密码', {exact: true}).fill('synthetic-admin-password');
    await page.getByRole('button', {name: '保存新密码', exact: true}).click();
   }
   await page.locator('.library-toolbar').waitFor();
   let b = await api(page, 'POST', '/books', {title: '合成焦点回归'});
   b = await api(page, 'POST', `/books/${b.id}/chapters`, {title: '合成章节'}, {'If-Match': `"${b.version}"`});
   const chapter = b.chapters[0];
   const section = await api(page, 'POST', `/chapters/${chapter.id}/sections`, {title: '合成小节', text: '合成正文'}, {'If-Match': `"${chapter.version}"`});
   await page.goto(`${origin}/books/${b.id}`);
   const trigger = page.locator(`#chapter-${chapter.id} > .p0-chapter`).getByRole('button', {name: '合成章节 的操作', exact: true});
   const dialog = page.getByRole('dialog', {name: '永久删除这一章？'});
   const cancel = dialog.getByRole('button', {name: '取消', exact: true});
   const remove = dialog.getByRole('button', {name: '永久删除', exact: true});
   await trigger.waitFor();
   async function open() {
    await trigger.focus(); await page.keyboard.press('Enter');
    await page.keyboard.press('End');
    await focused(page.getByRole('menuitem', {name: '删除这一章', exact: true}));
    await page.keyboard.press('Enter'); await dialog.waitFor();
   }
   async function close() {
    await page.keyboard.press('Escape'); await dialog.waitFor({state: 'hidden'}); await focused(trigger);
   }
   // Hold a real fresh GET, rather than substituting a count or calling component handlers.
   const pattern = `/api/v1/books/${b.id}`;
   await heldResponse(page, pattern, {}, async gate => {
    await open(); assert.equal(await gate.received(), 200);
    console.log('Held fresh chapter response', width);
    assert.equal(await cancel.isDisabled(), true);
    assert.equal(await dialog.getByRole('button', {name: '正在处理…', exact: true}).isDisabled(), true);
    await dialog.evaluate(el => {window.pendingCancelPrevented = false; el.addEventListener('cancel', e => queueMicrotask(() => {window.pendingCancelPrevented = e.defaultPrevented;}), {once: true});});
    await page.keyboard.press('Escape');
    await page.waitForFunction(() => window.pendingCancelPrevented);
    assert.equal(await dialog.isVisible(), true);
    assert.equal(await cancel.isDisabled(), true);
    await gate.release(); await focused(cancel);
   });
   await page.keyboard.press('Shift+Tab'); await focused(remove);
   await page.keyboard.press('Tab'); await focused(cancel);
   await page.screenshot({path: `${out}/chapter-${width}.png`});
   await close();
   console.log('Cancel, wrap and restore passed', width);
   for (let i = 0; i < 3; i++) {await open(); await focused(cancel); await close();}
   // The passing section control must continue to restore its visible trigger.
   const sectionTrigger = page.locator(`[data-drop-id="${section.id}"]`).getByRole('button', {name: '合成小节 的操作', exact: true});
   await sectionTrigger.focus(); await page.keyboard.press('Enter'); await page.keyboard.press('End'); await page.keyboard.press('Enter');
   const sectionDialog = page.getByRole('dialog', {name: '永久删除这一节？'});
   await focused(sectionDialog.getByRole('button', {name: '取消', exact: true}));
   await page.keyboard.press('Escape'); await focused(sectionTrigger);
   // A fresh check discovers a chapter removed by another client: safe fallback.
   b = await api(page, 'GET', `/books/${b.id}`);
   await api(page, 'DELETE', `/chapters/${chapter.id}`, undefined, {'If-Match': `"${b.version}"`});
   await heldResponse(page, pattern, {}, async gate => {
    await open(); assert.equal(await gate.received(), 200); await gate.release();
    await dialog.waitFor({state: 'hidden'}); await focused(page.locator('#book-search'));
   });
   // Successful deletion closes before the post-delete load ends. A deliberate
   // navigation-link focus during that load must survive its eventual response.
   b = await api(page, 'GET', `/books/${b.id}`);
   b = await api(page, 'POST', `/books/${b.id}/chapters`, {title: '合成待删除'}, {'If-Match': `"${b.version}"`});
   const doomed = b.chapters[0];
   await page.reload();
   const doomedTrigger = page.locator(`#chapter-${doomed.id} > .p0-chapter`).getByRole('button', {name: '合成待删除 的操作', exact: true});
   await doomedTrigger.focus(); await page.keyboard.press('Enter'); await page.keyboard.press('End'); await page.keyboard.press('Enter'); await focused(cancel);
   await heldResponse(page, pattern, {ordinal: 2}, async gate => {
    await remove.click(); assert.equal(await gate.received(), 200); await dialog.waitFor({state: 'hidden'});
    const deliberate = page.getByRole('link', {name: '导入文件夹到本书', exact: true});
    await deliberate.focus(); await gate.release();
    await page.waitForFunction(() => !document.querySelector('.p0-actions button:disabled'));
    await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
    await focused(deliberate);
   });
   await require('./chapter-delete-followup.cjs')({page, api, origin, width, focused, out});
   results.push({width, heldRealRefetch: true, pendingControlsDisabled: true, pendingEscapePrevented: true, cancelFirst: true, wrap: true, rapidReopen: 3, sectionControl: true, missingChapterFallback: true, deliberateFocusAfterDeleteLoad: true});
   await api(page, 'POST', '/auth/logout'); await context.close();
  }
  assert.deepEqual(errors, []);
 } catch (error) {
  console.error('Primary regression failure:', error);
  throw error;
 } finally {
  fs.writeFileSync(`${out}/results.json`, JSON.stringify({browser: browser.version(), results, errors}, null, 2));
  await browser.close();
 }
})().catch(e => {console.error(e); process.exitCode = 1;});
