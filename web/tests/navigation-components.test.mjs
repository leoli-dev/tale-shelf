import { test } from 'node:test';
import assert from 'node:assert/strict';
import { register } from 'node:module';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

register('./tsx-hooks.mjs', import.meta.url);
const { AppSidebar, AppMobileMenu } = await import('../src/ui/AppSidebar.tsx');
const { Segmented } = await import('../src/ui/Segmented.tsx');
const { BookCover } = await import('../src/ui/BookCover.tsx');
const { SectionLinks } = await import('../src/pages/admin/SectionLinks.tsx');
const render = (component, props) => renderToStaticMarkup(createElement(component, props));
const props = { displayName: '读者', admin: false, queueCount: 3, logout() {} };

test('personal navigation retains the full library, voice, queue and account links', () => {
  const html = render(AppSidebar, { ...props, routeKey: 'import-review' });
  for (const path of ['library', 'bookmarks', 'queue', 'voices', 'trash', 'settings']) {
    assert.ok(html.includes('href="/' + path + '"'), path);
  }
  assert.match(html, /href="\/library" aria-current="page"/);
  assert.match(html, /aria-label="退出登录"/);
  assert.doesNotMatch(html, /\/admin\//);
  assert.equal(html.match(/aria-current=/g).length, 1);
});

test('admin navigation links provider details to sources and keeps all admin destinations', () => {
  const html = render(AppSidebar, { ...props, admin: true, routeKey: 'provider' });
  for (const path of ['users', 'providers', 'backups']) {
    assert.ok(html.includes('href="/admin/' + path + '"'), path);
  }
  assert.match(html, /href="\/admin\/providers" aria-current="page"/);
  assert.equal(html.match(/aria-current=/g).length, 1);
});

test('phone shortcuts preserve queue activity and the menu trigger', () => {
  const html = render(AppMobileMenu, { ...props, routeKey: 'queue' });
  assert.match(html, /href="\/queue" aria-current="page"/);
  assert.match(html, /class="count">3</);
  assert.match(html, /aria-label="打开菜单" aria-expanded="false" aria-haspopup="dialog"/);
  assert.doesNotMatch(render(AppMobileMenu, { ...props, queueCount: 0 }), /class="count"/);
});

test('segmented controls remain a native radio group with a disabled choice', () => {
  const html = render(Segmented, {
    label: '范围',
    value: 'one',
    options: [
      { label: '一章', value: 'one', count: 2 },
      { label: '选中的节', value: 'some', disabled: true, title: '请先选择' },
    ],
    onChange() {},
  });
  assert.match(html, /role="radiogroup" aria-label="范围"/);
  assert.equal(html.match(/type="radio"/g).length, 2);
  assert.equal(html.match(/checked=""/g).length, 1);
  assert.match(html, /title="请先选择"/);
  assert.match(html, /disabled=""/);
});

test('a book uses one print in all sizes and an uploaded cover takes precedence', () => {
  const title = '海上的灯塔';
  const tone = (options) => render(BookCover, { title, ...options }).match(/cover-tone-\d+/)?.[0];
  assert.ok(tone({}));
  assert.equal(tone({ compact: true }), tone({ variant: 'shelf' }));
  const custom = render(BookCover, { title, src: '/cover.webp' });
  assert.match(custom, /<img class="cover-custom" src="\/cover.webp"/);
  assert.doesNotMatch(custom, /cover-title/);
});

test('settings shortcuts are grouped by admin task', () => {
  const expected = {
    providers: ['synthesis', 'recognition', 'pronunciation', 'captions'],
    provider: ['connection', 'presets', 'catalog'],
  };
  for (const [page, ids] of Object.entries(expected)) {
    const links = render(SectionLinks, { page });
    assert.deepEqual(
      [...links.matchAll(/aria-controls="([^"]+)"/g)].map((match) => match[1]),
      ids,
    );
  }
});
