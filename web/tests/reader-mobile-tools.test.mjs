import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = (path) => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8');
const compact = (value) => value.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\s+/g, ' ').trim();

function orbitPhoneBlock(css) {
  const start = css.lastIndexOf('@media (max-width:767px)', css.indexOf('--reader-tools-height:64px'));
  assert.ok(start >= 0, 'Orbit phone reader block');
  return css.slice(start);
}

test('Orbit phone reader matches Reading Room partitions with six native tools in its fixed bar', () => {
  const main = source('main.tsx');
  const breadcrumbs = main.indexOf('<Breadcrumbs');
  const notifications = main.indexOf('<Notifications');
  const sectionHeader = main.indexOf('section-header');
  assert.ok(breadcrumbs > 0 && sectionHeader > breadcrumbs && notifications > sectionHeader,
    'the notification trigger stays at the end of the common header');
  assert.match(main, /<Notifications api=\{api\}\s*\/>/);

  const page = source('pages/section/SectionPage.tsx');
  assert.equal(page.match(/className="mobile-contents"/g)?.length, 1);
  assert.equal(page.match(/<ReaderTools /g)?.length, 1);
  assert.equal(page.match(/className="section-bookmarks-opener"/g)?.length, 1);
  assert.equal(page.match(/aria-label="跟读"/g)?.length, 1);
  assert.equal(page.match(/\{sectionAudio\.toggle\}/g)?.length, 1);
  assert.equal(page.match(/<ActionMenu label="本节操作"/g)?.length, 1);
  const order = [
    page.indexOf('className="mobile-contents"'),
    page.indexOf('<ReaderTools '),
    page.indexOf('className="section-bookmarks-opener"'),
    page.indexOf('aria-label="跟读"'),
    page.indexOf('{sectionAudio.toggle}'),
  ];
  assert.ok(order.every((at) => at > 0));
  assert.deepEqual([...order].sort((a, b) => a - b), order);
  assert.match(page, /\{sectionAudio\.toggle\}\s*<\/div>\s*\{contentsOpen/);
  assert.ok(page.indexOf('<ActionMenu label="本节操作"') > page.indexOf('className="contents-sheet"'),
    'section actions stay a header sibling outside .reader-controls');

  const css = compact(source('mobile.css'));
  const block = orbitPhoneBlock(css);
  assert.doesNotMatch(block, /data-site-style="reading-room"/, 'phone changes stay out of Reading Room');
  assert.doesNotMatch(block, /:has\(\.mobile-contents\)/, 'no directory position/margin reservation');
  assert.match(block, /\.reader-shell \.p0-header \{ flex-wrap:nowrap; [^}]*backdrop-filter:none/);
  assert.match(block, /\.p0-header > \.section-header \{ position:static; width:auto; flex:none; [^}]*background:transparent/);
  assert.match(block, /\.p0-header > \.inbox-trigger \{ flex:none; min-width:44px; min-height:44px; \}/);
  assert.match(block, /\.p0-header \.crumbs li:last-child > \[aria-current\] \{ flex:1 1 auto; min-width:0; padding-inline:4px; \}/);
  const directory = block.match(/\.reader-shell \.reader-controls \.mobile-contents \{([^}]*)\}/)?.[1];
  assert.equal(directory?.trim(), 'display:inline-flex;', 'directory is a native bar item, not absolutely positioned');
  const capsule = block.match(/\.reader-shell \.p0-header \.reader-controls\.mobile-bar \{([^}]*)\}/)?.[1] ?? '';
  assert.match(capsule, /position:fixed/);
  assert.match(block, /--mobile-bar-inset:auto max\(10px, env\(safe-area-inset-right\)\) var\(--reader-tools-bottom\) max\(10px, env\(safe-area-inset-left\)\)/);
  assert.match(block, /--reader-tools-bottom:calc\(12px \+ env\(safe-area-inset-bottom\)\)/);
  assert.match(block, /--mobile-bar-width:420px/);
  const dock = compact(source('ui/AppSidebar.css')).match(/\.mobile-dock \{([^}]*position:fixed[^}]*)\}/)?.[1] ?? '';
  for (const bar of [dock, capsule]) {
    assert.match(bar, /inset:var\(--mobile-bar-inset\)/);
    assert.match(bar, /max-width:var\(--mobile-bar-width\)/);
  }
  assert.match(capsule, /display:flex/);
  assert.match(capsule, /border-radius:34px/);
  assert.match(capsule, /background:var\(--glint\),var\(--surface\)/);
  assert.match(capsule, /backdrop-filter:none/);
  assert.doesNotMatch(capsule, /\btransform\s*:/);
  assert.match(block, /\.reader-controls\.mobile-bar > :is\(a, button\) \{[^}]*flex:1 1 0;[^}]*min-width:44px;[^}]*min-height:44px;[^}]*height:52px;[^}]*flex-direction:column;[^}]*color:var\(--ink-2\);/);
  const captions = block.match(/[^{}]*\.reader-controls\.mobile-bar \.tool-caption[^{}]*\{([^}]*)\}/)?.[0] ?? '';
  assert.match(captions, /\.mobile-contents span/);
  assert.match(captions, /display:inline/);
  assert.match(block, /\[aria-pressed='true'\][^{}]*\{ background:var\(--accent-tint\); color:var\(--accent-soft\); \}/);
});

