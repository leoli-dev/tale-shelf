import {Notifications as NotificationMenu} from "./features/Notifications";
import "./ui/Panels.css";
import { useSiteStyle } from './theme/siteAppearance';
import {GenerationAdminContext} from "./features/tts/PresetPicker";
import {PreferencesProvider} from "./features/reading/PreferencesProvider";
import { createRoot } from "react-dom/client";
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { createApiClient } from "./api/client";
import { SessionContext } from "./api/session";
import { AuthController } from "./auth/controller";
import { Button } from "./ui/Button";
import {AppSidebar,AppBrand,AppMobileMenu} from "./ui/AppSidebar";
import {Breadcrumbs} from "./ui/Breadcrumbs";
import {buildTrail,type TrailItem} from "./features/navigation/trail";
import {TrailProvider} from "./features/navigation/TrailProvider";
import { PasswordForm } from "./pages/settings/Password";
import { installNavigation } from './features/navigation/navigation';
import { NotFound } from './ui/NotFound';
import type {Book} from "./features/library/data";
import { matchRoute } from "./routes";
import { uploadRunner } from './features/import/upload-runner';
import { ImportStatus } from './features/import/ImportStatus';
import "./theme/Theme";
import "./style.css";
import "./shell.css";
import "./account.css";
import "./mobile.css";
import {QueueProvider,useQueueActiveCount} from './features/queue/QueueProvider';
import {PlayerProvider} from './features/player/PlayerProvider';
const session = new SessionContext();
const auth = new AuthController(createApiClient(session), session);
function AccountPage({title,children,announce=false}:{title:string;children:ReactNode;announce?:boolean}) {
 useEffect(()=>{document.title=`${title} | 听书架`;},[title]);
 return <><a className="skip" href="#main">跳到主内容</a><main className="account-page" id="main" tabIndex={-1}><div className="account-art" aria-hidden="true"/><div className="account-content"><AppBrand link={false}/><h1 aria-live={announce?"polite":undefined}>{title}</h1>{children}</div></main></>;
}

function focusMessage(node: HTMLElement | null) {
  node?.focus();
}


const Notifications = memo(NotificationMenu);
const currentLocation = () => ({path: window.location.pathname + window.location.search});

