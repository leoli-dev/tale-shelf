import { test } from 'node:test';
import assert from 'node:assert/strict';
import { AuthController } from '../src/auth/controller.ts';
import { SessionContext } from '../src/api/session.ts';
const anonymous = () => ({ user: null, csrf_token: 'anon' });
const user = (role = 'user', forced = false) => ({ id: 'a', display_name: '甲', role, active: true, must_change_password: forced });
const authenticated = (role = 'user', forced = false) => ({ user: user(role, forced), csrf_token: 'auth' });
function deferred() { let resolve; const promise = new Promise(r => { resolve = r; }); return { promise, resolve }; }
function observe(controller) { let state; controller.subscribe(s => { state = s; }); return () => state; }
const tick = () => new Promise(resolve => setImmediate(resolve));
function focusBrowser() {
  let version = null, counter = 0;
  return Object.assign(new EventTarget(), {
    navigator: {}, crypto: { randomUUID: () => `version-${++counter}` },
    document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    localStorage: { getItem: () => version, setItem: (_key, value) => { version = value; } },
  });
}

test('same-anonymous focus keeps the failure and cannot cancel retry initialization or its POST', async () => {
  const ctx = new SessionContext(), browser = focusBrowser(), init = deferred(), post = deferred(), started = deferred();
  let attempts = 0, initialize = 0;
  const auth = new AuthController({ async request(path, options) {
    if (path === '/auth/session') {
      if (options?.query?.initialize === 'false') return { user: null, csrf_token: 'passive-token' };
      if (++initialize === 2) return init.promise;
      return anonymous();
    }
    if (path === '/auth/login') {
      if (++attempts === 1) throw { status: 401 };
      assert.equal(ctx.getCsrf(), 'retry-token'); started.resolve(); return post.promise;
    }
    if (path === '/me') return user();
  } }, ctx), state = observe(auth), stop = auth.watchBrowser(browser);
  try {
    await auth.refresh(); await auth.login('synthetic', 'wrong', true);
    const failure = state();
    browser.dispatchEvent(new Event('focus')); await tick();
    assert.strictEqual(state(), failure); assert.match(state().message, /用户名或密码/);
    const retry = auth.login('synthetic', 'correct', true); await tick();
    const pending = state();
    browser.dispatchEvent(new Event('focus')); await tick();
    assert.strictEqual(state(), pending); assert.equal(state().signingIn, true);
    init.resolve({ user: null, csrf_token: 'retry-token' }); await started.promise;
    browser.dispatchEvent(new Event('focus')); await tick();
    assert.strictEqual(state(), pending); assert.equal(ctx.getCsrf(), 'retry-token'); assert.equal(attempts, 2);
    post.resolve(authenticated()); await retry;
    assert.equal(state().phase, 'authenticated'); assert.equal(attempts, 2);
  } finally { stop(); }
});

test('late anonymous probes cannot replace completed login or its later failure', async () => {
  for (const success of [true, false]) {
    const ctx = new SessionContext(), started = deferred(), post = deferred(), probe = deferred();
    let holdProbe = false;
    const auth = new AuthController({ async request(path, options) {
      if (path === '/auth/session') return holdProbe && options?.query?.initialize === 'false' ? probe.promise : anonymous();
      if (path === '/auth/login') { started.resolve(); await post.promise; if (!success) throw { status: 401 }; return authenticated(); }
      if (path === '/me') return user();
    } }, ctx), state = observe(auth);
    await auth.refresh(); const login = auth.login('synthetic', 'synthetic', false); await started.promise;
    holdProbe = true; const checking = auth.recheck();
    post.resolve(); await login; const completed = state(); const token = ctx.getCsrf();
    probe.resolve(anonymous()); await checking;
    assert.strictEqual(state(), completed); assert.equal(ctx.getCsrf(), token);
    if (success) assert.equal(auth.guard('a')(), true);
    else assert.match(state().message, /用户名或密码/);
  }
});

test('an actor change during retry fences that attempt and accepts fresh discovery after it settles', async () => {
  const ctx = new SessionContext(), init = deferred(), started = deferred();
  const actor = id => ({ user: { ...user(), id }, csrf_token: `session-${id}` });
  let server = anonymous(), holdInit = false, writes = 0;
  const auth = new AuthController({ async request(path, options) {
    if (path === '/auth/session') {
      if (holdInit && options?.query?.initialize !== 'false') { started.resolve(); return init.promise; }
      return server;
    }
    if (path === '/auth/login') { writes++; return authenticated(); }
    if (path === '/me') return server.user;
  } }, ctx), state = observe(auth);
  await auth.refresh(); holdInit = true;
  const login = auth.login('synthetic', 'synthetic', false); await started.promise;
  server = actor('b'); const checking = auth.recheck(); await tick();
  assert.equal(state().phase, 'loading'); assert.equal(ctx.getCsrf(), null);
  server = actor('c'); init.resolve(anonymous()); await Promise.all([login, checking]);
  assert.equal(writes, 0); assert.equal(state().user.id, 'c'); assert.equal(auth.guard('c')(), true);
});

