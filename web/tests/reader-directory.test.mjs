import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import { register } from 'node:module';
import React from 'react';
import { act, create } from 'react-test-renderer';

register('./tsx-hooks.mjs', import.meta.url);
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
const { ReaderDirectory } = await import('../src/pages/section/ReaderDirectory.tsx');

function directory() {
  return {
    id: 'book', title: '目录测试',
    chapters: ['a', 'b', 'c'].map(id => ({
      id, title: '章 ' + id,
      sections: [1, 2, 3].map(n => ({id: id + n, title: id + n, audio: {state:'none'}})),
    })),
  };
}

test('fresh directory responses only re-render changed rows and preserve expanded chapters', async () => {
  const render = (id, book = directory(), audio) => React.createElement(ReaderDirectory, {
    book, chapterId: id[0], sectionId: id, audio, mobile: false,
  });
  let tree;
  await act(() => { tree = create(render('a1')); });
  try {
    const chapter = index => tree.root.findAllByType('button')[index];
    const links = () => tree.root.findAllByType('a');
    const active = () => links().filter(row => row.props['aria-current'] === 'page');
    assert.equal(links().length, 3);
    await act(() => chapter(1).props.onClick());
    const [first, second, third, fourth, fifth] = links();
    const unchanged = [third.props, fifth.props];
    assert.deepEqual(active(), [first]);
    // Each request returns a new object graph, even for unchanged chapters.
    const book = directory();
    book.chapters[1].sections[0].title = '新标题';
    await act(() => tree.update(render('a2', book, 'running')));
    assert.deepEqual(active(), [second]);
    assert.equal(second.findByProps({role:'img'}).props['aria-label'], '正在生成');
    assert.equal(fourth.findAllByType('span')[0].children[0], '新标题');
    assert.equal(links().length, 6);
    // Comparing the rendered anchor props also detects renders that kept the same DOM nodes.
    assert.equal(links()[2].props, unchanged[0]);
    assert.equal(links()[4].props, unchanged[1]);
    await act(() => tree.update(render('c1')));
    assert.equal(links().length, 9);
    assert.equal(active()[0].props.href, '/books/book/chapters/c/sections/c1');
    assert.equal(second.findByProps({role:'img'}).props['aria-label'], '还没有音频');
    await act(() => chapter(2).props.onClick());
    assert.equal(links().length, 6);
    await act(() => tree.update(render('c2')));
    assert.equal(active()[0].props.href, '/books/book/chapters/c/sections/c2');
  } finally {
    await act(() => tree.unmount());
  }
});

test('both mobile readers expose one shared directory, separate from ancestor navigation',()=>{
  const read = path=>readFileSync(new URL('../src/'+path,import.meta.url),'utf8');
  const page=read('pages/section/SectionPage.tsx');
  assert.equal(page.match(/className="mobile-contents"/g)?.length,1);
  assert.match(page,/aria-label="目录" aria-haspopup="dialog" aria-expanded=\{contentsOpen\}/);
  assert.match(page,/className="contents-sheet"[\s\S]*?\{contents\}/);
  assert.match(read('ui/Breadcrumbs.tsx'),/aria-label="上级导航"/);
  const css=read('mobile.css');
  assert.match(css,/orbit-glass"\]\) \.reader-shell \.reader-controls \.mobile-contents\s*\{\s*display:inline-flex/);
});
