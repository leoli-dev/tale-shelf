import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { register } from 'node:module';
import React from 'react';
import { create, act } from 'react-test-renderer';
import { renderToStaticMarkup } from 'react-dom/server';

globalThis.IS_REACT_ACT_ENVIRONMENT = true;
register('./tsx-hooks.mjs', import.meta.url);

const { AppSidebar, AppSidebarAccount } = await import('../src/ui/AppSidebar.tsx');
const { TrailProvider, usePageTrail } = await import('../src/features/navigation/TrailProvider.tsx');
const { ReadingParagraph } = await import('../src/features/reading/ReadAlong.tsx');
const { paragraphs } = await import('../src/features/history/paragraph-offsets.ts');
const { anchorParagraph } = await import('../src/features/reading/offset-mapping.ts');
const { revisionIndex, textNodeIndex } = await import('../src/features/reading/word-timings.ts');
const source = (path) => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8');
const cssRule = (css, selector) => {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return css.match(new RegExp(escaped + '\\s*\\{([^}]*)\\}'))?.[1] ?? '';
};

test('reader sidebar reuses the shared account area with settings and logout', async () => {
  const displayName = '一位名字非常非常长的合成读者'.repeat(4);
  const loggedOut = [];
  let tree;
  await act(async () => {
    tree = create(
      React.createElement(AppSidebarAccount, {
        routeKey: 'section',
        displayName,
        logout: () => loggedOut.push('logout'),
      }),
    );
  });
  const name = tree.root.findByProps({ className: 'app-account-name' });
  assert.equal(name.props.children, displayName);
  assert.equal(name.props.title, displayName);
  const settings = tree.root.findAllByType('a').find((node) => node.props.href === '/settings');
  assert.ok(settings);
  assert.equal(settings.props['aria-label'], '设置');
  assert.equal(settings.props['aria-pressed'], false);
  const logout = tree.root.findAllByType('button').find((node) => node.props['aria-label'] === '退出登录');
  assert.ok(logout);
  await act(async () => logout.props.onClick());
  assert.deepEqual(loggedOut, ['logout']);
  await act(async () => tree.unmount());

  const markup = renderToStaticMarkup(
    React.createElement(AppSidebar, {
      routeKey: 'section',
      admin: false,
      displayName: '读者',
      queueCount: 0,
      logout() {},
    }),
  );
  assert.match(markup, /class="p0-account"/);
  assert.match(markup, /href="\/settings"/);
  assert.match(markup, /aria-label="退出登录"/);
});

test('registering a title or refreshing the header does not render the same page again', async () => {
  let renders = 0;
  function Page() {
    usePageTrail({bookTitle:'合成书籍'});
    renders++;
    return null;
  }
  const page = React.createElement(Page);
  function Shell({path, count}) {
    const [trail, register] = React.useState();
    return React.createElement(TrailProvider, {path, register, items:trail?.items},
      React.createElement('header', null, trail?.items.at(-1).label, count), page);
  }
  let tree;
  const render = (path, count) => React.createElement(Shell, {path, count});
  await act(() => { tree = create(render('/library', 1)); });
  try {
    assert.deepEqual(tree.root.findByType('header').children, ['书库', '1']);
    await act(() => tree.update(render('/library', 2)));
    assert.deepEqual(tree.root.findByType('header').children, ['书库', '2']);
    assert.equal(renders, 1);
    await act(() => tree.update(render('/books/00000000-0000-4000-8000-000000000001', 2)));
    assert.deepEqual(tree.root.findByType('header').children, ['合成书籍', '2']);
    assert.equal(renders, 2);
  } finally {
    await act(() => tree.unmount());
  }
});

