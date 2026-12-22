import { useSiteStyle } from '../theme/siteAppearance';
import { Button } from './Button';
import { Sheet } from './Sheet';
import { memo, useRef, useCallback, useState, useEffect, type ComponentProps, type Ref } from 'react';
import { createPortal } from 'react-dom';
import { Icon, OrbitMark } from './Icon';
import './AppSidebar.css';
export const AppBrand = memo(function AppBrand({ link = true }: {link?:boolean}) {
  const content = useSiteStyle() === 'orbit-glass' ? (
    <><OrbitMark /><span className="brand-type">听书架</span></>
  ) : (
    <>
      <img src="/brand/mark.svg" alt="" />
      <span className="brand-type">
        听书架<small>TaleShelf</small>
      </span>
    </>
  );
  return link ? (
    <a className="brand" href="/library" aria-label="听书架首页">
      {content}
    </a>
  ) : (
    <span className="brand">{content}</span>
  );
});
type NavLink = { href: string; label: string; icon: ComponentProps<typeof Icon>['name']; active: boolean };
type Props = {
  routeKey?: string;
  admin: boolean;
  displayName: string;
  queueCount: number;
  logout: () => void;
};
function navigationSection(key = '') {
  if (['library', 'book', 'section', 'import-new', 'import-review', 'add-section'].includes(key)) return 'library';
  return key === 'provider' ? 'providers' : key;
}

function navigationLinks({routeKey, admin}: Pick<Props, 'routeKey' | 'admin'>) {
  const links: NavLink[] = [
    { href: '/library', label: '书库', icon: 'library', active: routeKey === 'library' },
    { href: '/bookmarks', label: '书签', icon: 'bookmark', active: routeKey === 'bookmarks' },
    { href: '/voices', label: '参考声音', icon: 'speaker', active: routeKey === 'voices' },
    { href: '/queue', label: '生成队列', icon: 'jobs', active: routeKey === 'queue' },
    { href: '/reviews', label: '待复核', icon: 'headphones', active: routeKey === 'reviews' },
    { href: '/trash', label: '回收站', icon: 'trash', active: routeKey === 'trash' },
    ...(admin
      ? ([
          { href: '/admin/users', label: '用户', icon: 'user', active: routeKey === 'users' },
          {
            href: '/admin/providers',
            label: '语音与 AI',
            icon: 'wave',
            active: routeKey === 'providers',
          },
          { href: '/admin/resources', label: '资源管理', icon: 'library', active: routeKey === 'resources' },
          { href: '/admin/backups', label: '备份', icon: 'server', active: routeKey === 'backups' },
        ] as NavLink[])
      : []),
  ];
  return links;
}
type AccountProps = Pick<Props, 'routeKey' | 'displayName' | 'logout'>;
export const AppSidebarAccount = memo(function AppSidebarAccount({ routeKey, displayName, logout }: AccountProps) {
  return (
    <div className="p0-account">
      <span className="p0-avatar">{displayName.slice(0, 1)}</span>
      <span className="app-account-name" title={displayName}>
        {displayName}
      </span>
      <a
        className="ts-button ts-icon"
        href="/settings"
        aria-label="设置"
        aria-pressed={routeKey === 'settings'}
      >
        <Icon name="settings" />
      </a>
      <Button variant="icon" aria-label="退出登录" onClick={logout}>
        <Icon name="exit" />
      </Button>
    </div>
  );
});

// Moving from the library into a book or its reader leaves the active link unchanged.
const SidebarLinks = memo(function SidebarLinks({routeKey, admin, queueCount}: Pick<Props, 'routeKey' | 'admin' | 'queueCount'>) {
  return navigationLinks({routeKey, admin}).map((link, index) => (
    <div className="app-sidebar-link" key={link.href}>
      {index === 0 && <h2>个人空间</h2>}
      {admin && link.href === '/admin/users' && <h2>管理</h2>}
      <a href={link.href} aria-current={link.active ? 'page' : undefined}>
        <Icon name={link.icon} />
        {link.label}
        {link.href === '/queue' && queueCount > 0 && <span className="count">{queueCount}</span>}
      </a>
    </div>
  ));
});

type SidebarProps = Props & { directoryRef?: Ref<HTMLDivElement> };
export const AppSidebar = memo(function AppSidebar(props: SidebarProps) {
  const { routeKey, displayName, queueCount, logout, directoryRef } = props;
  const reader = routeKey === 'section';
  const [showNavigation, setShowNavigation] = useState(false);
  const showDirectory = reader && !showNavigation;
  const toggleLabel = showDirectory ? '显示主导航' : '显示本书目录';

  useEffect(() => {
    if (!reader) setShowNavigation(false);
  }, [reader]);

  return (
    <aside className={`p0-sidebar app-sidebar${reader ? ' section-sidebar' : ''}`} aria-label={reader ? '本书目录与账号' : undefined}>
      <div className="sidebar-heading">
        <AppBrand />
        {reader && (
          <Button variant="icon" title={toggleLabel} aria-label={toggleLabel}
            aria-controls="site-navigation" aria-expanded={showNavigation}
            onClick={() => setShowNavigation(value => !value)}>
            <Icon name={showDirectory ? 'grid' : 'list'} />
          </Button>
        )}
      </div>
      <nav id="site-navigation" className="p0-nav" aria-label="主导航" hidden={showDirectory}>
        <SidebarLinks routeKey={navigationSection(routeKey)} admin={props.admin} queueCount={queueCount} />
      </nav>
      <div className="reader-directory" ref={directoryRef} hidden={!showDirectory} />
      <AppSidebarAccount routeKey={routeKey === 'settings' ? 'settings' : undefined}
        displayName={displayName} logout={logout} />
    </aside>
  );
});
type MobileProps = Props & { orbit?: boolean; header?: HTMLElement | null };

