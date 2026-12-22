import { test } from 'node:test';
import assert from 'node:assert/strict';
import { register } from 'node:module';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

register('./tsx-hooks.mjs', import.meta.url);
const { MobileTabs } = await import('../src/ui/AppSidebar.tsx');

test('mobile navigation exposes all four destinations and announces the active queue count', () => {
  const html = renderToStaticMarkup(
    React.createElement(MobileTabs, {
      admin: false,
      routeKey: 'queue',
      queueCount: 3,
      displayName: '测试账号',
      logout: () => {},
    }),
  );
  assert.deepEqual(
    [...html.matchAll(/href="([^"]+)"/g)].map((match) => match[1]),
    ['/library', '/bookmarks', '/voices', '/queue'],
  );
  assert.match(html, /href="\/queue" aria-label="生成队列，3 个任务" aria-current="page"/);
  assert.match(html, /aria-haspopup="dialog" aria-expanded="false"/);
  assert.doesNotMatch(html, /\/admin\//);
});

test('an open mobile sheet retains commands through both layouts and obeys current permissions', async () => {
  const {create} = await import('react-test-renderer');
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  const desktop = new EventTarget();
  globalThis.window = Object.assign(new EventTarget(), {matchMedia: () => desktop});
  globalThis.document = {};
  const render = (orbit, admin = false, detail = false) => React.createElement(MobileTabs, {
    routeKey:'book', orbit, admin, header:detail ? null : undefined,
    queueCount:1, displayName:'A', logout() {},
  });
  let tree;
  await React.act(() => { tree = create(render(true, true)); });
  const trigger = () => tree.root.findByProps({'aria-haspopup':'dialog'});
  await React.act(() => trigger().props.onClick());
  const sheet = tree.root.findByType('dialog');
  const link = href => sheet.findByProps({href});
  const settings = link('/settings');
  assert.ok(link('/admin/users'));
  await React.act(() => tree.update(render(false, false, true)));
  assert.equal(sheet.findAll(node => node.props.href?.startsWith('/admin/')).length, 0);
  const library = link('/library');
  for (const orbit of [true,false,true]) {
    await React.act(() => tree.update(render(orbit)));
    assert.equal(trigger().props['aria-expanded'], true);
    assert.equal(tree.root.findByType('dialog'), sheet);
    assert.equal(link('/settings'), settings);
    assert.equal(link('/library'), library);
    assert.ok(link('/voices'));
  }
  // Browser back and programmatic visits dismiss the sheet without remounting the menu.
  await React.act(() => { window.dispatchEvent(new Event('taleshelf:navigation-commit')); });
  assert.equal(trigger().props['aria-expanded'], false);
  const original = trigger();
  await React.act(() => { tree.update(render(false)); });
  await React.act(() => trigger().props.onClick());
  assert.equal(trigger(), original);
  desktop.matches = true;
  await React.act(() => desktop.dispatchEvent(new Event('change')));
  assert.equal(trigger().props['aria-expanded'], false);
  await React.act(() => tree.unmount());
});