test('switching between library, book and reader keeps the sidebar, brand, navigation and account mounted', async () => {
  const props = {admin: true, displayName: '读者', queueCount: 2, logout() {}};
  const render = routeKey => React.createElement(AppSidebar, {...props, routeKey});
  let tree;
  await act(() => { tree = create(render('library')); });
  try {
    const sidebar = tree.root.findByType('aside');
    const brand = sidebar.findByProps({className:'brand'});
    const nav = sidebar.findByType('nav');
    const account = sidebar.findByProps({className:'p0-account'});
    const directory = sidebar.findByProps({className:'reader-directory'});
    for (const route of ['book','section','settings','section','library']) {
      const library = nav.findByProps({href:'/library'}).props;
      await act(() => tree.update(render(route)));
      assert.equal(tree.root.findByType('aside'), sidebar);
      assert.equal(sidebar.findByProps({className:'brand'}), brand);
      assert.equal(sidebar.findByType('nav'), nav);
      assert.equal(sidebar.findByProps({className:'p0-account'}), account);
      assert.equal(account.findByProps({href:'/settings'}).props['aria-pressed'], route === 'settings');
      assert.equal(nav.props.hidden, route === 'section');
      assert.equal(directory.props.hidden, route !== 'section');
      if (library['aria-current'] && route !== 'settings') {
        assert.equal(nav.findByProps({href:'/library'}).props, library);
      }
      if (route === 'section') {
        const toggle = sidebar.findByProps({'aria-label':'显示主导航'});
        await act(() => toggle.props.onClick());
        assert.equal(nav.props.hidden, false);
        assert.equal(directory.props.hidden, true);
        assert.equal(nav.findByProps({href:'/library'}).props['aria-current'], 'page');
        assert.ok(sidebar.findByProps({'aria-label':'显示本书目录'}));
      }
    }
  } finally {
    await act(() => tree.unmount());
  }
});

test('reader aside keeps the account pinned and scrolls its directory independently', () => {
  const css = source('pages/section/SectionPage.css');
  const directory = css.split('.reader-directory{')[1].split('}')[0];
  assert.match(directory, /flex:1 1 auto/);
  assert.match(directory, /min-height:0/);
  assert.match(directory, /overflow-y:auto/);
  assert.match(directory, /overscroll-behavior:contain/);
  const sidebarCss = source('ui/AppSidebar.css');
  assert.match(sidebarCss, /\.app-sidebar\s*\{[^}]*height: 100dvh;[^}]*overflow: hidden/);
  assert.match(sidebarCss, /\.app-sidebar > \.p0-account \{ flex:none; min-width:0; \}/);
  assert.match(sidebarCss, /@media \(max-width:767px\) \{\s*\.app-sidebar \{ display:none; \}/);
  assert.match(sidebarCss, /\.sidebar-heading\s*\{[^}]*flex: none/);
  assert.match(sidebarCss, /\.app-sidebar > \[hidden\] \{ display: none; \}/);
  for (const style of ['reading-room', 'orbit-glass']) {
    const accountName = sidebarCss
      .split('\n')
      .find((line) => line.startsWith(`:where(html[data-site-style="${style}"]) .app-account-name`));
    assert.ok(accountName, `${style} account name rule`);
    for (const token of ['flex:1', 'min-width:0', 'overflow:hidden', 'text-overflow:ellipsis', 'white-space:nowrap']) {
      assert.ok(accountName.includes(token), `${style} account name ${token}`);
    }
  }
  assert.match(sidebarCss, /\.app-sidebar \.p0-account \.ts-icon \{[^}]*flex:none;[^}]*min-width:36px/);
  assert.match(sidebarCss, /\.p0-account>:is\(\.ts-button, \.ts-icon, \.p0-avatar\) \{ flex:none; \}/);
  const shellCss = source('shell.css');
  assert.match(shellCss, /\.app-sidebar \.p0-account \.ts-icon/);
});