test('actual expiration invalidates authenticated guards before fresh discovery completes', async () => {
  const ctx = new SessionContext(), fresh = deferred(); let reads = 0;
  const auth = new AuthController({ async request(path) {
    if (path === '/auth/session') { reads++; return reads === 1 ? authenticated() : reads === 2 ? undefined : fresh.promise; }
    if (path === '/me') return user();
  } }, ctx), state = observe(auth);
  await auth.refresh(); const guard = auth.guard('a'); const checking = auth.recheck(); await tick();
  assert.equal(state().phase, 'loading'); assert.equal(guard(), false); assert.equal(ctx.getCsrf(), null);
  fresh.resolve(undefined); await checking; assert.equal(state().phase, 'anonymous'); assert.equal(guard(), false);
});

test('a stale login POST cannot adopt its actor after a probe observed an actor change', async () => {
  const ctx = new SessionContext(), post = deferred(), started = deferred(), adopted = [];
  const actor = id => ({ user: { ...user(), id }, csrf_token: `session-${id}` });
  let server = anonymous(), writes = 0;
  const auth = new AuthController({ async request(path) {
    if (path === '/auth/session') return server;
    if (path === '/auth/login') { writes++; started.resolve(); return post.promise; }
    if (path === '/me') return server.user;
  } }, ctx, id => adopted.push(id)), state = observe(auth);
  await auth.refresh(); const login = auth.login('synthetic', 'synthetic', false); await started.promise;
  server = actor('b'); const checking = auth.recheck(); await tick(); assert.equal(state().phase, 'loading');
  server = actor('c'); post.resolve(authenticated()); await Promise.all([login, checking]);
  assert.equal(writes, 1); assert.deepEqual(adopted, ['c']); assert.equal(state().user.id, 'c');
});

test('failed sign-in stays anonymous, suppresses duplicate submit and retries with fresh CSRF', async () => {
  for (const status of [401, 429, 503]) {
    const ctx = new SessionContext(), gate = deferred();
    let attempts = 0, sessions = 0;
    const api = { async request(path) {
      if (path === '/auth/session') return { user: null, csrf_token: `anon-${++sessions}` };
      if (path === '/auth/login') { attempts++; await gate.promise; if (attempts === 1) throw { status, message: 'PRIVATE SERVER DETAIL' }; return authenticated(); }
      if (path === '/me') return user();
    } };
    const auth = new AuthController(api, ctx), state = observe(auth);
    await auth.refresh();
    const pending = auth.login('synthetic', 'wrong', true);
    assert.equal(state().phase, 'anonymous'); assert.equal(state().signingIn, true);
    await auth.login('synthetic', 'wrong', true);
    gate.resolve(); await pending;
    assert.equal(attempts, 1); assert.equal(state().phase, 'anonymous');
    assert.equal(state().signingIn, undefined); assert.doesNotMatch(state().message, /PRIVATE/);
    assert.equal(ctx.getCsrf(), null);
    await auth.login('synthetic', 'correct', true);
    assert.equal(state().phase, 'authenticated'); assert.equal(attempts, 2); assert.equal(sessions, 3);
  }
});

test('session bootstrap, login, me and logout use server session and memory csrf', async () => {
  const ctx = new SessionContext(); let server = anonymous(); const calls = [];
  const api = { async request(path, options) { calls.push([path, options, ctx.getCsrf()]);
    if (path === '/auth/session') return server;
    if (path === '/auth/login') { server = authenticated('admin'); return server; }
    if (path === '/me') return user('admin');
    if (path === '/auth/logout') { server = anonymous(); return; }
  } };
  const auth = new AuthController(api, ctx), state = observe(auth);
  await auth.refresh(); assert.equal(state().phase, 'anonymous'); assert.equal(ctx.getCsrf(), 'anon');
  await auth.login('a', 'password', false); assert.equal(state().user.role, 'admin'); assert.equal(ctx.getCsrf(), 'auth');
  assert.equal(calls.find(c => c[0] === '/auth/login')[2], 'anon');
  await auth.logout(); assert.equal(state().phase, 'anonymous'); assert.equal(calls.find(c => c[0] === '/auth/logout')[2], 'auth');
});

