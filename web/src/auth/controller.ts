import { withCookieLock } from './cookie-lock.ts';
import type { components } from '../api/schema';
import type { SessionContext } from '../api/session';
import type { createApiClient } from '../api/client';

type User = Pick<components['schemas']['User'], 'id' | 'display_name' | 'role' | 'active' | 'must_change_password'>;
type State = { phase: 'loading' | 'anonymous' | 'authenticated' | 'error'; user?: User; message?: string; signingIn?: boolean };
type Api = ReturnType<typeof createApiClient>;
function object(value: unknown): value is Record<string, unknown> { return typeof value === 'object' && value !== null && !Array.isArray(value); }
function user(value: unknown): User | null {
  if (!object(value) || typeof value.id !== 'string' || !value.id || typeof value.display_name !== 'string' ||
    (value.role !== 'admin' && value.role !== 'user') || typeof value.active !== 'boolean' || !value.active ||
    typeof value.must_change_password !== 'boolean') return null;
  return { id: value.id, display_name: value.display_name, role: value.role, active: value.active, must_change_password: value.must_change_password };
}
function parseSession(value: unknown): { user: User | null; csrf: string } {
  if (!object(value) || typeof value.csrf_token !== 'string' || !value.csrf_token || !('user' in value)) throw new Error('Invalid session');
  const parsed = value.user === null ? null : user(value.user);
  if (value.user !== null && !parsed) throw new Error('Invalid user');
  return { user: parsed, csrf: value.csrf_token };
}
export function validatePassword(current: string, next: string, confirmation: string): string | undefined {
  if (!current || Array.from(current).length > 256) return '请输入当前密码（最多 256 个字符）。';
  const length = Array.from(next).length;
  if (length < 12 || length > 256) return '新密码须为 12–256 个字符。';
  if (next !== confirmation) return '两次输入的新密码不一致。';
  return undefined;
}