test('reader column uses one ground surface while keeping centered width and side panels', () => {
  const css = source('pages/section/SectionPage.css');
  const column = css.split('.section-column{')[1].split('}')[0];
  assert.match(column, /background:var\(--ground\)/);
  assert.match(column, /flex:1;min-width:0;min-height:0/);
  assert.match(css, /\.section-main\{background:var\(--ground\);flex:1;overflow:auto;width:100%;max-width:680px;margin:0 auto;/);
  assert.match(source('features/reading/ReaderTools.css'), /\.section-column>\.section-main\{max-width:var\(--reader-width,680px\)\}/);
  assert.match(source('features/reading/SectionBookmarks.css'), /\.section-reader-side\{flex:0 0 var\(--reader-panel-width\)/);
  assert.match(source('shell.css'), /--reader-panel-width: 304px/);
  assert.match(source('features/player/PlayerDock.css'), /var\(--sidebar-width\) - var\(--dock-side-width\)/);
});

test('blank lines keep original paragraph nodes, offsets, order and bookmark positions', async () => {
  const text = '甲\n\n乙\n\n\n丙';
  const ps = paragraphs(text);
  assert.deepEqual(ps, [
    { text: '甲', start: 0 },
    { text: '', start: 2 },
    { text: '乙', start: 3 },
    { text: '', start: 5 },
    { text: '', start: 6 },
    { text: '丙', start: 7 },
  ]);

  // Bookmark and keyboard offsets still resolve to the untouched source nodes.
  const nodes = ps.map((p) => ({ dataset: { start: String(p.start) }, text: p.text }));
  const root = { querySelectorAll: (selector) => (selector === 'p[data-start]' ? nodes : []) };
  assert.equal(anchorParagraph(root, 2), nodes[1], 'blank bookmark maps to its original blank paragraph');
  assert.equal(anchorParagraph(root, 4), nodes[2], 'offset after a blank maps to the following paragraph');
  assert.equal(anchorParagraph(root, 5), nodes[3]);
  assert.equal(anchorParagraph(root, 7), nodes[5]);

  // The presentation class marks only blank paragraphs; ordinals stay source-based.
  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(ReadingParagraph, {
          sectionId: 's',
          revisionId: 'r',
          index: 3,
          start: 5,
          text: '',
          isBlock: false,
          isTapped: false,
          hasBookmark: false,
          isActive: false,
          matching: true,
          isRoving: false,
          bookmarkBusy: false,
          onParagraphPointerDown() {},
          onParagraphClick() {},
          onParagraphKeyDown() {},
          onBookmarkClick() {},
        }),
      );
    });
    const p = tree.root.findByType('p');
    assert.match(p.props.className, /\brl-empty\b/);
    assert.equal(p.props['data-start'], 5);
    assert.equal(p.props.id, 'reading-s-r-5');
    assert.equal(p.findByType('button').props['aria-label'], '为第 4 段添加书签');
    assert.equal(p.findByProps({ className: 'reading-paragraph-text' }).findAllByType('br').length, 1);
  } finally {
    await act(async () => tree?.unmount());
  }

  const readAlong = source('features/reading/ReadAlong.tsx');
  assert.doesNotMatch(readAlong, /displayParagraphs|sourceIndex/);
  assert.match(readAlong, /ps = useMemo\(\(\) => paragraphs\(body\.text\), \[body\.text\]\)/);
});

test('blank lines render as compact separators with no blank bookmark control over text', () => {
  const css = source('features/reading/ReadAlong.css');
  assert.doesNotMatch(css, /76\.5/);

  const blank = cssRule(css, '.rl-body p.rl-empty');
  assert.match(blank, /height:\s*\.\d+em/);
  assert.match(blank, /min-height:\s*0/);
  assert.match(blank, /margin-bottom:\s*0/);
  assert.match(blank, /line-height:\s*0/);
  assert.doesNotMatch(blank, /display:\s*none/, 'blank source paragraph remains in document order');

  const extra = cssRule(css, '.rl-body p.rl-empty + p.rl-empty');
  assert.match(extra, /height:\s*\.\d+em/);
  assert.match(cssRule(css, '.rl-body p.rl-empty > .reading-paragraph-text br'), /display:\s*none/);
  assert.match(cssRule(css, '.rl-body p.rl-empty > .ts-button'), /display:\s*none/);
  assert.match(cssRule(css, '.rl-body p:focus-visible'), /outline:\s*3px solid var\(--focus\)/);
  assert.match(cssRule(css, '.rl-body p.rl-empty:focus-visible'), /outline-offset:/);
});