test('logout waits for stale login before revoking the rotated cookie', async () => {
  const ctx = new SessionContext(), gate = deferred(), started = deferred(); let server = anonymous(); const calls = [];
  const api = { async request(path) { calls.push(path); if (path === '/auth/session') return server;
    if (path === '/auth/login') { started.resolve(); await gate.promise; server = authenticated(); return server; }
    if (path === '/auth/logout') { assert.equal(ctx.getCsrf(), 'auth'); server = anonymous(); return; }
    if (path === '/me') return user();
  } };
  const auth = new AuthController(api, ctx), state = observe(auth); await auth.refresh();
  const login = auth.login('a', 'secret', false); await started.promise;
  const logout = auth.logout(); const refresh = auth.refresh();
  gate.resolve(); await Promise.all([login, logout, refresh]);
  assert.equal(state().phase, 'anonymous'); assert.deepEqual(calls, ['/auth/session', '/auth/session', '/auth/login', '/auth/session', '/auth/logout', '/auth/session']);
});

test('stale bootstrap cannot restore identity after logout', async () => {
  const gate = deferred(); let count = 0; const ctx = new SessionContext();
  const api = { async request(path) { if (path === '/auth/session') { count++; if (count === 1) { await gate.promise; return authenticated(); } return anonymous(); } throw Error('unexpected'); } };
  const auth = new AuthController(api, ctx), state = observe(auth);
  const refresh = auth.refresh(); await Promise.resolve(); const logout = auth.logout(); gate.resolve(); await Promise.all([refresh, logout]);
  assert.equal(state().phase, 'anonymous'); assert.equal(ctx.getCsrf(), 'anon');
});

test('unknown roles and mismatched me are rejected; forced-password session avoids me', async () => {
  for (const session of [authenticated('future'), authenticated()]) {
    const ctx = new SessionContext(); const api = { async request(path) { return path === '/auth/session' ? session : { ...user(), id: 'other' }; } };
    const auth = new AuthController(api, ctx), state = observe(auth); await auth.refresh(); assert.equal(state().phase, 'error'); assert.equal(ctx.getCsrf(), null);
  }
  const ctx = new SessionContext(); let calls = 0;
  const auth = new AuthController({ async request() { calls++; return authenticated('user', true); } }, ctx), state = observe(auth);
  await auth.refresh(); assert.equal(state().user.must_change_password, true); assert.equal(calls, 1);
});

test('password validation counts Unicode code points and confirmation', async () => {
  const { validatePassword } = await import('../src/auth/controller.ts');
  const nonBmp = '😀';
  assert.ok(validatePassword('old', nonBmp.repeat(11), nonBmp.repeat(11)));
  assert.equal(validatePassword('old', nonBmp.repeat(12), nonBmp.repeat(12)), undefined);
  assert.equal(validatePassword('old', nonBmp.repeat(256), nonBmp.repeat(256)), undefined);
  assert.ok(validatePassword('old', nonBmp.repeat(257), nonBmp.repeat(257)));
  assert.ok(validatePassword('old', 'test00000000', 'different'));
  assert.ok(validatePassword('', 'test00000000', 'test00000000'));
});

test('password change validates response and refreshes rotated session', async () => {
  const ctx = new SessionContext(); let forced = true; let calls = [];
  const api = { async request(path, options) { calls.push(path);
    if (path === '/auth/session') return authenticated('user', forced);
    if (path === '/auth/password') { assert.equal(options.method, 'POST'); assert.equal(ctx.getCsrf(), 'auth'); assert.deepEqual(JSON.parse(options.body), { current_password: 'old', new_password: 'test00000000' }); forced = false; return authenticated(); }
    if (path === '/me') return user();
  } };
  const auth = new AuthController(api, ctx), state = observe(auth); await auth.refresh();
  assert.equal(state().user.must_change_password, true);
  await auth.changePassword('old', 'test00000000');
  assert.equal(state().user.must_change_password, false); assert.equal(state().message, '密码已修改。');
  assert.deepEqual(calls, ['/auth/session', '/auth/password', '/auth/session', '/me']);
});

test('logout waits for password change and revokes the rotated session', async () => {
  const ctx = new SessionContext(), gate = deferred(); let server = authenticated('user', true); const calls = [];
  const api = { async request(path) { calls.push(path);
    if (path === '/auth/session') return server;
    if (path === '/auth/password') { await gate.promise; server = { ...authenticated(), csrf_token: 'rotated' }; return server; }
    if (path === '/auth/logout') { assert.equal(ctx.getCsrf(), 'rotated'); server = anonymous(); return; }
    if (path === '/me') return user();
  } };
  const auth = new AuthController(api, ctx), state = observe(auth); await auth.refresh();
  const change = auth.changePassword('old', 'test00000000'); await Promise.resolve();
  const logout = auth.logout(); gate.resolve(); await Promise.all([change, logout]);
  assert.equal(state().phase, 'anonymous');
  assert.deepEqual(calls, ['/auth/session', '/auth/password', '/auth/session', '/auth/logout', '/auth/session']);
});

