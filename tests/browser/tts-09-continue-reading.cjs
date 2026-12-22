const assert = require('node:assert/strict');
const fs = require('node:fs');
const {chromium} = require('playwright-core');
const {installFetchGates, heldResponse} = require('./chapter-delete-gates.cjs');
const {compare} = require('./design-compare.cjs');
const origin = 'https://gateway', out = process.env.EVIDENCE_DIR;
const results = [], errors = [], captures = [];
async function api(page, method, path, data, headers = {}, status = 200) {
 const session = await (await page.request.get(origin + '/api/v1/auth/session')).json();
 const response = await page.request.fetch(origin + '/api/v1' + path, {method,
  headers: {Origin: origin, 'X-CSRF-Token': session.csrf_token, ...headers}, ...(data === undefined ? {} : {data})});
 assert.equal(response.status(), status, `${method} ${path}: ${await response.text()}`);
 return status === 204 ? null : response.json();
}
async function check(page, mode, survivor, race) {
 const chapterRemoval = mode.startsWith('chapter');
 let book = await api(page, 'POST', '/books', {title: '合成阅读回归'}, {}, 201);
 const bookPath = '/books/' + book.id;
 book = await api(page, 'POST', bookPath + '/chapters', {title: '待删除章'}, {'If-Match': `"${book.version}"`}, 201);
 const chapter = book.chapters[0];
 const section = await api(page, 'POST', '/chapters/' + chapter.id + '/sections', {title: '待删除节', text: '合成正文'}, {'If-Match': `"${chapter.version}"`}, 201);
 book = await api(page, 'GET', bookPath);
 let target = section, targetChapter = book.chapters[0];
 if (survivor) {
  if (chapterRemoval) {
   book = await api(page, 'POST', bookPath + '/chapters', {title: '保留章'}, {'If-Match': `"${book.version}"`}, 201);
   targetChapter = book.chapters[1];
  }
  target = await api(page, 'POST', '/chapters/' + targetChapter.id + '/sections', {title: '保留节', text: '保留的合成正文'}, {'If-Match': `"${targetChapter.version}"`}, 201);
 }
 const chapterPath = bookPath + '/chapters/' + chapter.id;
 const readingPath = bookPath + '/reading-progress';
 await api(page, 'PUT', readingPath, {section_id: target.id, revision_id: target.current_revision.id, char_offset: 1, client_ts_ms: Date.now()});
 const initial = mode === 'reader-action' ? chapterPath + '/sections/' + section.id : mode === 'chapter-anchor' ? chapterPath : bookPath;
 await page.goto(origin + initial);
 if (mode === 'reader-action') {
  await page.getByRole('heading', {name: section.title, exact: true}).waitFor();
  await page.getByRole('button', {name: '本节操作', exact: true}).click();
  await page.getByRole('menuitem', {name: '删除这一节', exact: true}).click();
  if (survivor) {
   // Entering the reader saves that section. Model another client saving a
   // surviving target once the reader has unmounted, then refresh confirmation.
   const confirmation = page.getByRole('dialog', {name: '永久删除这一节？'});
   await confirmation.getByRole('button', {name: '取消', exact: true}).waitFor();
   await page.waitForFunction(() => ![...document.querySelectorAll('dialog[open] button')].find(el => el.textContent === '取消')?.disabled);
   await api(page, 'PUT', readingPath, {section_id: target.id, revision_id: target.current_revision.id, char_offset: 1, client_ts_ms: Date.now() + 1000});
   await confirmation.getByRole('button', {name: '取消', exact: true}).click();
   await page.locator(`[data-drop-id="${section.id}"] button[aria-haspopup="menu"]`).click();
   await page.getByRole('menuitem', {name: '删除这一节', exact: true}).click();
  }
 }
 const link = page.locator('.continue-reading a');
 await page.waitForFunction(id => document.querySelector('.continue-reading a')?.getAttribute('href').includes('/sections/' + id), target.id);
 const href = await link.getAttribute('href');
 assert.ok(href.includes('/sections/' + target.id));
 await link.evaluate(el => {window.savedReadingLink = el;});
 const dialog = page.getByRole('dialog', {name: chapterRemoval ? '永久删除这一章？' : '永久删除这一节？'});
 async function open() {
  if (mode !== 'reader-action') {
   const trigger = chapterRemoval ? page.locator(`#chapter-${chapter.id} > .p0-chapter button[aria-haspopup="menu"]`) : page.locator(`[data-drop-id="${section.id}"] button[aria-haspopup="menu"]`);
   await trigger.click();
   await page.getByRole('menuitem', {name: chapterRemoval ? '删除这一章' : '删除这一节', exact: true}).click();
  }
  await dialog.waitFor();
  await dialog.getByRole('button', {name: '永久删除', exact: true}).waitFor();
  await page.waitForFunction(() => ![...document.querySelectorAll('dialog[open] button')].find(el => el.textContent === '永久删除')?.disabled);
 }
 async function assertTarget() {
  if (survivor) {
   await link.waitFor();
   assert.equal(await link.getAttribute('href'), href);
   if (mode !== 'chapter-anchor') assert.equal(await link.evaluate(el => el === window.savedReadingLink), true, 'surviving CTA keeps its DOM node');
  } else assert.equal(await link.count(), 0, 'deleted target must be absent');
 }
 async function remove() {
  const deleted = page.waitForResponse(r => r.request().method() === 'DELETE' && new URL(r.url()).pathname === '/api/v1/' + (chapterRemoval ? 'chapters/' + chapter.id : 'sections/' + section.id));
  await dialog.getByRole('button', {name: '永久删除', exact: true}).click();
  assert.equal((await deleted).status(), 204);
 }
 if (race === 'directory') {
  await open();
  await heldResponse(page, '/api/v1' + bookPath, {ordinal: 2}, async gate => {
   await remove(); assert.equal(await gate.received(), 200);
   // The fresh directory is still buffered: success itself must hide deleted links.
   if (mode === 'chapter-anchor' && survivor) assert.equal(await link.count(), 0, 'destination waits for its directory');
   else await assertTarget();
   await gate.release();
  });
 } else {
  // Opening confirmation refreshes the directory and starts a real pre-delete progress read.
  // Reader-action opens on mount, so explicitly re-read confirmation to start that read.
  if (mode === 'reader-action') await open();
  await heldResponse(page, '/api/v1' + readingPath, {}, async gate => {
   if (mode === 'reader-action') {
    await dialog.getByRole('button', {name: '取消', exact: true}).click();
    const trigger = page.locator(`[data-drop-id="${section.id}"] button[aria-haspopup="menu"]`);
    await trigger.click(); await page.getByRole('menuitem', {name: '删除这一节', exact: true}).click();
    await open();
   } else await open();
   assert.equal(await gate.received(), 200);
   await remove(); await dialog.waitFor({state: 'hidden'});
   if (mode === 'chapter-anchor' && survivor) await link.waitFor();
   await assertTarget();
   await gate.release();
  });
 }
 await dialog.waitFor({state: 'hidden'});
 await page.waitForFunction(() => !document.querySelector('.book-page .p0-actions button:disabled'));
 await assertTarget();
 assert.equal(new URL(page.url()).pathname, mode === 'reader-action' ? chapterPath : bookPath);
 await api(page, 'GET', readingPath, undefined, {}, survivor ? 200 : 404);
 await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
 await assertTarget();
 if (race === 'directory') {
  for (const theme of ['dark', 'light']) {
   await page.emulateMedia({colorScheme: theme});
   const name = `${mode}-${survivor ? 'survives' : 'cleared'}-${page.viewportSize().width}-${theme}`;
   await page.screenshot({path: `${out}/${name}.png`});
   captures.push({name, actual: `${out}/${name}.png`, design: `/design/p0-rebuild/png/book-${page.viewportSize().width}${theme === 'light' ? '-light' : ''}.png`, viewport: page.viewportSize(), theme, caption: 'Existing book layout; confirmed deletion reconciles Continue Reading. Synthetic data differs from reference.'});
  }
 }
 results.push({mode, survivor, race, width: page.viewportSize().width, passed: true});
}
(async () => {
 const browser = await chromium.launch({executablePath: '/usr/bin/thorium-browser', args: ['--no-sandbox', '--disable-dev-shm-usage']});
 try {
  assert.equal(browser.version(), '138.0.7204.303');
  const context = await browser.newContext({ignoreHTTPSErrors: true, viewport: {width: 1440, height: 900}, deviceScaleFactor: 2, colorScheme: 'dark'});
  await installFetchGates(context);
  const page = await context.newPage(); page.setDefaultTimeout(10000);
  page.on('pageerror', e => errors.push(e.message));
  await page.goto(origin + '/library');
  await page.getByLabel('用户名', {exact: true}).fill('admin');
  await page.getByLabel('密码', {exact: true}).fill('synthetic-admin-password');
  await page.getByRole('button', {name: '登录', exact: true}).click();
  await page.locator('.library-toolbar').waitFor();
  for (const mode of ['book-toc', 'reader-action', 'chapter-book', 'chapter-anchor']) {
   await page.setViewportSize({width: mode === 'reader-action' ? 390 : 1440, height: mode === 'reader-action' ? 844 : 900});
   await page.emulateMedia({colorScheme: mode === 'reader-action' ? 'light' : 'dark'});
   for (const survivor of [false, true]) for (const race of ['directory', 'progress']) {
    console.log('Checking', mode, survivor, race); await check(page, mode, survivor, race);
   }
  }
  await compare(browser, captures);
  assert.deepEqual(errors, []);
 } finally {
  fs.writeFileSync(`${out}/results.json`, JSON.stringify({browser: browser.version(), results, errors}, null, 2));
  await browser.close();
 }
})().catch(e => {console.error(e); process.exitCode = 1;});