test('bookmarked blank lines keep their existing marker clear of adjacent markers', () => {
  const readAlongCss = source('features/reading/ReadAlong.css');
  const bookmarksCss = source('features/reading/SectionBookmarks.css');
  const markerRule = cssRule(bookmarksCss, '.reading-paragraph[data-has-bookmark=true]::after');
  assert.ok(markerRule, 'existing bookmark marker rule remains');
  assert.doesNotMatch(markerRule, /display:\s*none|visibility:\s*hidden|opacity:\s*0(?:[;\s]|$)/);
  const markerTopEm = Number(markerRule.match(/(?:^|;)top:\s*([.\d]+)em/)?.[1]);
  const markerHeightPx = Number(markerRule.match(/(?:^|;)height:\s*([.\d]+)px/)?.[1]);
  assert.ok(markerTopEm > 0 && markerHeightPx > 0, 'marker geometry is readable');

  const bookmarkHeight = (selector) => {
    const rule = cssRule(readAlongCss, selector);
    const match = rule.match(/height:\s*calc\(\s*([.\d]+)em\s*\+\s*([.\d]+)px\s*\)/);
    assert.ok(match, `${selector} provides marker height`);
    return { em: Number(match[1]), px: Number(match[2]) };
  };
  const singleBookmarkHeight = bookmarkHeight('.rl-body p.rl-empty[data-has-bookmark=true]');
  const consecutiveBookmarkHeight = bookmarkHeight('.rl-body p.rl-empty + p.rl-empty[data-has-bookmark=true]');
  assert.deepEqual(singleBookmarkHeight, { em: markerTopEm, px: markerHeightPx });
  assert.deepEqual(consecutiveBookmarkHeight, { em: markerTopEm, px: markerHeightPx });

  const blankHeightEm = Number(cssRule(readAlongCss, '.rl-body p.rl-empty').match(/height:\s*([.\d]+)em/)?.[1]);
  const extraBlankHeightEm = Number(cssRule(readAlongCss, '.rl-body p.rl-empty + p.rl-empty').match(/height:\s*([.\d]+)em/)?.[1]);
  const paragraphMarginEm = Number(cssRule(source('pages/section/SectionPage.css'), '.p0-body p').match(/margin:\s*0\s+0\s+([.\d]+)em/)?.[1]);
  assert.equal(blankHeightEm, 0.35);
  assert.equal(extraBlankHeightEm, 0.75);
  assert.equal(paragraphMarginEm, 0.65);
  for (const media of readAlongCss.matchAll(/@media[^{]+\{([^{}]*)\}/g)) {
    assert.doesNotMatch(media[1], /rl-empty[^}]*\{[^}]*(?:height|line-height)/,
      `media query must not change blank line height: ${media[0]}`);
  }
  for (const media of bookmarksCss.matchAll(/@media[^{]+\{([^{}]*)\}/g)) {
    assert.doesNotMatch(media[1], /reading-paragraph\[data-has-bookmark=true\]::after\{[^}]*(?:top|height)/,
      `media query must not change bookmark marker vertical geometry: ${media[0]}`);
  }
  assert.doesNotMatch(readAlongCss, /rl-empty[^{}]*::after\s*\{[^}]*(?:display:\s*none|visibility:\s*hidden|opacity:\s*0)/,
    'existing bookmark markers on blank lines stay visible');

  const layout = (text, bookmarkedOffsets, fontSize, lineHeight) => {
    const ps = paragraphs(text);
    const bookmarked = new Set(bookmarkedOffsets);
    let top = 0;
    return ps.map((p, index) => {
      const empty = p.text === '';
      const hasBookmark = bookmarked.has(p.start);
      const height = empty
        ? (hasBookmark
            ? singleBookmarkHeight.em * fontSize + singleBookmarkHeight.px
            : (index > 0 && ps[index - 1].text === '' ? extraBlankHeightEm : blankHeightEm) * fontSize)
        : fontSize * lineHeight;
      const marginBottom = empty ? 0 : paragraphMarginEm * fontSize;
      const box = {
        ...p,
        empty,
        hasBookmark,
        top,
        bottom: top + height,
        marker: hasBookmark
          ? { top: top + markerTopEm * fontSize, bottom: top + markerTopEm * fontSize + markerHeightPx }
          : null,
      };
      top += height + marginBottom;
      return box;
    });
  };

  const cases = [
    { name: 'bookmarked blank before marked paragraph', text: '甲\n\n乙', offsets: [2, 3] },
    { name: 'marked paragraph before bookmarked blank', text: '甲\n\n乙', offsets: [0, 2] },
    { name: 'bookmarked blank between marked paragraphs', text: '甲\n\n乙', offsets: [0, 2, 3] },
    { name: 'consecutive bookmarked blanks', text: '甲\n\n\n乙', offsets: [2, 3, 4] },
    { name: 'first consecutive blank bookmarked', text: '甲\n\n\n乙', offsets: [0, 2] },
    { name: 'later consecutive blank bookmarked', text: '甲\n\n\n乙', offsets: [3, 4] },
  ];
  for (const viewport of [{ name: 'desktop', width: 1440 }, { name: 'mobile', width: 390 }]) {
    for (const fontSize of [14, 17, 18, 24, 32]) {
      for (const lineHeight of [1.4, 1.6, 1.8, 2.4]) {
        for (const scenario of cases) {
          const boxes = layout(scenario.text, scenario.offsets, fontSize, lineHeight);
          const label = `${scenario.name} ${viewport.name} ${fontSize}px/${lineHeight}`;
          for (const box of boxes) {
            if (box.empty && box.marker) {
              assert.ok(box.marker.top >= box.top - 1e-9 && box.marker.bottom <= box.bottom + 1e-9,
                `${label}: blank bookmark marker stays inside its own line ${JSON.stringify(box)}`);
            }
          }
          for (let index = 0; index < boxes.length - 1; index++) {
            const current = boxes[index].marker;
            const next = boxes[index + 1].marker;
            if (current && next) {
              assert.ok(current.bottom <= next.top + 1e-9,
                `${label}: adjacent bookmark markers do not overlap ${JSON.stringify({ current, next })}`);
            }
          }
        }
      }
    }
  }

  const unbookmarked = layout('甲\n\n乙', [], 17, 1.6);
  const startSpacing = unbookmarked[2].top - unbookmarked[0].top;
  assert.ok(Math.abs(startSpacing - 44) <= 0.5,
    `unbookmarked single blank keeps about 44px start spacing at 17px/1.6: ${startSpacing}`);

  const markup = renderToStaticMarkup(
    React.createElement(ReadingParagraph, {
      sectionId: 's',
      revisionId: 'r',
      index: 1,
      start: 2,
      text: '',
      isBlock: false,
      isTapped: false,
      hasBookmark: true,
      isActive: false,
      matching: true,
      isRoving: false,
      bookmarkBusy: false,
      onParagraphPointerDown() {},
      onParagraphClick() {},
      onParagraphKeyDown() {},
      onBookmarkClick() {},
    }),
  );
  assert.match(markup, /class="[^"]*\brl-empty\b[^"]*"/);
  assert.match(markup, /data-has-bookmark="true"/);
});

test('word timing ranges still read every original paragraph holder including blank lines', () => {
  const text = '甲\n\n乙';
  const index = revisionIndex(text);
  assert.deepEqual(index.paragraphs.map((p) => p.text), ['甲', '', '乙']);
  const holders = index.paragraphs.map((p) => {
    const node = p.text
      ? { textContent: p.text, isConnected: true, start: p.start }
      : null;
    return { textContent: p.text, node };
  });
  const rootFor = (list) => ({
    querySelectorAll: (selector) => (selector === '.reading-paragraph-text' ? list : []),
  });
  const previous = {
    NodeFilter: globalThis.NodeFilter,
    document: globalThis.document,
    Range: globalThis.Range,
  };
  globalThis.NodeFilter = { SHOW_TEXT: 4 };
  globalThis.document = {
    createTreeWalker(holder) {
      let done = false;
      return { nextNode: () => (done || !holder.node ? null : ((done = true), holder.node)) };
    },
  };
  class MockRange {
    setStart(node, offset) { this.start = node.start + offset; }
    setEnd(node, offset) { this.end = node.start + offset; }
    toString() { return text.slice(this.start, this.end); }
  }
  globalThis.Range = MockRange;
  try {
    const rangeFor = textNodeIndex(rootFor(holders), index);
    assert.ok(rangeFor);
    const cue = (start) => ({ start_char: start, end_char: start + 1, start_ms: start, end_ms: start + 1, range: [start, start + 1] });
    assert.equal(rangeFor(cue(0)).toString(), '甲');
    assert.equal(rangeFor(cue(3)).toString(), '乙');
    assert.equal(rangeFor(cue(1)), null, 'newline separator has no text node');
    assert.equal(textNodeIndex(rootFor(holders.filter((h) => h.textContent !== '')), index), null,
      'dropping original paragraph holders must not be silently reindexed');
  } finally {
    if (previous.NodeFilter === undefined) delete globalThis.NodeFilter;
    else globalThis.NodeFilter = previous.NodeFilter;
    if (previous.document === undefined) delete globalThis.document;
    else globalThis.document = previous.document;
    if (previous.Range === undefined) delete globalThis.Range;
    else globalThis.Range = previous.Range;
  }
});
