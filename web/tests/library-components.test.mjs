import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
register('./tsx-hooks.mjs',import.meta.url);
const {ResumeCardContent}=await import('../src/features/library/ResumeCardContent.tsx');
const {BookCard}=await import('../src/features/library/BookCard.tsx');
const base={book_id:'b',book_title:'书名',chapter_id:'c',chapter_title:'章名',section_id:'s',section_title:'节名',cover_url:null,updated_at_ms:1};
const render=(component,props)=>renderToStaticMarkup(React.createElement(component,props));
test('ResumeCard renders read and listen actions and no markup without progress',()=>{
 assert.equal(render(ResumeCardContent,{r:null}),'');
 const read=render(ResumeCardContent,{r:{...base,kind:'read',read:{revision_id:'r',char_offset:2,section_chars:10},listen:null}});
 assert.match(read,/继续阅读/);assert.match(read,/本节读到 20%/);assert.match(read,/\/books\/b\/chapters\/c\/sections\/s\?revision=r&amp;offset=2/);assert.doesNotMatch(read,/继续收听/);
 const listen=render(ResumeCardContent,{r:{...base,kind:'listen',read:null,listen:{rendition_id:'a',position_ms:2000,duration_ms:10000}}});
 assert.match(listen,/继续收听/);assert.match(listen,/0:02 \/ 0:10/);assert.match(listen,/<button/);assert.doesNotMatch(listen,/继续阅读/);
});
test('real shelf card contains book title/author, cover status and a single link without row metadata or listening action',()=>{
 const item={id:'b',title:'完整书名',author:'作者',cover_url:null,chapter_count:12,section_count:321,char_count:9876,updated_at_ms:1,has_listening:true,read_ratio:0.5};
 const html=render(BookCard,{item});
 assert.match(html,/<b>完整书名<\/b>/);assert.match(html,/<small>作者<\/small>/);assert.match(html,/有收听进度/);assert.match(html,/阅读进度 50%/);assert.equal((html.match(/<a /g)||[]).length,1);assert.doesNotMatch(html,/<button|321|9876|继续收听|12 章/);
 assert.match(render(BookCard,{item:{...item,author:'',has_listening:false,read_ratio:null}}),/未填写作者/);
});

test('list view adds catalog counts while keeping one link and progress',()=>{
 const item={id:'b',title:'书名',author:'作者',cover_url:null,chapter_count:2,section_count:6,char_count:12345,has_listening:true,read_ratio:0.25};
 const html=render(BookCard,{item,list:true});
 assert.match(html,/2 章 · 6 节 · 12,345 字/);
 assert.match(html,/阅读进度 25%/);
 assert.match(html,/有收听进度/);
 assert.equal((html.match(/<a /g)||[]).length,1);
});

test('hidden view and sorting controls transfer focus only within the active library group', async () => {
  const { recoverLibraryFocus } = await import('../src/pages/library/libraryFocus.ts');
  for (const [from, to] of [
    ['.view-switch', '.view-switch [aria-pressed="false"]'],
    ['.ts-segmented', '.mobile-sort select'],
    ['.mobile-sort', '.library-list-heading input:checked'],
    ['.resume-slot', '.library-list-heading h2, .library-empty h1'],
  ]) {
    let visible = true;
    const active = { closest: selector => selector === from, getClientRects: () => visible ? [{}] : [] };
    const target = {
      getClientRects: () => [{}], matches: () => false,
      focus() { document.activeElement = this; }, scrollIntoView() {},
    };
    const shelf = {
      contains: node => node === active,
      querySelectorAll(selector) { assert.equal(selector, to); return [active, target]; },
    };
    globalThis.document = { activeElement: active };
    recoverLibraryFocus(shelf, null);
    assert.equal(document.activeElement, active);
    visible = false;
    const other = document.activeElement = {};
    recoverLibraryFocus(shelf, null);
    assert.equal(document.activeElement, other);
    document.activeElement = active;
    recoverLibraryFocus(shelf, null);
    assert.equal(document.activeElement, target);
  }
});
