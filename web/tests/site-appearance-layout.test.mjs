import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { register } from 'node:module';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
register('./tsx-hooks.mjs', import.meta.url);
const { MobileTabs } = await import('../src/ui/AppSidebar.tsx');

test('both layouts expose one current item and keep the queue on the primary bar', () => {
  for (const orbit of [true,false]) {
    const markup = renderToStaticMarkup(createElement(MobileTabs, {orbit,admin:true,routeKey:'queue',queueCount:4,displayName:'A',logout(){}}));
    assert.equal((markup.match(/aria-current="page"/g)??[]).length,1);
    assert.equal((markup.match(/<a /g)??[]).length,orbit?3:4);
    assert.equal(markup.includes('href="/voices"'),!orbit);
    assert.equal((markup.match(/href="\/queue"/g)??[]).length,1);
    assert.equal((markup.match(/<button/g)??[]).length,1);
  }
});

test('each style has light and dark palettes and common structural tokens', () => {
  const css = readFileSync(new URL('../src/theme/tokens.css',import.meta.url),'utf8');
  for (const style of ['reading-room','orbit-glass']) {
    const rules=[...css.matchAll(/([^{}]+)\{([^{}]+)\}/g)].filter(([_,selector])=>selector.includes(style));
    for (const dark of [false,true]) {
      const declarations = rules.filter(([_,selector])=>selector.includes('data-theme="dark"')===dark).map(rule=>rule[2]).join('');
      for (const token of ['ground','ink','muted','accent','hairline','reading','surface','sheet',...(dark?[]:['sans','serif','focus','panel-surface','player-filter'])]) {
        assert.match(declarations,new RegExp('--'+token+':'),style+' '+token);
      }
    }
  }
});

test('dark mode lives on the same html element as the site style',()=>{
  for (const file of ['mobile.css','features/library/ResumeCard.css','pages/library/Library.css']) {
    const css=readFileSync(new URL('../src/'+file,import.meta.url),'utf8');
    assert.doesNotMatch(css,/\[data-site-style=[^\]]+\]\)\s+\[data-theme/);
    assert.match(css,/\[data-site-style=[^\]]+\]\)\[data-theme/);
  }
});

test('Reading Room phone admin actions reserve a full touch target on the buttons themselves', () => {
  const css = readFileSync(new URL('../src/mobile.css', import.meta.url), 'utf8');
  const phone = css.slice(css.indexOf('@media (max-width: 767px) {')).split('\n}')[0];
  for (const selector of ['.admin-header-actions > .ts-primary', '.users-actions .ts-button']) {
    const rule = phone.split(selector + ' {')[1]?.split('}')[0];
    assert.match(rule, /min-height: 44px/);
    if (selector.includes('users-actions')) assert.match(rule, /min-width: 44px/);
  }
});

const layoutCSS = file => readFileSync(new URL('../src/' + file, import.meta.url), 'utf8');

test('both sticky action bars reserve dock and navigation space through the final row', () => {
  const shell = layoutCSS('shell.css');
  assert.match(shell, /html:has\(.bt-selbar, .p0-savebar\)\s*{\s*--action-inset: calc\(max\(var\(--dock-clearance, 0px\), var\(--nav-height, 0px\)\)/);
  assert.match(shell, /\.p0-main:has\(.bt-selbar, .p0-savebar\)\s*{\s*padding-bottom: calc\(var\(--action-inset\)/);
  for (const file of ['pages/book/SelectionBar.css', 'pages/import/ImportPlan.css']) {
    const css = layoutCSS(file);
    assert.match(css, /position:\s*sticky;\s*bottom:\s*var\(--action-inset\)/);
    assert.doesNotMatch(css, /margin[^;]*-150px/);
  }
});

test('section jumps clear the measured header in either style', () => {
  assert.match(layoutCSS('pages/admin/SectionLinks.css'),
    /^\.admin \.p0-card\[id\] { scroll-margin-top:calc\(var\(--shell-header-height\) \+ 18px\)/m);
});

test('compact controls have full touch targets even beyond the mobile breakpoint', () => {
  const rule = layoutCSS('mobile.css').split('@media (max-width: 767px), (any-pointer: coarse) {')[1]?.split('}')[0];
  for (const group of ['users-actions', 'import-issue', 'voice-browser-languages']) {
    assert.ok(rule?.includes('.' + group), group);
  }
  assert.match(rule, /min-height: 44px/);
  assert.match(rule, /min-width: 44px/);
});

test('short screens leave the last selected row clear of sticky chapter headings', () => {
  const rule = layoutCSS('pages/book/SelectionBar.css').split('@media (max-height: 500px)')[1];
  assert.match(rule, /\.book-tree-select \.p0-chapter\s*{\s*position: static/);
});

test('centering controls over a sticky action bar also clears the shell header', () => {
  const rule = layoutCSS('style.css').split('.p0-main:has(.bt-selbar, .p0-savebar)')[1]?.split('}')[0];
  assert.match(rule, /scroll-margin-top:\s*calc\(var\(--shell-header-height,80px\) \+ 12px\)/);
});

test('Orbit bottom sheets reveal stationary targets through the whole entrance', () => {
  const css = layoutCSS('ui/Sheet.css');
  assert.match(css, /\.ts-sheet\[open\]:not\([^)]*\)[^{]*\{[^}]*animation-name:\s*og-rise/);
  const rise = css.split('@keyframes og-rise')[1].split('@keyframes')[0];
  assert.match(rise, /clip-path:\s*inset\(100%/);
  assert.doesNotMatch(rise, /\b(transform|translate|scale|top|bottom)\s*:/);
});

test('queue, library and voice controls have full-size button or radio boxes', () => {
  for (const [file, selector] of [
    ['pages/queue/QueueFilters.css', '.queue-filters .ts-segmented label > span'],
    ['pages/queue/JobRow.css', '.p0-job .p0-small'],
    ['pages/library/Library.css', '.view-switch .ts-icon'],
    ['features/tts/VoiceBrowser.css', '.voice-browser-presets .voice-browser-actions > .p0-small'],
  ]) {
    const rule = layoutCSS(file).split(selector + ' {')[1]?.split('}')[0];
    assert.match(rule, /min-height:\s*44px/, selector);
    if (selector.includes('view-switch')) assert.match(rule, /min-width:\s*44px/);
  }
  assert.doesNotMatch(layoutCSS('pages/queue/Queue.css'), /\.ts-segmented label>span\s*\{[^}]*min-height:\s*40px/);
});
