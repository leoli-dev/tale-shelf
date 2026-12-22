import { getScrollTop, getViewportRect, setScrollTop } from './scroll';

// Keep a live range in the existing text node. The user's Selection is independent.
export function readingAnchor() {
  const main = document.querySelector<HTMLElement>('.section-main');
  if (!main || getScrollTop(main) < 1) return;
  const top = getViewportRect(main).top;
  const paragraph = [...main.querySelectorAll<HTMLElement>('p[data-start]')]
    .find(node => node.getBoundingClientRect().bottom > top);
  if (!paragraph) return;
  const cursor = document.createTreeWalker(paragraph.querySelector('.reading-paragraph-text') ?? paragraph, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  while (cursor.nextNode()) {
    const text = cursor.currentNode as Text;
    if (!text.length) continue;
    range.selectNodeContents(text);
    if (range.getBoundingClientRect().bottom <= top) continue;
    let start = 0, end = text.length - 1;
    while (start < end) {
      const mid = Math.floor((start + end) / 2);
      range.setStart(text, mid);
      range.setEnd(text, mid + 1);
      if (range.getBoundingClientRect().bottom <= top) start = mid + 1;
      else end = mid;
    }
    range.setStart(text, start);
    range.setEnd(text, start + 1);
    const y = range.getBoundingClientRect().top - top;
    return () => {
      const events = new AbortController();
      const stop = () => {
        events.abort();
        delete main.dataset.reflow;
      };
      const align = () => {
        if (events.signal.aborted || !paragraph.isConnected || !paragraph.contains(range.startContainer)) return;
        const delta = range.getBoundingClientRect().top - getViewportRect(main).top - y;
        if (Math.abs(delta) > 0.5) {
          main.dataset.reflow = 'true';
          setScrollTop(main, getScrollTop(main) + delta);
          requestAnimationFrame(() => delete main.dataset.reflow);
        }
      };
      for (const event of ['wheel','touchstart','pointerdown','keydown','taleshelf:navigation-commit'])
        window.addEventListener(event, stop, {capture:true,signal:events.signal});
      align();
      requestAnimationFrame(align);
      void document.fonts.ready.then(align);
      const timeout = setTimeout(stop, 1500);
      return () => { clearTimeout(timeout); stop(); };
    };
  }
}
