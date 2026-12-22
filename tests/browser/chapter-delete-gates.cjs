// Buffer a real native HTTP result; no route.fulfill races or response fixtures.
async function installFetchGates(context) {
 await context.addInitScript(() => {
  const native = window.fetch.bind(window);
  window.fetch = async (input, options) => {
   const hold = window.chapterFetchHold;
   const match = hold && (options?.method ?? 'GET') === hold.method && new URL(input, location.origin).pathname === hold.path;
   const selected = match && --hold.remaining === 0;
   const response = await native(input, options);
   if (selected) {
    await response.clone().arrayBuffer();
    hold.status = response.status;
    await hold.gate;
    hold.delivered = true;
   }
   return response;
  };
 });
}
async function heldResponse(page, path, {method = 'GET', ordinal = 1, timeout = 10000} = {}, run) {
 await page.evaluate(({path, method, ordinal, timeout}) => {
  if (window.chapterFetchHold) throw Error('Fetch hold already armed');
  const hold = {path, method, remaining: ordinal};
  hold.gate = new Promise(resolve => {hold.release = resolve;});
  // Even an assertion failure before buffering must not leave native fetch held.
  hold.timer = setTimeout(() => {hold.expired = true; hold.release();}, timeout);
  window.chapterFetchHold = hold;
 }, {path, method, ordinal, timeout});
 const release = (checkDeadline = false) => page.evaluate(checkDeadline => {
  const hold = window.chapterFetchHold;
  if (hold) {
   if (checkDeadline && hold.expired) throw Error('Fetch hold safety deadline expired before explicit release');
   clearTimeout(hold.timer); hold.release();
  }
 }, checkDeadline);
 try {
  return await run({
   received: async () => {
    await page.waitForFunction(() => window.chapterFetchHold?.status !== undefined, null, {timeout});
    return page.evaluate(() => window.chapterFetchHold.status);
   },
   release: async () => {
    await release(true);
    await page.waitForFunction(() => window.chapterFetchHold?.delivered, null, {timeout});
   },
  });
 } finally {
  if (!page.isClosed()) {
   await release();
   await page.evaluate(() => {delete window.chapterFetchHold;});
  }
 }
}
module.exports = {installFetchGates, heldResponse};
