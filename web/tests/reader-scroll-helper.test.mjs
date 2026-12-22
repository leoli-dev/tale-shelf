import test from 'node:test';
import assert from 'node:assert/strict';
import { register } from 'node:module';

register('./tsx-hooks.mjs', import.meta.url);
const {
  isElementScroll,
  getScrollTop,
  setScrollTop,
  scrollReaderTo,
  getMaxScroll,
  getViewportRect,
  getScrollTarget,
  getIntersectionRoot,
} = await import('../src/features/reading/scroll.ts');

test('scroll helpers handle desktop element scroll vs mobile document scroll with sticky header', () => {
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevGetComputedStyle = globalThis.getComputedStyle;
  try {
    let winScrollY = 240;
    const winCalls = [];
    const win = {
      innerHeight: 844,
      get scrollY() {
        return winScrollY;
      },
      scrollTo(opts) {
        winCalls.push(opts);
        winScrollY = opts.top;
      },
    };
    const header = { getBoundingClientRect: () => ({ top: 0, bottom: 56 }) };
    globalThis.window = win;
    globalThis.document = {
      scrollingElement: { scrollHeight: 5000 },
      documentElement: { scrollHeight: 5000 },
      querySelector: (sel) => (sel.includes('.p0-header') ? header : null),
    };

    const mainCalls = [];
    const main = {
      scrollTop: 120,
      scrollHeight: 3000,
      clientHeight: 700,
      getBoundingClientRect: () => ({ top: -180, bottom: 2820 }),
      scrollTo(opts) {
        mainCalls.push(opts);
        this.scrollTop = opts.top;
      },
    };

    // Desktop element scroll
    globalThis.getComputedStyle = () => ({ overflowY: 'auto' });
    assert.equal(isElementScroll(main), true);
    assert.equal(getScrollTop(main), 120);
    setScrollTop(main, 300);
    assert.equal(main.scrollTop, 300);
    scrollReaderTo(main, 450, 'smooth');
    assert.deepEqual(mainCalls, [{ top: 450, behavior: 'smooth' }]);
    assert.equal(getMaxScroll(main), 2300);
    assert.deepEqual(getViewportRect(main), { top: -180, bottom: 2820, height: 700 });
    assert.equal(getScrollTarget(main), main);
    assert.equal(getIntersectionRoot(main), main);

    // Mobile document scroll
    globalThis.getComputedStyle = () => ({ overflowY: 'visible' });
    assert.equal(isElementScroll(main), false);
    assert.equal(getScrollTop(main), 240);
    setScrollTop(main, 500);
    assert.equal(winScrollY, 500);
    scrollReaderTo(main, 700, 'smooth');
    assert.deepEqual(winCalls.at(-1), { top: 700, behavior: 'smooth' });
    assert.equal(getMaxScroll(main), 5000 - 844);
    assert.deepEqual(getViewportRect(main), { top: 56, bottom: 844, height: 788 });
    assert.equal(getScrollTarget(main), win);
    assert.equal(getIntersectionRoot(main), null);

    const controls = { getBoundingClientRect: () => ({ top: 784, height: 60 }) };
    globalThis.document.querySelector = (sel) => sel === '.reader-controls' ? controls : header;
    assert.deepEqual(getViewportRect(main), { top: 56, bottom: 784, height: 728 });
    win.visualViewport = { offsetTop: 0, height: 500 };
    assert.deepEqual(getViewportRect(main), { top: 56, bottom: 500, height: 444 });
  } finally {
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.getComputedStyle = prevGetComputedStyle;
  }
});
