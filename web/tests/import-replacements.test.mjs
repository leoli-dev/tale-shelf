import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {act, create} from 'react-test-renderer';
import {ApiError} from '../src/api/client.ts';
import {previewPaste, folderReplacements, confirmationFields} from '../src/features/import/replacements.ts';
import {importFile} from '../src/features/import/types.ts';
import {saveSections} from '../src/features/import/save-sections.ts';
import {uploadRunner} from '../src/features/import/upload-runner.ts';

register('./tsx-hooks.mjs', import.meta.url);
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
globalThis.location = new URL('https://localhost/import/synthetic');
globalThis.document = {activeElement: null, body: null};
const {ImportReview} = await import('../src/pages/import/ImportReview.tsx');
const {AddSection} = await import('../src/pages/import/AddSection.tsx');
const renderText = node => typeof node === 'string' ? node : (node?.children ?? []).map(renderText).join('');
const button = (tree, name) => tree.root.findAllByType('button').find(n => renderText(n) === name);
async function click(tree, name) {
  const b = button(tree, name);
  assert.ok(b, name);
  assert.ok(!b.props.disabled);
  await act(async () => b.props.onClick());
}
const raw = '\uFEFF甲[乙]\r\n😀<|词|><|>\u0007丙\t丁';
const clean = '甲【乙】\n😀<｜词｜><｜> 丙\t丁';

test('local paste preview preserves offsets, literal pipes and original input', () => {
  assert.deepEqual(previewPaste(raw), {text: clean, sourceText: raw, factory_replacement_count: 6});
  assert.equal(previewPaste(clean).factory_replacement_count, 0);
  assert.equal(previewPaste('A|B < C > D 【甲】［乙］\t\n').factory_replacement_count, 0);
  assert.equal(previewPaste(']<||>[').text, '】<｜｜>【');
  for (let i = 0; i < 32; i++) {
    const value = previewPaste('甲' + String.fromCharCode(i) + '乙');
    assert.equal(value.factory_replacement_count, [9, 10, 13].includes(i) ? 0 : 1);
  }
  assert.throws(() => previewPaste('😀'.repeat(500001)), /五十万/);
});

test('multiple TXT uploads wait for one confirmation and submit original files with per-file counts', async () => {
  const sent = [];
  const items = ['普通', '甲[乙]', '甲<|>'].map((source, i) => ({
    ...previewPaste(source), file: new File([source], i + '.txt'), encoding: 'utf-8', title: String(i),
  }));
  const api = {requestWithMeta: async (_, options) => {
    sent.push(options.body);
    return {body: {id: 's', chapter_id: 'c', version: 1}, etag: '"' + (sent.length + 1) + '"'};
  }};
  const save = confirmed => saveSections(api, 'c', items, 1, {saved: 0, locked: false}, () => true, () => {}, confirmed);
  await assert.rejects(save(false), /先确认/);
  assert.equal(sent.length, 0);
  await save(true);
  assert.deepEqual(sent.map(f => f.get('confirmed_factory_replacements')), [null, '2', '1']);
  assert.equal(await sent[1].get('file').text(), '甲[乙]');
});

const file = (idx, count = 0) => ({
  idx, chapter_idx: 0, position: idx, rel_path: idx + '.txt', title: '节' + idx,
  byte_size: 12, sha256: 'a'.repeat(64), status: 'ready', encoding: 'utf-8',
  char_count: 7, error_code: null, candidates: [], factory_replacement_count: count,
});
test('folder confirmation contains only ordered affected files, rejects invalid counts', () => {
  const changed = folderReplacements([file(2, 3), file(1), file(0, 2)].map(importFile));
  assert.deepEqual(confirmationFields(changed), {confirmed_factory_replacements: [
    {idx: 0, encoding: 'utf-8', count: 2}, {idx: 2, encoding: 'utf-8', count: 3},
  ]});
  assert.deepEqual(confirmationFields([]), {});
  for (const invalid of [null, -1, 1.5, '2', 8]) assert.throws(() => importFile(file(0, invalid)), /数量/);
});

async function mount(t, Component, api, params) {
  uploadRunner.configure(api, 'synthetic');
  let tree;
  await act(async () => {tree = create(React.createElement(Component, {api, params}));});
  t.after(async () => {
    await act(async () => tree.unmount());
    uploadRunner.reset();
  });
  return tree;
}

