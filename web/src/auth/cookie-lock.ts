// Best-effort cross-tab ordering for explicit cookie changes. The server keeps
// anonymous initialization separate from the authenticated cookie in every browser.
export async function withCookieLock(browser: Window, run: () => Promise<void>): Promise<void> {
  let entered = false;
  try {
    const locks = browser.navigator.locks;
    if (locks) {
      await locks.request('taleshelf.session.discovery', () => {
        entered = true;
        return run();
      });
      return;
    }
  } catch (error) {
    if (entered) throw error; // Never replay an operation that already started.
  }
  await run();
}