export const AppMobileMenu = memo(function AppMobileMenu(props: MobileProps) {
  return <MobileTabs {...props} orbit={props.orbit ?? true} />;
});

export function MobileTabs(props: MobileProps) {
  const detail = props.header !== undefined;
  // Keep the current sheet's commands mounted when shortcuts move to the bar.
  const [retained, setRetained] = useState<string[]>();
  const open = !!retained;
  const trigger = useRef<HTMLButtonElement | null>(null);
  const commands = useRef<HTMLElement>(null);
  const trackShortcut = useCallback((node: HTMLElement | null) => {
    if (!node) return;
    if (node instanceof HTMLButtonElement) trigger.current = node;
    return () => {
      if (node === trigger.current) trigger.current = null;
      if (document.activeElement !== node) return;
      // The header portal and root style are both committed by this point.
      queueMicrotask(() => {
        if (document.activeElement === document.body) trigger.current?.focus({preventScroll:true});
      });
    };
  }, []);
  const links = navigationLinks({routeKey: navigationSection(props.routeKey), admin: props.admin});
  const orbit = props.orbit;
  const tabs = detail ? [] : orbit ? [links[0], links[1], links[3]] : links.slice(0, 4);
  const extra = links.filter(link => !tabs.includes(link));
  if (open && extra.some(link => !retained.includes(link.href))) {
    setRetained([...retained, ...extra.filter(link => !retained.includes(link.href)).map(link => link.href)]);
  }
  useEffect(() => {
    // The same command may move below the fold when the menu gains rows.
    const target = document.activeElement;
    if (!open || !target || !commands.current?.contains(target)) return;
    const frame = requestAnimationFrame(() => {
      if (document.activeElement === target) target.scrollIntoView({block:'nearest'});
    });
    return () => cancelAnimationFrame(frame);
  }, [open, orbit, detail]);
  useEffect(() => {
    if (!open) return;
    const close = () => setRetained(undefined);
    window.addEventListener('taleshelf:navigation-commit', close);
    return () => window.removeEventListener('taleshelf:navigation-commit', close);
  }, [open]);
  useEffect(() => {
    const desktop = window.matchMedia('(min-width:768px)');
    const close = () => {
      if (desktop.matches) setRetained(undefined);
    };
    desktop.addEventListener('change', close);
    return () => desktop.removeEventListener('change', close);
  }, []);
  const button = (
    <button
      type="button"
      ref={trackShortcut}
      onClick={() => setRetained(extra.map(link => link.href))}
      aria-label={orbit || detail ? "打开菜单" : undefined}
      {...(orbit ? { 'aria-expanded': open, 'aria-haspopup': 'dialog' as const } : { 'aria-haspopup': 'dialog' as const, 'aria-expanded': open })}
      className={detail ? "p0-mobile-only detail-trigger" : tabs.some((l) => l.active) ? undefined : 'active'}
    >
      <Icon name={detail ? "grid" : orbit ? "more" : "user"} />
      {!detail && (orbit ? "更多" : "我的")}
    </button>
  );
  return (
    <>
      {detail ? props.header && createPortal(button, props.header) : <nav className={orbit ? "mobile-dock" : "mobile-tabs mobile-bar"} aria-label="主导航">
        {tabs.map((link) => (
          <a
            key={link.href}
            ref={trackShortcut}
            href={link.href}
            aria-label={orbit ? undefined :
              link.href === '/queue' && props.queueCount > 0
                ? `生成队列，${props.queueCount} 个任务`
                : link.label
            }
            aria-current={link.active ? 'page' : undefined}
          >
            <Icon name={link.icon} />
            <span>{orbit ? link.label : link.href === '/queue' ? '队列' : link.href === '/voices' ? '声音' : link.label}</span>
            {link.href === '/queue' && props.queueCount > 0 && (orbit ? <span className="count">{props.queueCount}</span> : <b aria-hidden="true">{props.queueCount}</b>)}
          </a>
        ))}
        {button}
      </nav>}
      {open && (
        <Sheet
          open
          returnFocus={() => trigger.current}
          fallbackFocus={() => document.getElementById('main')}
          dismissible lightDismiss title={orbit ? "更多" : props.displayName}
          subtitle={props.admin ? '管理员' : '个人账号'}
          onClose={() => setRetained(undefined)}
          className={orbit ? "mobile-navigation" : detail ? "account-menu detail-sheet" : "account-menu"}
        >
          <nav
            ref={commands}
            aria-label="账号菜单"
            onClick={(event) => {
              if ((event.target as Element).closest('a')) setRetained(undefined);
            }}
          >
            <a href="/settings" aria-current={props.routeKey === 'settings' ? 'page' : undefined}>
              <Icon name="settings" />
              设置
              {!orbit && <Icon name="chevron" />}
            </a>
            {links.filter(link => retained.includes(link.href)).map((link) => (
              <a key={link.href} href={link.href} aria-current={link.active ? 'page' : undefined}>
                <Icon name={link.icon} />
                {link.label}
                {link.href === '/queue' && props.queueCount > 0 && <span className="count">{props.queueCount}</span>}
                {!orbit && <Icon name="chevron" />}
              </a>
            ))}
            <button type="button" onClick={props.logout}>
              <Icon name="exit" />
              退出登录
            </button>
          </nav>
        </Sheet>
      )}
    </>
  );
}