test('password failures are safe and never automatically retry', async () => {
  for (const failure of [{ status: 422 }, { status: 401 }, { code: 'CSRF_INVALID', status: 403 }, new Error('private')]) {
    const ctx = new SessionContext(); let writes = 0;
    const api = { async request(path) { if (path === '/auth/session') return authenticated('user', true); if (path === '/auth/password') { writes++; throw failure; } } };
    const auth = new AuthController(api, ctx), state = observe(auth); await auth.refresh(); await auth.changePassword('old', 'test00000000');
    assert.equal(writes, 1); assert.ok(!state().message.includes('private'));
    assert.equal(state().phase, failure.status === 422 ? 'authenticated' : 'error');
  }
});

test('logout never adopts a different verified session for its revocation', async () => {
  const ctx = new SessionContext();
  let active = authenticated(), revocations = 0;
  const api = { async request(path) {
    if (path === '/auth/session') return active;
    if (path === '/me') return active.user;
    if (path === '/auth/logout') revocations++;
  } };
  const auth = new AuthController(api, ctx), state = observe(auth);
  await auth.refresh();
  const before = auth.guard('a');
  active = { user: { ...user(), id: 'b' }, csrf_token: 'session-b' };
  await auth.logout();
  assert.equal(revocations, 0);
  assert.equal(state().user.id, 'b');
  assert.equal(before(), false);
});

test('shared version fences guards before notification and focus rechecks preserve the current actor', async () => {
  const ctx = new SessionContext();
  let version = null, active = authenticated(), pending, checks = 0;
  const browser = Object.assign(new EventTarget(), {
    document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    localStorage: { getItem: () => version },
  });
  const api = { async request(path) {
    if (path === '/auth/session') { checks++; return pending ? pending.promise : active; }
    if (path === '/me') return active.user;
  } };
  const auth = new AuthController(api, ctx), state = observe(auth);
  const stop = auth.watchBrowser(browser);
  try {
    await auth.refresh();
    const before = auth.guard('a');
    browser.dispatchEvent(new Event('focus'));
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(checks, 2); assert.ok(before());
    version = 'new-version';
    assert.equal(before(), false);
    pending = deferred();
    browser.dispatchEvent(Object.assign(new Event('storage'), { key: 'taleshelf.session.version' }));
    assert.deepEqual(state(), { phase: 'loading', user: undefined }); assert.equal(ctx.getCsrf(), null);
    active = { user: { ...user(), id: 'b' }, csrf_token: 'session-b' };
    pending.resolve(active);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(state().user.id, 'b'); assert.equal(before(), false); assert.ok(auth.guard('b')());
    pending = null; active = anonymous();
    browser.dispatchEvent(new Event('focus'));
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(state().phase, 'anonymous');
  } finally { stop(); }
});


test('anonymous observation is read-only and only submitted login initializes a cookie', async () => {
  const ctx = new SessionContext(), calls = [];
  const api = { async request(path, options) {
    calls.push([path, options?.query?.initialize]);
    if (path === '/auth/session') return options?.query?.initialize === 'false' ? undefined : anonymous();
    if (path === '/auth/login') { assert.equal(ctx.getCsrf(), 'anon'); return authenticated(); }
    if (path === '/me') return user();
  } };
  const auth = new AuthController(api, ctx), state = observe(auth);
  await auth.refresh(); await auth.recheck();
  assert.equal(state().phase, 'anonymous'); assert.equal(ctx.getCsrf(), null);
  await auth.login('fixture', 'fixture', false);
  assert.equal(state().phase, 'authenticated');
  assert.deepEqual(calls, [['/auth/session', 'false'], ['/auth/session', 'false'], ['/auth/session', undefined], ['/auth/login', undefined], ['/me', undefined]]);
});


test('Cookie writes run once with missing or denied Web Locks and without IndexedDB', async () => {
  const { withCookieLock } = await import('../src/auth/cookie-lock.ts');
  const unavailable = { request: async () => { throw new Error('not available'); } };
  const available = { request: async (_name, action) => action() };
  for (const locks of [undefined, unavailable, available]) {
    const browser = { navigator: { locks }, get indexedDB() { assert.fail('unexpected IndexedDB access'); } };
    let writes = 0;
    await withCookieLock(browser, async () => { writes++; });
    await assert.rejects(withCookieLock(browser, async () => { writes++; throw new Error('synthetic failure'); }), /synthetic failure/);
    assert.equal(writes, 2);
  }
});
