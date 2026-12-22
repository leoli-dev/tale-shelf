import { useEffect, useState } from 'react';

const MOBILE_QUERY = '(max-width: 767px)';

/** 桌面端由 `.section-main` 自身滚动时返回真；移动端由文档滚动时返回假。 */
export function isElementScroll(main: HTMLElement | null | undefined): boolean {
  if (!main) return false;
  if (typeof getComputedStyle !== 'function') return true;
  const overflowY = getComputedStyle(main).overflowY;
  return overflowY === 'auto' || overflowY === 'scroll';
}

export function getScrollTop(main: HTMLElement | null | undefined): number {
  if (main && isElementScroll(main)) return main.scrollTop;
  return typeof window !== 'undefined' ? window.scrollY : 0;
}

export function setScrollTop(main: HTMLElement | null | undefined, top: number): void {
  if (main && isElementScroll(main)) {
    main.scrollTop = top;
    return;
  }
  if (typeof window !== 'undefined') window.scrollTo({ top, behavior: 'instant' });
}

export function scrollReaderTo(
  main: HTMLElement | null | undefined,
  top: number,
  behavior: ScrollBehavior = 'instant',
): void {
  if (main && isElementScroll(main)) {
    main.scrollTo({ top, behavior });
    return;
  }
  if (typeof window !== 'undefined') window.scrollTo({ top, behavior });
}

export function getMaxScroll(main: HTMLElement | null | undefined): number {
  if (main && isElementScroll(main)) return Math.max(0, main.scrollHeight - main.clientHeight);
  if (typeof document === 'undefined' || typeof window === 'undefined') return 0;
  const doc = document.scrollingElement ?? document.documentElement;
  return Math.max(0, doc.scrollHeight - window.innerHeight);
}

export function getViewportRect(main: HTMLElement): { top: number; bottom: number; height: number } {
  const visual = typeof window !== 'undefined' ? window.visualViewport : null;
  const visualTop = visual?.offsetTop ?? 0;
  const visualBottom = visual ? visualTop + visual.height : Infinity;
  if (isElementScroll(main)) {
    const r = main.getBoundingClientRect();
    if (!visual) return {top:r.top,bottom:r.bottom,height:main.clientHeight};
    const top = Math.max(r.top, visualTop), bottom = Math.min(r.bottom, visualBottom);
    return { top, bottom, height: Math.max(0, bottom - top) };
  }
  const header = typeof document !== 'undefined' ? document.querySelector<HTMLElement>('.p0-header, #tools') : null;
  const h = header?.getBoundingClientRect();
  const headerBottom = h && h.bottom > 0 && h.top <= 1 ? Math.max(0, h.bottom) : 0;
  const top = Math.max(headerBottom, main.getBoundingClientRect().top, visualTop);
  const tools = typeof document !== 'undefined' ? document.querySelector<HTMLElement>('.reader-controls')?.getBoundingClientRect() : null;
  const bottom = Math.min(tools?.height ? tools.top : Infinity, typeof window !== 'undefined' ? window.innerHeight : top, visualBottom);
  return { top, bottom, height: Math.max(0, bottom - top) };
}

export function getScrollTarget(main: HTMLElement | null | undefined): EventTarget | null {
  if (!main) return null;
  return isElementScroll(main) ? main : window;
}

export function getIntersectionRoot(main: HTMLElement | null | undefined): HTMLElement | null {
  return main && isElementScroll(main) ? main : null;
}

/**
 * 返回 `Range` 中首行实际渲染的文字。节点已脱离文档或布局被模拟等情况下没有可见行框，
 * 返回 `null`。
 */
export function firstTextLineRect(range: Range | null | undefined): {top:number;bottom:number;height:number} | null {
  if (!range || typeof range.getClientRects !== 'function') return null;
  const rects = range.getClientRects();
  for (let i = 0; i < rects.length; i++) {
    const rect = rects[i];
    if (rect && rect.width > 0 && rect.height > 0) return { top: rect.top, bottom: rect.bottom, height: rect.height };
  }
  return null;
}

export function useMobileScrollLayout(): boolean {
  const [mobile, setMobile] = useState(() =>
    typeof matchMedia === 'function' ? matchMedia(MOBILE_QUERY).matches : false,
  );
  useEffect(() => {
    if (typeof matchMedia !== 'function') return;
    const media = matchMedia(MOBILE_QUERY);
    const update = () => setMobile(media.matches);
    update();
    media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, []);
  return mobile;
}
