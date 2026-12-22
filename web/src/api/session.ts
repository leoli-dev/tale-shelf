/** 仅存于内存的会话上下文。每次切换账号都会使缓存租约失效。 */
export class SessionContext {
  private account: string | null = null;
  private csrf: string | null = null;
  private generation = 0;
  private cache = new Map<string, unknown>();

  setAccount(account: string | null): void {
    if (account !== this.account) {
      this.account = account;
      this.clear();
    }
  }
  logout(): void {
    this.account = null;
    this.clear();
  }
  private clear(): void {
    this.generation++;
    this.csrf = null;
    this.cache.clear();
  }
  setCsrf(token: string | null): void {
    if (this.csrf !== null && token !== this.csrf) this.clear();
    this.csrf = token;
  }
  getCsrf(): string | null { return this.csrf; }

  /** 租约绑定账号，退出或切换账号后拒绝读写。 */
  cacheFor(account: string) {
    const generation = this.generation;
    const current = () => this.account === account && this.generation === generation;
    return {
      current,
      get: <T>(key: string): T | undefined => current() ? this.cache.get(key) as T | undefined : undefined,
      set: (key: string, value: unknown): boolean => {
        if (!current()) return false;
        this.cache.set(key, value);
        return true;
      },
    };
  }
}
