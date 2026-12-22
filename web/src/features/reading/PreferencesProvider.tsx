import { createContext, useContext, useLayoutEffect, useMemo, useSyncExternalStore, type ReactNode } from 'react';
import { SiteStyleContext } from '../../theme/siteAppearance';
import type { Api } from '../library/data';
import { readingAnchor } from './appearanceAnchor';
import { paper } from './paper';
import { PreferencesStore, defaults, type Preferences } from './preferences-store';
export type { Preferences } from './preferences-store';

type Context = ReturnType<PreferencesStore['snapshot']>
  & Pick<PreferencesStore, 'change' | 'retry' | 'savePlaybackRate'>
  & {paper: ReturnType<typeof paper>};
const Context = createContext<Context | null>(null);
export function usePreferences() {
  const value = useContext(Context);
  if (!value) throw Error('缺少阅读设置');
  return value;
}

function applyMode(theme: Preferences['theme']) {
  document.documentElement.dataset.preferenceTheme = theme;
  window.dispatchEvent(new Event('taleshelf:theme'));
}
function subscribeTheme(update: () => void) {
  window.addEventListener('taleshelf:theme-applied', update);
  return () => window.removeEventListener('taleshelf:theme-applied', update);
}
const isDark = () => document.documentElement.dataset.theme === 'dark';

export function PreferencesProvider({api, actor, children}: {api: Api; actor: string; children: ReactNode}) {
  const store = useMemo(() => {
    let storage: Storage | undefined;
    try { storage = window.sessionStorage; } catch { /* Optional draft recovery. */ }
    return new PreferencesStore(api, {actor, storage});
  }, [api, actor]);
  const state = useSyncExternalStore(store.subscribe, store.snapshot);
  const dark = useSyncExternalStore(subscribeTheme, isDark);
  const {style, theme} = state.prefs;
  useLayoutEffect(() => {
    store.start();
    window.addEventListener('pagehide', store.pagehide);
    window.addEventListener('pageshow', store.pageshow);
    return () => {
      store.stop();
      window.removeEventListener('pagehide', store.pagehide);
      window.removeEventListener('pageshow', store.pageshow);
      document.documentElement.dataset.siteStyle = defaults.style;
      applyMode(defaults.theme);
    };
  }, [store]);
  useLayoutEffect(() => {
    const root = document.documentElement;
    if (root.dataset.siteStyle === style) return;
    const restore = readingAnchor();
    root.dataset.siteStyle = style;
    return restore?.();
  }, [style, store]);
  useLayoutEffect(() => applyMode(theme), [theme, store]);

  const value = {
    ...state, paper: paper(state.prefs, dark),
    change: store.change, retry: store.retry, savePlaybackRate: store.savePlaybackRate,
  };
  return <SiteStyleContext.Provider value={style}>
    <Context.Provider value={value}>{children}</Context.Provider>
  </SiteStyleContext.Provider>;
}