export class AuthController {
  private state: State = { phase: 'loading' };
  private generation = 0;
  private queue: Promise<void> = Promise.resolve();
  private loggingOut = false;
  private logoutTarget: { id: string; csrf: string } | null = null;
  private discover = () => this.api.request('/auth/session', { query: { initialize: 'false' } });
  private withCookieLock = (run: () => Promise<void>) => run();
  private checking?: Promise<void>;
  private notifyRotation = () => {};
  private versionCurrent = () => true;
  private listeners = new Set<(state: State) => void>();
  private api: Api;
  private session: SessionContext;
  private onAuthenticated: (actor: string) => void;
  constructor(api: Api, session: SessionContext, onAuthenticated: (actor: string) => void = () => {}) {
    this.api = api; this.session = session; this.onAuthenticated = onAuthenticated;
  }
  subscribe(fn: (state: State) => void) { this.listeners.add(fn); fn(this.state); return () => { this.listeners.delete(fn); }; }
  guard(account: string): () => boolean {
    const generation = this.generation;
    const lease = this.session.cacheFor(account);
    return () => this.versionCurrent() && lease.current() && this.generation === generation && this.state.phase === 'authenticated' && this.state.user?.id === account;
  }
  /** 存储版本不含身份信息或凭据。每次收到信号都重新核对 Cookie。 */
  watchBrowser(browser: Window) {
    const key = 'taleshelf.session.version';
    this.withCookieLock = run => withCookieLock(browser, run);
    const readVersion = () => {
      try { return browser.localStorage.getItem(key); } catch { return null; }
    };
    let seen = readVersion();
    this.versionCurrent = () => seen === readVersion();
    let fallback: BroadcastChannel | undefined;
    try { fallback = new BroadcastChannel(key); } catch { /* Some browser contexts disable channels. */ }
    this.notifyRotation = () => {
      try {
        const next = browser.crypto.randomUUID();
        browser.localStorage.setItem(key, next);
        seen = next;
      } catch { fallback?.postMessage('changed'); }
    };
    const changed = () => {
      seen = readVersion();
      void this.expire();
    };
    fallback?.addEventListener('message', changed);
    const storage = (event: StorageEvent) => {
      if ((event.key === key || event.key === null) && !this.versionCurrent()) changed();
    };
    const resume = () => {
      if (browser.document.visibilityState !== 'visible') return;
      if (!this.versionCurrent()) changed();
      else void this.recheck();
    };
    const restored = (event: PageTransitionEvent) => { if (event.persisted) void resume(); };
    browser.addEventListener('storage', storage);
    browser.addEventListener('focus', resume);
    browser.addEventListener('pageshow', restored);
    browser.document.addEventListener('visibilitychange', resume);
    return () => {
      fallback?.close();
      this.withCookieLock = run => run();
      browser.removeEventListener('storage', storage);
      browser.removeEventListener('focus', resume);
      browser.removeEventListener('pageshow', restored);
      browser.document.removeEventListener('visibilitychange', resume);
      this.notifyRotation = () => {};
      this.versionCurrent = () => true;
    };
  }
  recheck(): Promise<void> {
    if (this.state.phase !== 'authenticated' && this.state.phase !== 'anonymous') return Promise.resolve();
    if (this.checking) return this.checking;
    const generation = this.generation;
    const observed = this.state;
    this.checking = this.discover().then(async value => {
      if (generation !== this.generation || this.state !== observed || !this.versionCurrent()) return;
      const latest = value === undefined ? { user: null, csrf: null } : parseSession(value);
      // A passive anonymous probe may see the cookie from a rejected login, or
      // a token read before the pending sign-in initialized/rotated it. Neither
      // changes the actor or authorizes replacing the form or canceling sign-in.
      if (observed.phase === 'anonymous' && !latest.user) {
        if (!observed.signingIn) this.session.setCsrf(latest.csrf);
        return;
      }
      const current = this.state.user;
      if (latest.csrf === this.session.getCsrf() && latest.user?.id === current?.id &&
          latest.user?.role === current?.role && latest.user?.must_change_password === current?.must_change_password &&
          latest.user?.display_name === current?.display_name) return;
      this.session.logout();
      // A cookie-writing action may already be in flight. Once it settles,
      // discover again rather than accepting this probe's older cookie view.
      await this.schedule(async next => this.accept(await this.discover(), next), undefined, false);
    }).catch(() => { /* An inconclusive probe leaves the current request binding in force. */ })
      .finally(() => { this.checking = undefined; });
    return this.checking;
  }
  private publish(state: State) { this.state = state; this.listeners.forEach(fn => fn(state)); }
  private schedule(action: (generation: number) => Promise<void>, onError?: (error: unknown) => boolean, keepUser = true, rotatesCookie = false, signingIn = false) {
    const generation = ++this.generation;
    this.publish(signingIn ? { phase: 'anonymous', signingIn: true } : { phase: 'loading', user: keepUser ? this.state.user : undefined });
    const run = async () => {
      if (generation !== this.generation) return;
      try {
        if (rotatesCookie) await this.withCookieLock(async () => { if (generation === this.generation) await action(generation); });
        else await action(generation);
      }
      catch (error) {
        if (generation === this.generation) {
          if (onError?.(error)) return;
          this.session.logout();
          this.publish({ phase: 'error', message: object(error) && error.status === 401 ? '登录已过期，请重新登录。' : '无法验证当前会话，请重新登录。' });
        }
      }
    };
    this.queue = this.queue.then(run, run);
    return this.queue;
  }
  private async accept(value: unknown, generation: number) {
    if (generation !== this.generation) return;
    if (value === undefined) {
      this.session.logout();
      this.publish({ phase: 'anonymous' });
      return;
    }
    const parsed = parseSession(value);
    let current = parsed.user;
    this.session.setAccount(current?.id ?? null);
    this.session.setCsrf(parsed.csrf);
    if (current && !current.must_change_password) {
      const me = user(await this.api.request('/me'));
      if (generation !== this.generation) return;
      if (!me || me.id !== current.id) throw new Error('Invalid account');
      current = me;
    }
    if (generation !== this.generation) return;
    if (!this.versionCurrent()) return;
    if (current) this.onAuthenticated(current.id);
    this.publish(current ? { phase: 'authenticated', user: current } : { phase: 'anonymous' });
  }
  private readSession(keepUser: boolean) {
    return this.schedule(async generation => { await this.accept(await this.discover(), generation); }, undefined, keepUser);
  }
  refresh() { return this.loggingOut ? this.queue : this.readSession(true); }
  login(username: string, password: string, remember: boolean) {
    if (this.state.phase !== 'anonymous' || this.state.signingIn) return Promise.resolve();
    return this.schedule(async generation => {
      // Only an explicit sign-in may initialize the anonymous cookie.
      const context = await this.api.request('/auth/session');
      if (generation !== this.generation) return;
      const latest = parseSession(context);
      if (latest.user) { await this.accept(context, generation); return; }
      this.session.setCsrf(latest.csrf);
      const value = await this.api.request('/auth/login', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ username, password, remember }) });
      this.rotated(parseSession(value));
      if (generation !== this.generation) return;
      await this.accept(value, generation);
    }, error => {
      this.session.logout();
      const status = object(error) ? error.status : undefined;
      this.publish({ phase: 'anonymous', message: status === 401 ? '用户名或密码有误，请检查后重试。' : status === 429 ? '尝试过于频繁，请稍后重试。' : '暂时无法完成登录，请重试。' });
      return true;
    }, false, true, true);
  }
  private rotated(result: ReturnType<typeof parseSession>) {
    this.notifyRotation();
    if (this.loggingOut && result.user) this.logoutTarget = { id: result.user.id, csrf: result.csrf };
  }
  changePassword(currentPassword: string, newPassword: string) {
    const prior = this.state;
    if (prior.phase !== 'authenticated' || !prior.user) return Promise.resolve();
    const invalid = validatePassword(currentPassword, newPassword, newPassword);
    if (invalid) { this.publish({ ...prior, message: invalid }); return Promise.resolve(); }
    const account = prior.user.id;
    return this.schedule(async generation => {
      const body: {current_password:string;new_password:string} = { current_password: currentPassword, new_password: newPassword };
      const result = parseSession(await this.api.request('/auth/password', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }));
      if (!result.user || result.user.id !== account) throw new Error('Invalid changed session');
      this.rotated(result);
      if (generation !== this.generation) return;
      const fresh = await this.discover();
      if (generation !== this.generation) return;
      const parsed = parseSession(fresh);
      if (!parsed.user || parsed.user.id !== account) throw new Error('Invalid refreshed session');
      await this.accept(fresh, generation);
      if (generation === this.generation && this.state.phase === 'authenticated') this.publish({ ...this.state, message: '密码已修改。' });
    }, error => {
      if (object(error) && (error.status === 400 || error.status === 422)) {
        this.publish({ ...prior, message: '密码未修改，请检查当前密码和新密码后重试。' });
      } else {
        this.session.logout();
        this.publish({ phase: 'error', message: object(error) && error.status === 401 ? '当前密码错误或登录已过期，请重新登录。' : '无法确认密码是否修改，请重新验证会话后再操作。' });
      }
      return true;
    }, true, true);
  }
  logout() {
    if (this.loggingOut) return this.queue;
    this.loggingOut = true;
    const csrf = this.session.getCsrf();
    this.logoutTarget = this.state.user && csrf ? { id: this.state.user.id, csrf } : null;
    this.session.logout();
    const pending = this.schedule(async generation => {
      // A prior login may have rotated the cookie before its stale result was ignored.
      const value = await this.discover();
      if (generation !== this.generation) return;
      if (value === undefined) { await this.accept(value, generation); return; }
      const latest = parseSession(value);
      if (!latest.user || this.logoutTarget?.id !== latest.user.id || this.logoutTarget.csrf !== latest.csrf) {
        await this.accept(value, generation);
        return;
      }
      this.session.setCsrf(latest.csrf);
      await this.api.request('/auth/logout', { method: 'POST' });
      this.session.logout();
      this.notifyRotation();
      if (generation === this.generation) await this.accept(await this.discover(), generation);
    }, undefined, false, true);
    return pending.finally(() => { this.loggingOut = false; this.logoutTarget = null; });
  }
  expire() { this.session.logout(); return this.readSession(false); }
  invalidate(message: string) { ++this.generation; this.session.logout(); this.publish({ phase: 'error', message }); }
}