test('Orbit phone padding and player use measured dock clearance; tablet and desktop keep one header row', () => {
  const mobile = compact(source('mobile.css'));
  const block = orbitPhoneBlock(mobile);
  assert.match(block, /--reader-tools-height:64px/);
  assert.match(block, /--reader-tools-bottom:calc\(12px \+ env\(safe-area-inset-bottom\)\)/);
  assert.match(block, /:where\(html\[data-site-style="orbit-glass"\]\) body \.reader-shell \.section-main \{ padding-bottom:calc\(max\(var\(--reader-tools-bottom\) \+ var\(--reader-tools-height\) \+ 32px, var\(--dock-clearance, 0px\) \+ max\(32px, env\(safe-area-inset-bottom\) \+ var\(--reader-tools-gap\)\)\)\); \}/);
  assert.match(block, /scroll-padding-bottom:calc\(max\(var\(--reader-tools-bottom\) \+ var\(--reader-tools-height\) \+ var\(--reader-tools-gap\), var\(--dock-clearance, 0px\) \+ var\(--reader-tools-gap\)\)\)/);

  const dock = compact(source('features/player/PlayerDock.css'));
  assert.match(dock, /body:has\(\.reader-shell\) \.p0-player \{ bottom:calc\(var\(--reader-tools-bottom, calc\(12px \+ env\(safe-area-inset-bottom\)\)\) \+ var\(--reader-tools-height, 64px\) \+ var\(--reader-tools-gap, 8px\)\); \}/);
  const dockTsx = source('features/player/PlayerDock.tsx');
  assert.match(dockTsx, /getBoundingClientRect\(\)\.height\s*\+\s*\(parseFloat\(getComputedStyle\(node\)\.bottom\)\|\|0\)/);
  assert.match(dockTsx, /root\.style\.setProperty\('--dock-clearance',value\)/);

  const scroll = source('features/reading/scroll.ts');
  assert.match(scroll, /document\.querySelector<HTMLElement>\('\.reader-controls'\)\?\.getBoundingClientRect\(\)/);
  assert.doesNotMatch(scroll, /\.section-header/, 'scroll helper uses the existing .reader-controls measurement');

  const section = compact(source('pages/section/SectionPage.css'));
  assert.match(section, /\.reader-shell \.p0-header > \.breadcrumb-bar \{ flex:1 1 0; \}/);
  assert.doesNotMatch(section, /\.reader-shell \.p0-header\s*\{[^}]*flex-wrap:\s*wrap/);
  assert.doesNotMatch(section, /\.reader-shell \.p0-header\s*>\s*\.breadcrumb-bar\s*\{[^}]*flex-basis:100%/);

  const readingRoomBar = compact(source('mobile.css')).match(/reading-room"\]\) \.p0-app \.mobile-bar \{([^}]*)\}/)?.[1] ?? '';
  assert.match(readingRoomBar, /position:\s*fixed/);
  assert.match(readingRoomBar, /display:\s*flex/);
});
