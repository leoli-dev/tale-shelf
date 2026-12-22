const assert = require('node:assert/strict');
const fs = require('node:fs');
const {heldResponse} = require('./chapter-delete-gates.cjs');
module.exports = async ({page, api, origin, width, focused, out}) => {
 const records = [], failures = [];
 const dialog = page.getByRole('dialog', {name: '永久删除这一章？'});
 const cancel = dialog.getByRole('button', {name: '取消', exact: true});
 const remove = dialog.getByRole('button', {name: '永久删除', exact: true});
 const trigger = chapter => page.locator(`#chapter-${chapter.id} > .p0-chapter`).getByRole('button', {name: `${chapter.title} 的操作`, exact: true});
 const flush = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
 async function fixture(title) {
  let b = await api(page, 'POST', '/books', {title});
  b = await api(page, 'POST', `/books/${b.id}/chapters`, {title}, {'If-Match': `"${b.version}"`});
  return b;
 }
 async function open(chapter) {
  await trigger(chapter).focus(); await page.keyboard.press('Enter'); await page.keyboard.press('End');
  await focused(page.getByRole('menuitem', {name: '删除这一章', exact: true}));
  await page.keyboard.press('Enter'); await dialog.waitFor();
 }
 async function scenario(name, run) {
  try {records.push({name, status: 'PASS', ...await run()});}
  catch (error) {records.push({name, status: 'FAIL', error: String(error)}); failures.push(error);}
  fs.writeFileSync(`${out}/followup-${width}.json`, JSON.stringify(records, null, 2));
 }
 await scenario('real reorder restores visible chapter focus', async () => {
  let b = await fixture('合成移位焦点');
  const chapter = b.chapters[0];
  for (let i = 0; i < 24; i++) b = await api(page, 'POST', `/books/${b.id}/chapters`, {title: `合成其他章 ${i}`}, {'If-Match': `"${b.version}"`});
  await page.goto(`${origin}/books/${b.id}`); await trigger(chapter).waitFor();
  const ids = b.chapters.map(c => c.id);
  await api(page, 'PUT', `/books/${b.id}/chapter-order`, {chapter_ids: [...ids.slice(1), ids[0]]}, {'If-Match': `"${b.version}"`});
  await open(chapter); await focused(cancel);
  await page.keyboard.press('Escape'); await focused(trigger(chapter)); await flush();
  const geometry = await trigger(chapter).evaluate(el => {const r = el.getBoundingClientRect(); return {top: r.top, bottom: r.bottom, height: innerHeight, scrollY, active: el === document.activeElement};});
  fs.writeFileSync(`${out}/reorder-${width}.json`, JSON.stringify(geometry, null, 2));
  assert.ok(geometry.active && geometry.top >= 0 && geometry.bottom <= geometry.height, JSON.stringify(geometry));
  await page.screenshot({path: `${out}/reorder-${width}.png`});
  return geometry;
 });
 await scenario('ordinary anchored delete still navigates to book main', async () => {
  const b = await fixture('合成锚点正常删除'), chapter = b.chapters[0];
  await page.goto(`${origin}/books/${b.id}/chapters/${chapter.id}`); await trigger(chapter).waitFor();
  await open(chapter); await focused(cancel); await remove.focus(); await page.keyboard.press('Enter');
  await page.waitForURL(`${origin}/books/${b.id}`); await page.locator('.book-page').waitFor(); await focused(page.locator('#main'));
  return {path: new URL(page.url()).pathname, mainFocused: true};
 });
 await scenario('anchored restore waits for destination commit and modal teardown', async () => {
  const b = await fixture('合成锚点调度'), chapter = b.chapters[0];
  await page.goto(`${origin}/books/${b.id}/chapters/${chapter.id}`); await trigger(chapter).waitFor();
  await page.evaluate(() => {
   window.anchorRace = {armed: false, forced: 0, attempts: []};
   const replace = history.replaceState.bind(history), frame = window.requestAnimationFrame.bind(window), focus = HTMLElement.prototype.focus;
   history.replaceState = (...args) => {
    const source = location.pathname; replace(...args);
    if (/\/chapters\/[^/]+$/.test(source) && /^\/books\/[^/]+$/.test(location.pathname)) window.anchorRace.armed = true;
   };
   // Give the router its earliest possible turn before a pending concurrent
   // React commit. A synchronous destination handoff must already be complete.
   window.requestAnimationFrame = callback => {
    if (window.anchorRace.armed) {window.anchorRace.armed = false; window.anchorRace.forced++; queueMicrotask(() => callback(performance.now())); return 0;}
    return frame(callback);
   };
   HTMLElement.prototype.focus = function (...args) {
    const result = focus.apply(this, args);
    if (this.id === 'main') window.anchorRace.attempts.push({modal: Boolean(document.querySelector('dialog[open]')), acquired: document.activeElement === this, destination: !document.querySelector('[data-chapter-block]')});
    return result;
   };
  });
  await open(chapter); await focused(cancel); await remove.focus(); await page.keyboard.press('Enter');
  await page.waitForURL(`${origin}/books/${b.id}`); await page.locator('.book-page').waitFor(); await flush();
  const race = await page.evaluate(() => ({...window.anchorRace, active: document.activeElement?.id}));
  fs.writeFileSync(`${out}/anchor-race-${width}.json`, JSON.stringify(race, null, 2));
  assert.equal(race.forced, 1); assert.equal(race.active, 'main');
  assert.ok(race.attempts.some(a => a.acquired && !a.modal && a.destination), JSON.stringify(race));
  return race;
 });
 await scenario('late committed delete preserves departed route and focus', async () => {
  const b = await fixture('合成后台删除'), chapter = b.chapters[0];
  const path = `/books/${b.id}/chapters/${chapter.id}`;
  const phases=[];const phase=async name=>{phases.push({name,...await page.evaluate(()=>({path:location.pathname,active:document.activeElement?.outerHTML.slice(0,400),dialogs:document.querySelectorAll('dialog[open]').length}))});fs.writeFileSync(`${out}/late-delete-phases-${width}.json`,JSON.stringify(phases,null,2));};
  await phase('before source navigation');
  await page.goto(origin + path); await trigger(chapter).waitFor();
  await page.locator('a[href="/library"]:visible').first().click(); await page.locator('.library-toolbar').waitFor();
  await page.goBack(); await page.waitForURL(origin + path); await trigger(chapter).waitFor();
  await phase('source committed; waiting for history focus restoration');
  // The preceding click was captured as this history entry's focus target.
  // Let the router finish restoring it before a new menu/dialog claims focus.
  await focused(page.locator('a[href="/library"]:visible').first());
  await phase('source history focus restored; opening menu');
  await open(chapter); await phase('dialog opened; waiting for Cancel'); await focused(cancel);
  await phase('Cancel focused');
  await heldResponse(page, `/api/v1/chapters/${chapter.id}`, {method: 'DELETE'}, async gate => {
   await phase('before DELETE'); await remove.focus(); await page.keyboard.press('Enter'); assert.equal(await gate.received(), 204);
   await phase('DELETE committed; response held');
   await page.goForward(); await page.waitForURL(origin + '/library'); await page.locator('.library-toolbar').waitFor();
   // Let the user's history navigation restore its own view before placing
   // deliberate focus; only the later DELETE completion is under test here.
   await flush(); await phase('library committed; before deliberate main focus'); await page.locator('#main').focus(); await focused(page.locator('#main'));
   await phase('deliberate main focus confirmed; releasing DELETE'); await gate.release(); await flush();
   await phase('DELETE response released');
  });
  const state = await page.evaluate(() => ({path: location.pathname, active: document.activeElement?.id}));
  fs.writeFileSync(`${out}/late-delete-${width}.json`, JSON.stringify(state, null, 2));
  assert.deepEqual(state, {path: '/library', active: 'main'});
  assert.equal((await api(page, 'GET', `/books/${b.id}`)).chapters.length, 0);
  return {...state, realDeleteCommitted: true};
 });
 // Missing first and second GETs fail in a bounded time, with no lingering hold.
 for (const ordinal of [1, 2]) await scenario(`missing GET ${ordinal} times out and releases`, async () => {
  const start = Date.now();
  await assert.rejects(heldResponse(page, '/api/v1/auth/session', {ordinal, timeout: 100}, async gate => {
   if (ordinal === 2) await page.evaluate(async () => {await fetch('/api/v1/auth/session?initialize=false');});
   return gate.received();
  }), /Timeout/);
  assert.equal(await page.evaluate(() => Boolean(window.chapterFetchHold)), false);
  assert.ok(Date.now() - start < 3000);
  return {elapsedMs: Date.now() - start, released: true};
 });
 await scenario('assertion failure releases a buffered GET', async () => {
  await assert.rejects(heldResponse(page, '/api/v1/auth/session', {}, async gate => {
   await page.evaluate(() => {window.gateProbeDone = false; window.gateProbe = fetch('/api/v1/auth/session?initialize=false').then(r => r.json()).then(() => {window.gateProbeDone = true;});});
   assert.equal(await gate.received(), 200);
   throw Error('intentional assertion failure');
  }), /intentional assertion failure/);
  await page.waitForFunction(() => window.gateProbeDone);
  assert.equal(await page.evaluate(() => Boolean(window.chapterFetchHold)), false);
  return {released: true};
 });
 await scenario('safety deadline releases response and explicit release rejects expiry', async () => {
  let deliveredBeforeRelease = false;
  await assert.rejects(heldResponse(page, '/api/v1/auth/session', {timeout: 400}, async gate => {
   await page.evaluate(() => {window.expiryProbeDone = false; window.expiryProbe = fetch('/api/v1/auth/session?initialize=false').then(r => r.json()).then(() => {window.expiryProbeDone = true;});});
   assert.equal(await gate.received(), 200);
   await page.waitForFunction(() => window.expiryProbeDone);
   deliveredBeforeRelease = true;
   await gate.release();
  }), /deadline expired/);
  assert.equal(deliveredBeforeRelease, true);
  assert.equal(await page.evaluate(() => Boolean(window.chapterFetchHold)), false);
  return {safetyDelivered: true, lateExplicitReleaseRejected: true, cleaned: true};
 });
 assert.equal(failures.length, 0, `${failures.length} follow-up failures; see followup-${width}.json`);
 return records;
};