test('pasted text remains editable after cancel, then saves the exact reviewed source', async t => {
  globalThis.location = new URL('https://localhost/books/b/chapters/c/add?mode=paste');
  const posted = [];
  const tree = await mount(t, AddSection, {
    request: async () => ({title: '书', chapters: [{id: 'c', title: '章', version: 1}]}),
    requestWithMeta: async (_, options) => {
      posted.push(JSON.parse(options.body));
      return {body: {id: 's', chapter_id: 'c', version: 1}, etag: '"2"'};
    },
  }, {bookId: 'b', chapterId: 'c'});
  await act(async () => {
    tree.root.findByProps({type: 'text'}).props.onChange({target: {value: '节[一]'}});
    tree.root.findByType('textarea').props.onChange({target: {value: raw}});
  });
  await click(tree, '预览这一节');
  assert.equal(renderText(tree.root.findByType('blockquote')), clean);
  await click(tree, '核对符号替换');
  await click(tree, '返回检查');
  await click(tree, '返回修改');
  assert.equal(tree.root.findByType('textarea').props.value, raw);
  assert.equal(posted.length, 0);
  await click(tree, '预览这一节');
  await click(tree, '核对符号替换');
  await click(tree, '确认替换并导入');
  assert.deepEqual(posted, [{title: '节[一]', text: raw, confirmed_factory_replacements: 6}]);
});

test('clean folders save directly and a stale review is refreshed before asking again', async t => {
  globalThis.location = new URL('https://localhost/import/synthetic');
  const posted = [];
  const tree = await mount(t, ImportReview, {request: async (path, options) => {
    if (path === '/imports/{id}') return {
      id: 'synthetic', status: 'uploading', book_title: '书', book_author: '', target_book_id: null,
      committed_book_id: null, created_at_ms: 1, chapters: [{idx: 0, title: '章'}],
      counts: {ready: 1, failed: 0, pending: 0, needs_encoding: 0},
      files: [file(0, posted.length * 2)],
    };
    assert.equal(path, '/imports/{id}/commit');
    posted.push(JSON.parse(options.body));
    if (posted.length < 3) throw new ApiError('http', '请重新核对', 422, 'IMPORT_REPLACEMENTS_UNCONFIRMED');
    return {id: 'book'};
  }}, {id: 'synthetic'});
  await click(tree, '完成导入');
  assert.deepEqual(posted, [{skip_failed: false}]);
  for (const count of [2, 4]) {
    assert.equal(tree.root.findAllByType('dialog').length, 0);
    await click(tree, '完成导入');
    assert.ok(renderText(tree.root.findByType('dialog')).includes(count + ' 处'));
    await click(tree, '确认替换并导入');
    assert.deepEqual(posted.at(-1).confirmed_factory_replacements, [{idx: 0, encoding: 'utf-8', count}]);
  }
  assert.equal(posted.length, 3);
});

for (const skip of [false, true]) {
  test('folder review guards the ' + (skip ? 'skip' : 'complete') + ' action until explicit confirmation', async t => {
    globalThis.location = new URL('https://localhost/import/synthetic');
    const posted = [];
    const batch = {
      id: 'synthetic', status: 'uploading', book_title: '书', book_author: '', target_book_id: null,
      committed_book_id: null, created_at_ms: 1, chapters: [{idx: 0, title: '章'}],
      counts: {ready: 2, failed: Number(skip), pending: 0, needs_encoding: 0},
      files: [file(0), file(1, 2), ...(skip ? [{...file(2), status: 'failed'}] : [])],
    };
    const tree = await mount(t, ImportReview, {request: async (path, options) => {
      if (path === '/imports/{id}') return batch;
      assert.equal(path, '/imports/{id}/commit');
      posted.push(JSON.parse(options.body));
      return {id: 'book'};
    }}, {id: 'synthetic'});
    const label = skip ? '跳过未就绪的文件' : '完成导入';
    await click(tree, label);
    const dialog = renderText(tree.root.findByType('dialog'));
    assert.match(dialog, /1 节正文中有 2 处/);
    assert.match(dialog, /1\.txt/);
    assert.doesNotMatch(dialog, /0\.txt/);
    if (skip) assert.match(dialog, /跳过 1 个/);
    await click(tree, '返回检查');
    assert.equal(posted.length, 0);
    await click(tree, label);
    await click(tree, '确认替换并导入');
    assert.deepEqual(posted, [{skip_failed: skip, confirmed_factory_replacements: [{idx: 1, encoding: 'utf-8', count: 2}]}]);
  });
}