function Shell({api, permissionNotice, admin, actor, displayName, logout, message}: {
  api: ReturnType<typeof createApiClient>;
  permissionNotice: ReactNode;
  admin: boolean;
  actor: string;
  displayName: string;
  logout: () => void;
  message?: string;
}) {
  const orbit = useSiteStyle() === 'orbit-glass';
  const queueCount = useQueueActiveCount();
  const [registered, setRegistered] = useState<{path: string; items: TrailItem[]} | null>(null);
  const [visit, setVisit] = useState(currentLocation);
  const [missingVisit, setMissing] = useState<typeof visit | null>(null);
  const [headerActions, setHeaderActions] = useState<HTMLDivElement | null>(null);
  const [readerSidebar, setReaderSidebar] = useState<HTMLDivElement | null>(null);
  const [menuSlot, setMenuSlot] = useState<HTMLDivElement | null>(null);
  const header = useRef<HTMLElement>(null);
  const shell = useRef<HTMLDivElement>(null);
  const {path} = visit;
  const pathname = path.split('?')[0];
  const route = useMemo(() => matchRoute(pathname), [pathname]);
  const missing = missingVisit === visit;
  const denied = route?.admin && !admin;
  const reader = route?.key === 'section' && !missing;

  useLayoutEffect(() => {
    const node = header.current;
    if (!node) return;
    const measure = () => shell.current?.style.setProperty(
      '--shell-header-height', Math.ceil(node.getBoundingClientRect().height) + 'px',
    );
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [denied]);
  useEffect(() => installNavigation(window, () => setVisit(currentLocation())), []);

  const items = useMemo(() => missing
    ? [{label: '书库', href: '/library'}, {label: '找不到这个页面'}]
    : registered?.path === path ? registered.items : buildTrail(path), [missing, registered, path]);
  const title = denied ? '没有权限' : items.at(-1)?.label ?? '找不到这个页面';
  useEffect(() => { document.title = `${title} | 听书架`; }, [title]);

  // Keep only this book's directory for the next view. It never authorizes a write.
  const bookId = !missing && (route?.key === 'book' || reader) ? route.params.bookId : undefined;
  const bookPreview = useMemo(() => ({current: null as Book | null}), [api, bookId]);
  // A visit can change even at the same URL (bookmark and read-along jumps).
  // Header measurements, queue badges and trail registrations aren't visits.
  const content = useMemo(() => {
    if (!route || missing) return <NotFound />;
    const Page = route.component;
    return <Page key={reader ? bookId : pathname} params={route.params} api={api}
      auth={auth} message={message} actor={actor} headerActions={headerActions}
      readerSidebar={readerSidebar} bookPreview={bookPreview} onNotFound={() => setMissing(visit)} />;
  }, [visit, route, missing, reader, bookId, pathname, api, message, actor, headerActions, readerSidebar, bookPreview]);

  if (denied) return <AccountPage title="没有权限"><section className="account-card"><p>此账号无法访问管理区。</p><div className="account-actions"><a className="ts-button ts-primary" href="/library">返回我的书库</a><Button onClick={logout}>退出登录</Button></div></section></AccountPage>;
  const sidebar = {routeKey: missing ? undefined : route?.key, admin, displayName, queueCount, logout};
  const heading = route && !missing && ['library','users','providers','provider','backups','queue','reviews','import-new','import-review'].includes(route.key);
  const classes = [
    'p0-app', reader && 'reader-shell', route?.key === 'book' && !missing && 'book-shell',
    ['library','book','section','trash'].includes(route?.key ?? '') && 'core04-shell',
  ].filter(Boolean).join(' ');

  return (
    <TrailProvider path={path} register={setRegistered} items={items}>
      <div ref={shell} data-page={missing ? 'missing' : route?.key} className={classes}>
        <a className="skip" href="#main">跳到主内容</a>
        <AppSidebar {...sidebar} directoryRef={setReaderSidebar} />
        <div className="p0-column">
          <header className="p0-header" ref={header}>
            <Breadcrumbs items={items} bookReturn={reader ? `/books/${bookId}` : undefined} />
            <div className="header-menu-slot" ref={setMenuSlot} />
            <div className={`admin-header-actions${reader ? ' section-header' : ''}`} ref={setHeaderActions} />
            <Notifications api={api} />
          </header>
          {permissionNotice}
          {reader ? content : (
            <main className={`p0-main ${route?.admin ? 'admin' : 'library'}`} id="main" tabIndex={-1}>
              {heading && <h1 className="sr">{title}</h1>}
              {content}
            </main>
          )}
        </div>
        <AppMobileMenu {...sidebar} header={reader ? menuSlot : undefined} orbit={orbit} />
      </div>
    </TrailProvider>
  );
}
function App() {
  const loginPassword = useRef<HTMLInputElement>(null);
  const [state, setState] = useState<Parameters<Parameters<typeof auth.subscribe>[0]>[0]>({ phase: 'loading' });
  useEffect(() => { if (state.phase === 'anonymous' && state.message) loginPassword.current?.focus(); }, [state]);
  const permissionScope = useMemo(() => Symbol(), [state]);
  const [denied, setDenied] = useState<symbol | null>(null);
  const api = useMemo(() => {
    if (state.phase !== 'authenticated' || !state.user) return null;
    return createApiClient(session, window.location.origin, fetch, {
      current: auth.guard(state.user.id), expire: () => { void auth.expire(); },
      recheck: () => auth.recheck(), denied: () => setDenied(permissionScope),
    });
  }, [state, permissionScope]);
  useEffect(() => {
    const unsubscribe = auth.subscribe(setState);
    const stopWatching = auth.watchBrowser(window);
    void auth.refresh();
    return () => { stopWatching(); unsubscribe(); };
  }, []);
  useLayoutEffect(()=>{if(api&&state.user)uploadRunner.configure(api,state.user.id);else uploadRunner.reset();},[api]);
  useLayoutEffect(()=>()=>uploadRunner.reset(),[]);
  function login(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const username = String(data.get('username') ?? '');
    const password = String(data.get('password') ?? '');
    const remember = data.has('remember');
    const passwordInput = form.elements.namedItem('password');
    if (passwordInput instanceof HTMLInputElement) passwordInput.value = '';
    void auth.login(username, password, remember);
  }
  if (state.phase === 'loading') return <AccountPage title="正在验证会话…" announce>
    {state.user && <Button onClick={() => void auth.logout()}>退出登录</Button>}
  </AccountPage>;
  if (state.phase === 'error') return <AccountPage title="无法登录">
    <section className="account-card">
      <p role="alert" tabIndex={-1} ref={focusMessage}>{state.message}</p>
      <Button variant="primary" onClick={() => void auth.refresh()}>重新登录</Button>
    </section>
  </AccountPage>;
  if (state.phase === 'anonymous') return <AccountPage title="欢迎回到听书架">
    <section className="account-card">
      <p>登录后继续阅读和收听你的藏书。</p>
      {state.message && <p id="login-error" role="alert">{state.message}</p>}
      <form onSubmit={login}>
        <fieldset disabled={state.signingIn}>
        <label>用户名<input placeholder="输入用户名" name="username" autoComplete="username" required /></label>
        <label>密码<input ref={loginPassword} placeholder="输入密码" name="password" type="password" autoComplete="current-password" aria-describedby={state.message ? 'login-error' : undefined} required /></label>
        <label className="account-remember"><input name="remember" type="checkbox" />保持登录</label>
        <Button variant="primary" type="submit">{state.signingIn ? '正在登录…' : '登录'}</Button>
        </fieldset>
      </form>
    </section>
  </AccountPage>;
  if (!state.user || !api) return null;
  if (state.user.must_change_password) return <AccountPage title="需要修改密码">
    <p>请先修改密码后再使用听书架。</p>
    <PasswordForm auth={auth} message={state.message} />
    <Button onClick={() => void auth.logout()}>退出登录</Button>
  </AccountPage>;
  const permissionNotice = <><ImportStatus api={api}/>{denied === permissionScope && <div role="alert" className="account-denial">
    没有权限执行此操作。
    <Button onClick={() => {
      setDenied(null);
      document.getElementById('main')?.focus();
    }}>关闭提示</Button>
  </div>}</>;
  return <PreferencesProvider key={state.user.id} api={api} actor={state.user.id}><QueueProvider api={api}><PlayerProvider api={api}><GenerationAdminContext.Provider value={state.user.role === "admin"}><Shell key={state.user.id} api={api} permissionNotice={permissionNotice} admin={state.user.role === "admin"} actor={state.user.id} displayName={state.user.display_name} logout={() => void auth.logout()} message={state.message} /></GenerationAdminContext.Provider></PlayerProvider></QueueProvider></PreferencesProvider>;
}

createRoot(document.getElementById("root")!).render(<App />);
