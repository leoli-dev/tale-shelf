import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { register } from 'node:module';
import React from 'react';
import { create, act } from 'react-test-renderer';

globalThis.IS_REACT_ACT_ENVIRONMENT = true;
register('./tsx-hooks.mjs', import.meta.url);

const { installNavigation, navigate, navigationVisit } = await import(
  '../src/features/navigation/navigation.ts'
);
const {
  clearReadAlongLocate,
  currentReadAlongLocate,
  navigateToPlayerSection,
  preserveReadAlongLocate,
  resetReadAlongLocate,
} = await import('../src/features/reading/read-along-locate.ts');
const { PlayerProvider, usePlayer } = await import(
  '../src/features/player/PlayerProvider.tsx'
);
const { PreferencesProvider, usePreferences } = await import(
  '../src/features/reading/PreferencesProvider.tsx'
);
const { ReadAlong } = await import('../src/features/reading/ReadAlong.tsx');
const { useReadingPosition } = await import('../src/features/reading/ReaderTools.tsx');
const { PlayerFull } = await import('../src/features/player/PlayerFull.tsx');
const { SectionPage } = await import('../src/pages/section/SectionPage.tsx');
const { TrailProvider } = await import('../src/features/navigation/TrailProvider.tsx');

class MockBrowser extends EventTarget {
  constructor(initial = 'https://synthetic/library') {
    super();
    this.location = new URL(initial);
    this.scrollY = 0;
    this.scrollCalls = [];
    this.document = new EventTarget();
    this.document.activeElement = null;
    this.document.querySelector = () => null;
    this.document.getElementById = () => null;
    this.scrollTo = (x, y) => {
      if (typeof x === 'object' && x) {
        this.scrollY = x.top ?? 0;
        this.scrollCalls.push(x);
      } else {
        this.scrollY = y ?? 0;
        this.scrollCalls.push({ x, y });
      }
    };
    this.requestAnimationFrame = () => 0;
    const entries = [{ url: this.location.href, state: null }];
    let at = 0;
    const owner = this;
    this.history = {
      get length() {
        return entries.length;
      },
      get state() {
        return entries[at].state;
      },
      scrollRestoration: 'auto',
      replaceState(state, _, url) {
        entries[at] = { state, url: new URL(url, owner.location).href };
        owner.location = new URL(entries[at].url);
      },
      pushState(state, _, url) {
        entries.splice(++at);
        entries.push({ state, url: new URL(url, owner.location).href });
        owner.location = new URL(entries[at].url);
      },
      go(delta) {
        setImmediate(() => {
          if (at + delta < 0 || at + delta >= entries.length) return;
          at += delta;
          owner.location = new URL(entries[at].url);
          owner.dispatchEvent(new Event('popstate'));
        });
      },
    };
  }
}

const flush = async () => {
  await new Promise(setImmediate);
  await new Promise(setImmediate);
};

test('FE-20 defines high-contrast read-along tokens in both styles and themes and zero-reflow paragraph cues', () => {
  const tokens = readFileSync(new URL('../src/theme/tokens.css', import.meta.url), 'utf8');
  for (const style of ['reading-room', 'orbit-glass']) {
    const rules = [...tokens.matchAll(/([^{}]+)\{([^{}]+)\}/g)].filter(([, sel]) =>
      sel.includes(style),
    );
    for (const dark of [false, true]) {
      const decls = rules
        .filter(([, sel]) => sel.includes('data-theme="dark"') === dark)
        .map((r) => r[2])
        .join('');
      for (const token of [
        'read-along-word-bg',
        'read-along-word-ink',
        'read-along-paragraph-bg',
        'read-along-paragraph-paused-bg',
      ]) {
        assert.match(decls, new RegExp(`--${token}:`), `${style} dark=${dark} missing --${token}`);
      }
    }
  }
  const readAlongCss = readFileSync(
    new URL('../src/features/reading/ReadAlong.css', import.meta.url),
    'utf8',
  );
  const highlightRule = readAlongCss.split('::highlight(taleshelf-current)')[1].split('}')[0];
  assert.match(highlightRule, /background-color:\s*var\(--read-along-word-bg\)/);
  assert.match(highlightRule, /color:\s*var\(--read-along-word-ink\)/);
  assert.match(readAlongCss, /\.rl-body p:is\(\.rl-block, \[data-rl-current="true"\]\)/);
  assert.match(readAlongCss, /background:\s*var\(--read-along-paragraph-bg\)/);
  assert.match(readAlongCss, /:not\(\.tapped\):not\(\.bookmark-flash\)/);
  const activeParagraphRule = readAlongCss
    .split('.rl-body p:is(.rl-block, [data-rl-current="true"]) {')[1]
    .split('}')[0];
  assert.doesNotMatch(activeParagraphRule, /\b(padding|margin|border-width|font-size|line-height)\s*:/);

  const bookmarksCss = readFileSync(
    new URL('../src/features/reading/SectionBookmarks.css', import.meta.url),
    'utf8',
  );
  assert.match(bookmarksCss, /\[data-rl-current="true"\]\)\[data-has-bookmark=true\]::after/);
  const toolsCss = readFileSync(
    new URL('../src/features/reading/ReaderTools.css', import.meta.url),
    'utf8',
  );
  assert.match(toolsCss, /\.reading-paragraph\[data-rl-current="true"\]/);
});

test('FE-21 readAlongJump bypasses same-URL short-circuit without duplicating history, skips cross-page restore, and respects dirty guard', async () => {
  const win = new MockBrowser('https://synthetic/library');
  const frames = [];
  let mainFocus = 0;
  const main = {
    scrollTop: 0,
    focus() {
      mainFocus++;
    },
  };
  win.document.querySelector = () => main;
  win.document.getElementById = () => main;
  win.requestAnimationFrame = (cb) => {
    frames.push(cb);
    return frames.length;
  };
  const stop = installNavigation(win, () => {});
  try {
    resetReadAlongLocate();
    win.scrollY = 480;
    const target = {
      bookId: 'b1',
      chapterId: 'c2',
      sectionId: 's9',
      renditionId: 'r1',
    };
    const res1 = navigateToPlayerSection(target, undefined, win.location);
    assert.equal(res1, 'committed');
    assert.equal(win.location.pathname, '/books/b1/chapters/c2/sections/s9');
    assert.equal(win.history.length, 2);
    assert.equal(win.scrollY, 480, 'cross-page readAlongJump keeps outgoing scrollY until after unmount');
    const req1 = currentReadAlongLocate();
    assert.ok(req1);
    assert.equal(req1.crossPage, true);
    assert.equal(req1.visitId, navigationVisit().id);
    // Running the navigation rAF resets stale document scroll to 0 without running restore() or stealing focus to #main.
    frames.splice(0).forEach((f) => f());
    assert.equal(win.scrollY, 0, 'cross-page readAlongJump resets stale document scroll on navigation rAF');
    assert.equal(mainFocus, 0);

    // Same-URL locate does NOT add a history entry and does NOT reset scroll to 0.
    clearReadAlongLocate(req1.id);
    win.scrollY = 920;
    const beforeVisit = navigationVisit().id;
    const res2 = navigateToPlayerSection(target, undefined, win.location);
    assert.equal(res2, 'committed');
    assert.equal(win.history.length, 2, 'same-URL locate must not duplicate history');
    assert.equal(win.scrollY, 920, 'same-URL locate must not jump to 0');
    const req2 = currentReadAlongLocate();
    assert.ok(req2);
    assert.equal(req2.crossPage, false);
    assert.equal(req2.visitId, beforeVisit + 1);
    frames.splice(0).forEach((f) => f());
    assert.equal(mainFocus, 0);

    // Dirty draft guard blocks until confirmed; cancel leaves no pending locate.
    clearReadAlongLocate(req2.id);
    let tx = null;
    const guard = (e) => {
      e.preventDefault();
      tx = e.detail;
    };
    win.addEventListener('taleshelf:before-navigate', guard);
    const res3 = navigateToPlayerSection(target, undefined, win.location);
    assert.equal(res3, 'deferred');
    assert.equal(currentReadAlongLocate(), null);
    tx.cancel();
    assert.equal(currentReadAlongLocate(), null);

    // Delayed confirm re-checks live player state: track/rendition switch cancels stale locate.
    let liveState = {
      phase: 'playing',
      error: '',
      queue: [{ id: 's9', title: '九', chapterId: 'c2' }],
      index: 0,
      rendition: { id: 'r1' },
    };
    navigateToPlayerSection(target, () => liveState, win.location);
    liveState = { ...liveState, rendition: { id: 'r2' } };
    tx.proceed();
    assert.equal(currentReadAlongLocate(), null, 'rendition switch before confirm must not arm stale locate');

    // Confirm while live state still matches arms locate cleanly.
    liveState = { ...liveState, rendition: { id: 'r1' } };
    navigateToPlayerSection(target, () => liveState, win.location);
    tx.proceed();
    assert.equal(currentReadAlongLocate()?.renditionId, 'r1');

    // Canonical chapter redirect preserves locate visitId for the same section only.
    const prevVisit = currentReadAlongLocate().visitId;
    preserveReadAlongLocate(prevVisit, prevVisit + 1, 'other-section');
    assert.equal(currentReadAlongLocate().visitId, prevVisit);
    preserveReadAlongLocate(prevVisit, prevVisit + 1, 's9');
    assert.equal(currentReadAlongLocate().visitId, prevVisit + 1);

    // waiting_next (renditionId: null) returns same-noop on same URL and navigates normally cross-page.
    win.removeEventListener('taleshelf:before-navigate', guard);
    clearReadAlongLocate();
    assert.equal(
      navigateToPlayerSection({ ...target, renditionId: null }, undefined, win.location),
      'same-noop',
    );
    assert.equal(
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c3', sectionId: 's10', renditionId: null },
        undefined,
        win.location,
      ),
      'committed',
    );
    assert.equal(win.location.pathname, '/books/b1/chapters/c3/sections/s10');
    assert.equal(currentReadAlongLocate(), null);

    // Browser Back (POP) still restores original /library scroll view.
    win.history.go(-2);
    await flush();
    frames.splice(0).forEach((f) => f());
    assert.equal(win.location.pathname, '/library');
    assert.equal(win.scrollY, 480);
  } finally {
    resetReadAlongLocate();
    stop();
  }
});

function setupDomEnv() {
  const prev = {
    window: globalThis.window,
    document: globalThis.document,
    location: globalThis.location,
    localStorage: globalThis.localStorage,
    matchMedia: globalThis.matchMedia,
    getComputedStyle: globalThis.getComputedStyle,
    ResizeObserver: globalThis.ResizeObserver,
    MutationObserver: globalThis.MutationObserver,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    CSS: globalThis.CSS,
    Highlight: globalThis.Highlight,
    HTMLElement: globalThis.HTMLElement,
    Element: globalThis.Element,
  };
  class MockElement {}
  class MockHTMLElement extends MockElement {}
  globalThis.Element = MockElement;
  globalThis.HTMLElement = MockHTMLElement;
  const win = new MockBrowser('https://synthetic/books/b1/chapters/c2/sections/s9');
  const storage = new Map();
  const ls = {
    getItem: (k) => (storage.has(k) ? storage.get(k) : null),
    setItem: (k, v) => storage.set(k, String(v)),
    removeItem: (k) => storage.delete(k),
    _map: storage,
  };
  const frames = new Map();
  let nextFrame = 1;
  const raf = (fn) => {
    const id = nextFrame++;
    frames.set(id, fn);
    return id;
  };
  const caf = (id) => frames.delete(id);
  const runFrames = () => {
    const pending = [...frames.entries()];
    frames.clear();
    for (const [, fn] of pending) fn();
  };
  const doc = win.document;
  doc.documentElement = {
    style: {
      values: new Map(),
      getPropertyValue(k) {
        return this.values.get(k) ?? '';
      },
      setProperty(k, v) {
        this.values.set(k, v);
      },
      removeProperty(k) {
        this.values.delete(k);
      },
    },
    dataset: { siteStyle: 'reading-room', theme: 'light' },
    scrollHeight: 2000,
  };
  doc.body = {};
  doc.hidden = false;
  doc.visibilityState = 'visible';
  doc.fonts = new EventTarget();
  globalThis.window = win;
  globalThis.document = doc;
  Object.defineProperty(globalThis, 'location', {
    configurable: true,
    enumerable: true,
    get: () => win.location,
    set: (v) => {
      win.location = v;
    },
  });
  globalThis.localStorage = ls;
  globalThis.matchMedia = () => ({
    matches: false,
    addEventListener() {},
    removeEventListener() {},
  });
  globalThis.getComputedStyle = () => ({ overflowY: 'auto', bottom: '22px' });
  globalThis.ResizeObserver = class {
    observe() {}
    disconnect() {}
  };
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
  };
  globalThis.requestAnimationFrame = raf;
  globalThis.cancelAnimationFrame = caf;
  win.requestAnimationFrame = raf;
  return {
    win,
    doc,
    ls,
    runFrames,
    restore() {
      for (const [k, v] of Object.entries(prev)) {
        if (k === 'location') {
          delete globalThis.location;
          if (v !== undefined) globalThis.location = v;
          continue;
        }
        if (v === undefined) delete globalThis[k];
        else globalThis[k] = v;
      }
    },
  };
}

test('browsing another section offers its own paragraph cues without moving the playing track until activation', async () => {
  const env = setupDomEnv();
  env.win.getSelection = () => null;
  const sections = ['s8', 's9'].map(id => ({ id, title: id, version: 1, char_count: 5 }));
  const directory = { id: 'b1', title: '书', author: '', version: 1, cover_url: null,
    chapters: [{ id: 'c2', title: '章', version: 1, sections }] };
  const audioFor = id => ({
    section_id: id, current_revision_id: 'rev-' + id, selected_rendition_id: null,
    effective_rendition_id: 'audio-' + id, active_jobs: [],
    items: [{
      id: 'audio-' + id, revision_id: 'rev-' + id, is_current_revision: true, revision_number: 1,
      provider_label: '合成', model_display_name: '模型', voice_display_name: '声音', options: {},
      duration_ms: 60000, byte_size: 1000, created_at_ms: 1, file_url: '/api/v1/audio/audio-' + id + '/file',
    }],
  });
  const snapshot = {
    section: { id: 's9', book_id: 'b1', current_revision: { id: 'rev-s9', number: 1 } },
    body: { revision_id: 'rev-s9', text: '甲乙\n丙丁', char_count: 5 }, directory,
  };
  const reads = [], starts = [], writes = [];
  const api = {
    async request(path, options) {
      if (path === '/books/{id}') return directory;
      if (path === '/sections/{id}/audio') return audioFor(options.pathParams.id);
      if (path === '/playback/progress' && options.method === 'PUT') return writes.push(JSON.parse(options.body));
      if (path === '/playback/progress') return { items: [{
        rendition_id: options.query.rendition_ids, position_ms: 42000, duration_ms: 60000, completed: false, client_ts_ms: 1,
      }] };
      throw Error(path);
    },
    async requestWithMeta(path, options) {
      if (path === '/me/preferences') return { body: {
        theme: 'light', font_family: 'serif', font_size: 18, line_height: 1.8, reader_width: 'medium',
        style: 'reading-room', reader_background: 'theme', reader_text: 'theme', playback_rate: 1,
      }, etag: '"1"' };
      reads.push(options.pathParams.id);
      return {
        body: { version: 1, granularity: 'chunk', chunks: [
          { range: [0, 3], start: 0, end: 12.375 }, { range: [3, 5], start: 12.375, end: 60 },
        ] },
        headers: new Headers({ 'x-rendition-id': 'audio-s9', 'x-section-id': 's9',
          'x-revision-id': 'rev-s9', 'x-current-revision-id': 'rev-s9', 'x-alignment-status': 'done' }),
      };
    },
  };
  const media = Object.assign(new EventTarget(), {
    dataset: {}, duration: 60, currentTime: 0, paused: true, src: '',
    getAttribute() { return this.src; },
    removeAttribute() { this.src = ''; },
    load() { if (this.src && this.dataset.rendition === 'audio-s8') this.dispatchEvent(new Event('loadedmetadata')); },
    pause() { this.paused = true; },
    async play() { starts.push([this.dataset.rendition, this.currentTime]); this.paused = false; },
  });
  let player, tree;
  function Reader() {
    player = usePlayer();
    return React.createElement(ReadAlong, { api, snapshot, audio: audioFor('s9'),
      enabled: true, activeParagraph: 0, setActiveParagraph() {}, suspended: false });
  }
  try {
    await act(async () => {
      tree = create(React.createElement(PreferencesProvider, { api, actor: 'test' },
        React.createElement(PlayerProvider, { api }, React.createElement(Reader))),
      { createNodeMock: el => el.type === 'audio' ? media : null });
    });
    await act(async () => player.start('b1', 's8'));
    const paragraphs = () => tree.root.findAllByType('p').filter(p => p.props['data-start'] !== undefined);
    const target = { closest: () => null, isConnected: true };
    await act(async () => paragraphs()[1].props.onClick({ target, currentTarget: target, detail: 1 }));
    const pill = tree.root.findByProps({ className: 'rl-pill' });
    assert.ok(pill.children.includes('从所在块开头播放'));
    assert.deepEqual(reads, ['audio-s9']);
    assert.ok(paragraphs().every(p => !p.props.className.includes('rl-block')));
    assert.deepEqual(starts, [['audio-s8', 39]]);
    assert.equal(media.paused, false);
    assert.equal(writes.length, 0);
    await act(async () => pill.props.onClick());
    assert.equal(player.snapshot().phase, 'loading');
    assert.equal(starts.length, 1);
    await act(async () => media.dispatchEvent(new Event('loadedmetadata')));
    assert.deepEqual(starts, [['audio-s8', 39], ['audio-s9', 12.375]]);
    assert.deepEqual(reads, ['audio-s9'], 'loading the target keeps the same validated map');
    assert.equal(player.snapshot().phase, 'playing');
    assert.equal(writes.at(-1).rendition_id, 'audio-s9');
    assert.equal(writes.at(-1).position_ms, 12375);
    assert.ok(paragraphs()[1].props.className.includes('rl-block'));
    assert.equal(paragraphs()[1].props.tabIndex, 0);
  } finally {
    await act(async () => tree?.unmount());
    env.restore();
  }
});

test('read-along follows a completed section across chapters only after the next audio starts', async (t) => {
  const sections = ['s9', 's10', 's11'].map((id, i) => ({
    id, title: id, position: i === 2 ? 1 : 0, version: 1, char_count: 2, revision_number: 1,
    audio: { state: 'current', rendition_count: 1 },
  }));
  const directory = {
    id: 'b1', title: '书', author: '作者', version: 1, cover_url: null,
    chapters: [
      { id: 'c2', title: '二', version: 1, sections: sections.slice(0, 1) },
      { id: 'c3', title: '三', version: 1, sections: sections.slice(1) },
    ],
  };
  const neighbor = (i) => sections[i] ? {
    section_id: sections[i].id, title: sections[i].title, chapter_id: i ? 'c3' : 'c2',
  } : null;
  const api = {
    async request(path, options) {
      const id = options?.pathParams?.id;
      const i = sections.findIndex((s) => s.id === id);
      if (path === '/books/{id}') return directory;
      if (path === '/sections/{id}') return {
        ...sections[i], book_id: 'b1', book_title: '书', chapter_id: i ? 'c3' : 'c2',
        chapter_title: i ? '三' : '二', prev: neighbor(i - 1), next: neighbor(i + 1),
        current_revision: { id: 'rev-' + id, number: 1, char_count: 2 },
      };
      if (path === '/sections/{id}/text') return {
        revision_id: options.query.revision_id, number: 1, char_count: 2, text: '正文',
      };
      if (path === '/sections/{id}/audio') return {
        section_id: id, current_revision_id: 'rev-' + id, selected_rendition_id: null,
        effective_rendition_id: 'audio-' + id, active_jobs: [],
        items: [{
          id: 'audio-' + id, revision_id: 'rev-' + id, is_current_revision: true, revision_number: 1,
          voice_display_name: '声音', model_display_name: '模型', provider_label: '合成', options: {},
          duration_ms: 60000, byte_size: 1000, created_at_ms: 1, file_url: '/api/v1/audio/audio-' + id + '/file',
        }],
      };
      if (path === '/books/{id}/tts-defaults') return null;
      return { items: [], next_cursor: null };
    },
    async requestWithMeta(path) {
      if (path === '/audio/{id}/timings') return new Promise(() => {});
      return { body: {
        theme: 'light', font_family: 'serif', font_size: 18, line_height: 1.8, reader_width: 'medium',
        style: 'reading-room', reader_background: 'theme', reader_text: 'theme', playback_rate: 1,
      }, etag: '"1"' };
    },
  };
  for (const scenario of ['follow', 'disabled', 'historical', 'navigated away', 'browsing another section',
    'play rejected', 'manual next', 'sleep timer', 'missing audio', 'editing bookmark', 'automatic retry']) {
    await t.test(scenario, async () => {
      const env = setupDomEnv();
      const original = env.win.location.pathname;
      if (scenario === 'historical') env.win.history.replaceState(null, '', original + '?revision=old');
      env.ls.setItem('taleshelf:read-along', scenario === 'disabled' ? 'off' : 'on');
      let retried = false;
      const client = {
        ...api,
        async request(path, options) {
          if (scenario === 'automatic retry' && !retried && path === '/playback/progress' &&
              options?.query?.rendition_ids === 'audio-s10') {
            retried = true;
            const { ApiError } = await import('../src/api/client.ts');
            throw new ApiError('http', 'stale rendition', 404);
          }
          const result = await api.request(path, options);
          if (scenario === 'missing audio' && path === '/sections/{id}/audio' && options.pathParams.id === 's10')
            return { ...result, effective_rendition_id: null, items: [] };
          return result;
        },
      };
      let player, setRoute, release, tree;
      const media = Object.assign(new EventTarget(), {
        dataset: {}, duration: 60, currentTime: 0, paused: true, src: '', ended: false,
        getAttribute() { return this.src; },
        removeAttribute() { this.src = ''; },
        load() { if (this.src) this.dispatchEvent(new Event('loadedmetadata')); },
        pause() { this.paused = true; },
        async play() {
          this.paused = false;
          this.ended = false;
          this.dispatchEvent(new Event('play'));
          if (this.dataset.rendition === 'audio-s10') {
            await new Promise((resolve) => { release = resolve; });
            if (scenario === 'play rejected') throw Error('autoplay blocked');
          }
        },
      });
      function Reader() {
        player = usePlayer();
        const [route, set] = React.useState(env.win.location.pathname);
        setRoute = set;
        if (route === '/library') return null;
        const [, , bookId, , chapterId, , sectionId] = route.split('/');
        return React.createElement(SectionPage, { api: client, params: { bookId, chapterId, sectionId } });
      }
      const stop = installNavigation(env.win, () => setRoute(env.win.location.pathname));
      const end = () => {
        media.currentTime = media.duration;
        media.ended = media.paused = true;
        media.dispatchEvent(new Event('pause'));
        media.dispatchEvent(new Event('ended'));
      };
      try {
        await act(async () => {
          tree = create(React.createElement(PreferencesProvider, { api: client, actor: 'test' },
            React.createElement(PlayerProvider, { api: client }, React.createElement(Reader))),
          { createNodeMock: (el) => el.type === 'audio' ? media : null });
        });
        await act(async () => player.start('b1', 's9'));
        assert.equal(player.state.phase, 'playing');
        if (scenario === 'sleep timer') await act(async () => player.setSleep('end'));
        await act(async () => scenario === 'manual next' ? player.advance() : end());
        if (scenario === 'sleep timer' || scenario === 'missing audio') {
          assert.equal(player.state.phase, scenario === 'sleep timer' ? 'paused' : 'waiting_next');
          assert.equal(env.win.location.pathname, original);
          assert.equal(currentReadAlongLocate(), null);
          return;
        }
        assert.equal(media.dataset.rendition, 'audio-s10');
        assert.equal(env.win.location.pathname, original, 'a pending native play is not a handoff');
        if (scenario === 'navigated away') await act(async () => navigate('/library'));
        if (scenario === 'browsing another section') await act(async () => navigate('/books/b1/chapters/c3/sections/s11'));
        if (scenario === 'editing bookmark') env.doc.querySelector = (s) => s.startsWith('dialog[open]') ? {} : null;
        const beforeStart = env.win.location.href;
        await act(async () => release());
        if (scenario !== 'follow' && scenario !== 'automatic retry') {
          assert.equal(env.win.location.href, beforeStart);
          assert.equal(currentReadAlongLocate(), null);
          return;
        }
        if (scenario === 'automatic retry') assert.equal(retried, true);
        assert.equal(env.win.location.pathname, '/books/b1/chapters/c3/sections/s10');
        assert.equal(tree.root.findByProps({ id: 'main' }).props['data-reader-revision'], 'rev-s10');
        assert.equal(currentReadAlongLocate()?.renditionId, 'audio-s10');
        assert.equal(media.paused, false);
        await act(async () => end());
        assert.equal(env.win.location.pathname, '/books/b1/chapters/c3/sections/s11');
        assert.equal(currentReadAlongLocate()?.renditionId, 'audio-s11');
        await act(async () => end());
        assert.equal(player.state.phase, 'ended');
        assert.equal(env.win.history.length, 3, 'one navigation per successful handoff');
      } finally {
        await act(async () => tree?.unmount());
        resetReadAlongLocate();
        stop();
        env.restore();
      }
    });
  }
});

test('FE-21 PlayerDock and PlayerFull render real section links using queue chapter/section and keep cover expand independent', async () => {
  const env = setupDomEnv();
  const stopNav = installNavigation(env.win, () => {});
  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: 'rend-1' },
    src: 'https://synthetic/api/v1/audio/rend-1/file',
    currentSrc: 'https://synthetic/api/v1/audio/rend-1/file',
    currentTime: 12,
    duration: 120,
    paused: true,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {
      this.paused = true;
    },
    play: async () => {
      audioEl.paused = false;
    },
    load() {},
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute(name) {
      if (name === 'src') this.src = '';
    },
  });
  const bookData = {
    id: 'b1',
    title: '群星之海',
    author: '作者',
    version: 1,
    cover_url: null,
    chapters: [
      { id: 'c1', title: '第一章', version: 1, position: 0, sections: [] },
      {
        id: 'c2',
        title: '第二章',
        version: 1,
        position: 1,
        sections: [
          {
            id: 's9',
            title: '第九节 · 灯塔',
            position: 0,
            version: 1,
            char_count: 10,
            revision_number: 1,
            audio: { state: 'current', rendition_count: 1 },
          },
        ],
      },
    ],
  };
  const rendition = {
    id: 'rend-1',
    revision_id: 'rev-1',
    revision_number: 1,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 120000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: '/api/v1/audio/rend-1/file',
  };
  const api = {
    requestWithMeta: async () => ({
      body: {
        theme: 'light',
        font_family: 'serif',
        font_size: 18,
        line_height: 1.8,
        reader_width: 'medium',
        style: 'reading-room',
        reader_background: 'theme',
        reader_text: 'theme',
        playback_rate: 1,
      },
      etag: '"1"',
    }),
    request: async () => ({ items: [] }),
  };

  let player;
  function Probe() {
    player = usePlayer();
    return null;
  }

  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(
            PlayerProvider,
            { api },
            React.createElement(Probe),
          ),
        ),
        {
          createNodeMock(element) {
            if (element.type === 'audio') return audioEl;
            if (element.type === 'dialog') {
              return {
                open: false,
                showModal() {
                  this.open = true;
                },
                close() {
                  this.open = false;
                },
                querySelector: () => null,
                querySelectorAll: () => [],
                contains: () => false,
                focus() {},
                setAttribute() {},
                removeAttribute() {},
              };
            }
            return {
              getBoundingClientRect: () => ({ height: 64, top: 700, bottom: 764 }),
              parentElement: null,
              focus() {},
            };
          },
        },
      );
    });

    // Loading without book/track renders non-link fallback title (no broken anchor).
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'loading',
        book: null,
        queue: [],
        index: -1,
        rendition: null,
      };
      for (const l of player.listeners) l();
    });
    assert.equal(tree.root.findAllByProps({ className: 'title player-title-link' }).length, 0);

    // Paused with real book/track renders genuine <a> to queue's chapterId/sectionId & keeps cover expand button.
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'paused',
        book: bookData,
        queue: [{ id: 's9', title: '第九节 · 灯塔', chapterId: 'c2' }],
        index: 0,
        rendition,
        versions: [rendition],
        position: 12,
        duration: 120,
      };
      for (const l of player.listeners) l();
    });
    const dockLink = tree.root.findByProps({ className: 'title player-title-link' });
    assert.equal(dockLink.type, 'a');
    assert.equal(dockLink.props.href, '/books/b1/chapters/c2/sections/s9');
    assert.equal(dockLink.props['aria-label'], '前往正文：第九节 · 灯塔');
    const expandButtons = tree.root.findAllByProps({ 'aria-label': '展开播放器' });
    assert.ok(expandButtons.some((b) => b.props.className?.includes('player-expand')));
    assert.ok(expandButtons.every((b) => b.props.className !== 'title player-title-link'));

    // Open PlayerFull via cover expand button and verify full-player title link + close on click.
    const coverExpand = expandButtons.find((b) => b.props.className?.includes('player-expand'));
    await act(async () => {
      coverExpand.props.onClick();
    });
    const fullLink = tree.root.findByProps({ className: 'player-full-link' });
    assert.equal(fullLink.type, 'a');
    assert.equal(fullLink.props.href, '/books/b1/chapters/c2/sections/s9');
    assert.equal(fullLink.props['aria-label'], '前往正文：第九节 · 灯塔');

    // Clicking PlayerFull link navigates, arms locate, and closes the expanded sheet without seeking/reloading audio.
    let prevented = false;
    await act(async () => {
      fullLink.props.onClick({
        defaultPrevented: false,
        button: 0,
        metaKey: false,
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        preventDefault() {
          prevented = true;
        },
      });
    });
    assert.equal(prevented, true);
    assert.equal(tree.root.findAllByType(PlayerFull).length, 0, 'PlayerFull must close after title link activation');
    assert.equal(currentReadAlongLocate()?.sectionId, 's9');
    assert.equal(currentReadAlongLocate()?.renditionId, 'rend-1');
    assert.equal(audioEl.currentTime, 12, 'title link must not seek audio');
    assert.equal(audioEl.paused, true, 'title link must not change playback state');
  } finally {
    await act(async () => tree?.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-20 degrades words-only timings without CSS Highlight API to single-paragraph highlight, and FE-21 locates paused/ready with follow OFF without flipping preference', async () => {
  const env = setupDomEnv();
  const stopNav = installNavigation(env.win, () => {});
  // Explicitly remove CSS Custom Highlight API to exercise words-only fallback.
  globalThis.CSS = {};
  globalThis.Highlight = undefined;

  const text = '第一段内容。\n第二段内容。\n第三段内容。';
  const rendition = {
    id: 'rend-1',
    revision_id: 'rev-1',
    revision_number: 1,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 30000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: '/api/v1/audio/rend-1/file',
  };
  const audioData = {
    section_id: 's9',
    current_revision_id: 'rev-1',
    selected_rendition_id: null,
    effective_rendition_id: 'rend-1',
    items: [rendition],
    active_jobs: [],
  };
  const snapshot = {
    directory: { id: 'b1', title: '书', author: '作者', version: 1, cover_url: null, chapters: [] },
    section: {
      id: 's9',
      book_id: 'b1',
      book_title: '书',
      chapter_id: 'c2',
      chapter_title: '第二章',
      title: '第九节',
      position: 0,
      version: 1,
      char_count: Array.from(text).length,
      revision_number: 1,
      audio: { state: 'current', rendition_count: 1 },
      current_revision: { id: 'rev-1', number: 1, char_count: Array.from(text).length },
      prev: null,
      next: null,
    },
    body: { revision_id: 'rev-1', number: 1, char_count: Array.from(text).length, text },
  };
  const wordsOnlyPayload = {
    version: 1,
    granularity: 'word',
    chunks: [],
    words: [
      { range: [0, 6], start: 0, end: 5 },
      { range: [7, 13], start: 5, end: 15 },
      { range: [14, 20], start: 15, end: 30 },
    ],
  };
  const timingsHeaders = new Headers({
    'x-rendition-id': 'rend-1',
    'x-section-id': 's9',
    'x-revision-id': 'rev-1',
    'x-current-revision-id': 'rev-1',
    'x-alignment-status': 'done',
  });
  let timingReads = 0;
  const api = {
    requestWithMeta: async (path) => {
      if (path === '/audio/{id}/timings') {
        timingReads++;
        return { body: wordsOnlyPayload, headers: timingsHeaders };
      }
      return {
        body: {
          theme: 'light',
          font_family: 'serif',
          font_size: 18,
          line_height: 1.8,
          reader_width: 'medium',
          style: 'reading-room',
          reader_background: 'theme',
          reader_text: 'theme',
          playback_rate: 1,
        },
        etag: '"1"',
      };
    },
    request: async () => ({ items: [] }),
  };

  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: 'rend-1' },
    src: 'https://synthetic/api/v1/audio/rend-1/file',
    currentSrc: 'https://synthetic/api/v1/audio/rend-1/file',
    currentTime: 8,
    duration: 30,
    paused: true,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {},
    play: async () => {},
    load() {},
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute() {},
  });

  const scrolls = [];
  const mainEl = {
    scrollTop: 800,
    scrollHeight: 2000,
    clientHeight: 600,
    dataset: {},
    getBoundingClientRect: () => ({ top: 0, bottom: 600, height: 600 }),
    scrollTo: (opts) => {
      scrolls.push(opts);
      const max = Math.max(0, mainEl.scrollHeight - mainEl.clientHeight);
      mainEl.scrollTop = Math.max(0, Math.min(opts.top, max));
    },
    addEventListener() {},
    removeEventListener() {},
  };
  const focused = [];
  const pNodes = [0, 1, 2].map((i) => ({
    dataset: { start: String(i * 7) },
    isConnected: true,
    getBoundingClientRect: () => ({ top: 200 + i * 250, bottom: 260 + i * 250, height: 60 }),
    focus() {
      focused.push(i);
    },
  }));
  const rootDiv = {
    closest: (sel) => (sel === '.section-main' ? mainEl : null),
    querySelectorAll: (sel) => (sel === 'p[data-start]' ? pNodes : []),
    focus() {},
  };
  env.doc.querySelector = (sel) => {
    if (sel === 'audio:not([data-preview-audio])') return audioEl;
    if (sel === '.section-main') return mainEl;
    return null;
  };
  env.doc.getElementById = () => mainEl;

  let player;
  function Harness({ enabled, phase, revisionId = 'rev-1' }) {
    player = usePlayer();
    const curRendition = { ...rendition, revision_id: revisionId };
    return React.createElement(ReadAlong, {
      api,
      snapshot,
      enabled,
      audio: { ...audioData, items: [curRendition] },
      activeParagraph: 0,
      setActiveParagraph() {},
      suspended: false,
    });
  }

  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(
            PlayerProvider,
            { api },
            React.createElement(Harness, { enabled: true, phase: 'paused' }),
          ),
        ),
        {
          createNodeMock(el) {
            if (el.type === 'audio') return audioEl;
            if (el.type === 'div' && el.props.role === 'group') return rootDiv;
            return {
              getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
              getClientRects: () => [{ width: 10, height: 10 }],
              parentElement: null,
              contains: () => false,
              closest: () => null,
              matches: () => false,
              querySelector: () => null,
              querySelectorAll: () => [],
              scrollIntoView() {},
              focus() {},
            };
          },
        },
      );
    });
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'paused',
        book: snapshot.directory,
        queue: [{ id: 's9', title: '第九节', chapterId: 'c2' }],
        index: 0,
        rendition,
        versions: [rendition],
        position: 8,
        duration: 30,
      };
      for (const l of player.listeners) l();
    });
    await flush();

    // Words-only without CSS Highlight API highlights ONLY paragraph index 1 (not unavailable!).
    const renderedParagraphs = tree.root.findAllByType('p').filter((p) => p.props['data-start'] !== undefined);
    assert.equal(renderedParagraphs.length, 3);
    assert.equal(renderedParagraphs[0].props.className.includes('rl-block'), false);
    assert.equal(renderedParagraphs[1].props.className.includes('rl-block'), true);
    assert.equal(renderedParagraphs[2].props.className.includes('rl-block'), false);
    const statusNode = tree.root.findByProps({ className: 'rl-status' });
    const textOf = (n) =>
      typeof n === 'string' || typeof n === 'number'
        ? String(n)
        : Array.isArray(n)
          ? n.map(textOf).join('')
          : n && typeof n === 'object' && 'children' in n
            ? textOf(n.children)
            : '';
    assert.match(textOf(statusNode), /按段落定位/);

    // Now test FE-21 with follow OFF (enabled: false) in paused state:
    // locates paragraph 1 without flipping follow preference or rendering .rl-status / .rl-block.
    await act(async () => {
      tree.update(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(
            PlayerProvider,
            { api },
            React.createElement(Harness, { enabled: false, phase: 'paused' }),
          ),
        ),
      );
    });
    scrolls.length = 0;
    focused.length = 0;
    const readsBefore = timingReads;
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-1' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.ok(timingReads > readsBefore, 'follow-OFF locate fetches timings on demand');
    assert.equal(focused.at(-1), 1, 'paused locate focuses owning paragraph');
    assert.equal(scrolls.length, 1, 'paused locate scrolls to owning paragraph');
    assert.equal(currentReadAlongLocate(), null, 'locate request is consumed after execution');
    assert.equal(env.ls.getItem('taleshelf:read-along'), null, 'follow preference must stay untouched');
    assert.equal(tree.root.findAllByProps({ className: 'rl-status' }).length, 0);
    assert.equal(audioEl.currentTime, 8, 'locate must not seek');

    // Ready state also locates cleanly without starting playback.
    scrolls.length = 0;
    focused.length = 0;
    await act(async () => {
      player.state = { ...player.state, phase: 'ready', position: 18 };
      audioEl.currentTime = 18;
      for (const l of player.listeners) l();
    });
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-1' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(focused.at(-1), 2, 'ready locate focuses paragraph matching currentTime');
    assert.equal(scrolls.length, 1);
    assert.equal(player.snapshot().phase, 'ready', 'ready locate must not start playback');

    // Old revision audio degrades safely: clears locate without scrolling or focusing wrong paragraph.
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'paused',
        rendition: { ...rendition, revision_id: 'rev-old' },
      };
      for (const l of player.listeners) l();
    });
    scrolls.length = 0;
    focused.length = 0;
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-1' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(currentReadAlongLocate(), null);
    assert.equal(scrolls.length, 0, 'old revision must not scroll to mismatched text');
    assert.equal(focused.length, 0, 'old revision must not focus mismatched paragraph');
  } finally {
    await act(async () => tree?.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-20 word mode paints data-rl-current on paragraph changes only without re-rendering ReadAlong, and clears on seeking or mismatch', async () => {
  const env = setupDomEnv();
  const stopNav = installNavigation(env.win, () => {});
  const highlights = new Map();
  globalThis.CSS = { highlights };
  globalThis.Highlight = class {
    constructor(...ranges) {
      this.ranges = ranges;
    }
  };
  globalThis.NodeFilter = { SHOW_TEXT: 4 };
  globalThis.Range = class {
    setStart(node, offset) {
      this.startNode = node;
      this.startOffset = offset;
    }
    setEnd(node, offset) {
      this.endNode = node;
      this.endOffset = offset;
    }
    toString() {
      return this.startNode.textContent.slice(this.startOffset, this.endOffset);
    }
    getBoundingClientRect() {
      return { top: 240, bottom: 264, height: 24 };
    }
  };

  const text = '甲乙。\n丙丁。';
  const rendition = {
    id: 'rend-w',
    revision_id: 'rev-w',
    revision_number: 1,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 10000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: '/api/v1/audio/rend-w/file',
  };
  const audioData = {
    section_id: 'sw',
    current_revision_id: 'rev-w',
    selected_rendition_id: null,
    effective_rendition_id: 'rend-w',
    items: [rendition],
    active_jobs: [],
  };
  const snapshot = {
    directory: { id: 'bw', title: '书', author: '作者', version: 1, cover_url: null, chapters: [] },
    section: {
      id: 'sw',
      book_id: 'bw',
      book_title: '书',
      chapter_id: 'cw',
      chapter_title: '章',
      title: '节',
      position: 0,
      version: 1,
      char_count: Array.from(text).length,
      revision_number: 1,
      audio: { state: 'current', rendition_count: 1 },
      current_revision: { id: 'rev-w', number: 1, char_count: Array.from(text).length },
      prev: null,
      next: null,
    },
    body: { revision_id: 'rev-w', number: 1, char_count: Array.from(text).length, text },
  };
  const payload = {
    version: 1,
    granularity: 'word',
    chunks: [{ range: [0, text.length], start: 0, end: 10 }],
    words: [
      { range: [0, 1], start: 0, end: 2 },
      { range: [1, 2], start: 2, end: 4 },
      { range: [4, 5], start: 4, end: 7 },
      { range: [5, 6], start: 7, end: 10 },
    ],
  };
  const headers = new Headers({
    'x-rendition-id': 'rend-w',
    'x-section-id': 'sw',
    'x-revision-id': 'rev-w',
    'x-current-revision-id': 'rev-w',
    'x-alignment-status': 'done',
  });
  const api = {
    requestWithMeta: async (path) =>
      path === '/audio/{id}/timings'
        ? { body: payload, headers }
        : {
            body: {
              theme: 'light',
              font_family: 'serif',
              font_size: 18,
              line_height: 1.8,
              reader_width: 'medium',
              style: 'reading-room',
              reader_background: 'theme',
              reader_text: 'theme',
              playback_rate: 1,
            },
            etag: '"1"',
          },
    request: async () => ({ items: [] }),
  };

  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: 'rend-w' },
    src: 'https://synthetic/api/v1/audio/rend-w/file',
    currentSrc: 'https://synthetic/api/v1/audio/rend-w/file',
    currentTime: 0.5,
    duration: 10,
    paused: false,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {},
    play: async () => {},
    load() {},
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute() {},
  });

  const attrWrites = [];
  const makeP = (idx, str) => {
    const attrs = new Map();
    const textNode = { textContent: str, isConnected: true };
    return {
      dataset: { start: String(idx === 0 ? 0 : 4) },
      isConnected: true,
      _attrs: attrs,
      _textNode: textNode,
      setAttribute(k, v) {
        attrWrites.push({ idx, op: 'set', k, v });
        attrs.set(k, v);
      },
      removeAttribute(k) {
        attrWrites.push({ idx, op: 'remove', k });
        attrs.delete(k);
      },
      getAttribute(k) {
        return attrs.get(k) ?? null;
      },
      getBoundingClientRect: () => ({ top: 200 + idx * 100, bottom: 240 + idx * 100, height: 40 }),
      focus() {},
    };
  };
  const pNodes = [makeP(0, '甲乙。'), makeP(1, '丙丁。')];
  const holders = pNodes.map((p) => ({ textContent: p._textNode.textContent, _textNode: p._textNode }));
  env.doc.createTreeWalker = (holder) => {
    let done = false;
    return {
      nextNode() {
        if (done) return null;
        done = true;
        return holder._textNode;
      },
    };
  };
  const mainEl = {
    scrollTop: 0,
    scrollHeight: 1200,
    clientHeight: 600,
    dataset: {},
    getBoundingClientRect: () => ({ top: 0, bottom: 600, height: 600 }),
    scrollTo() {},
    addEventListener() {},
    removeEventListener() {},
  };
  const rootDiv = {
    closest: (sel) => (sel === '.section-main' ? mainEl : null),
    querySelectorAll: (sel) =>
      sel === '.reading-paragraph-text' ? holders : sel === 'p[data-start]' ? pNodes : [],
    focus() {},
  };
  env.doc.querySelector = (sel) =>
    sel === 'audio:not([data-preview-audio])' ? audioEl : sel === '.section-main' ? mainEl : null;

  let player;
  let readAlongCommits = 0;
  function Harness() {
    player = usePlayer();
    return React.createElement(
      React.Profiler,
      {
        id: 'read-along',
        onRender: () => {
          readAlongCommits++;
        },
      },
      React.createElement(ReadAlong, {
        api,
        snapshot,
        enabled: true,
        audio: audioData,
        activeParagraph: 0,
        setActiveParagraph() {},
        suspended: false,
      }),
    );
  }

  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(PlayerProvider, { api }, React.createElement(Harness)),
        ),
        {
          createNodeMock(el) {
            if (el.type === 'audio') return audioEl;
            if (el.type === 'div' && el.props.role === 'group') return rootDiv;
            return {
              getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
              getClientRects: () => [{ width: 10, height: 10 }],
              parentElement: null,
              contains: () => false,
              closest: () => null,
              matches: () => false,
              querySelector: () => null,
              querySelectorAll: () => [],
              scrollIntoView() {},
              focus() {},
            };
          },
        },
      );
    });
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'playing',
        book: snapshot.directory,
        queue: [{ id: 'sw', title: '节', chapterId: 'cw' }],
        index: 0,
        rendition,
        versions: [rendition],
        position: 0.5,
        duration: 10,
      };
      for (const l of player.listeners) l();
    });
    await flush();

    // Word 0 in paragraph 0: highlights word '甲' and marks paragraph 0 with data-rl-current="true".
    assert.ok(readAlongCommits >= 2, 'Profiler must observe real ReadAlong mount and timing/player commits');
    assert.equal(highlights.get('taleshelf-current')?.ranges[0].toString(), '甲');
    assert.equal(pNodes[0].getAttribute('data-rl-current'), 'true');
    assert.equal(pNodes[1].getAttribute('data-rl-current'), null);

    // Advance to word 1 STILL in paragraph 0: word highlight updates to '乙', ZERO ReadAlong commits, ZERO paragraph attribute churn!
    const commitsBefore = readAlongCommits;
    const writesBefore = attrWrites.length;
    audioEl.currentTime = 2.5;
    env.runFrames();
    assert.equal(highlights.get('taleshelf-current')?.ranges[0].toString(), '乙');
    assert.equal(readAlongCommits, commitsBefore, 'word advance must not commit a ReadAlong render');
    assert.equal(attrWrites.length, writesBefore, 'same-paragraph word advance must not mutate paragraph attributes');

    // Cross into paragraph 1 (word 2): moves data-rl-current to paragraph 1 with ZERO ReadAlong commits!
    audioEl.currentTime = 5;
    env.runFrames();
    assert.equal(highlights.get('taleshelf-current')?.ranges[0].toString(), '丙');
    assert.equal(pNodes[0].getAttribute('data-rl-current'), null);
    assert.equal(pNodes[1].getAttribute('data-rl-current'), 'true');
    assert.equal(readAlongCommits, commitsBefore, 'paragraph change must not commit a ReadAlong render');

    // Seeking clears both word highlight and paragraph marker immediately without re-rendering ReadAlong.
    audioEl.seeking = true;
    env.runFrames();
    assert.equal(highlights.has('taleshelf-current'), false);
    assert.equal(pNodes[1].getAttribute('data-rl-current'), null);
    assert.equal(readAlongCommits, commitsBefore, 'seeking clear must not commit a ReadAlong render');
  } finally {
    await act(async () => tree?.unmount());
    delete globalThis.Range;
    delete globalThis.NodeFilter;
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-21 delayed timings locate once resolved, and manual scroll cancels pending delayed locate', async () => {
  const env = setupDomEnv();
  const stopNav = installNavigation(env.win, () => {});
  globalThis.CSS = {};
  globalThis.Highlight = undefined;

  const text = '第一段。\n第二段。';
  const rendition = {
    id: 'rend-d',
    revision_id: 'rev-d',
    revision_number: 1,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 20000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: '/api/v1/audio/rend-d/file',
  };
  const audioData = {
    section_id: 's9',
    current_revision_id: 'rev-d',
    selected_rendition_id: null,
    effective_rendition_id: 'rend-d',
    items: [rendition],
    active_jobs: [],
  };
  const snapshot = {
    directory: { id: 'b1', title: '书', author: '作者', version: 1, cover_url: null, chapters: [] },
    section: {
      id: 's9',
      book_id: 'b1',
      book_title: '书',
      chapter_id: 'c2',
      chapter_title: '章',
      title: '节',
      position: 0,
      version: 1,
      char_count: Array.from(text).length,
      revision_number: 1,
      audio: { state: 'current', rendition_count: 1 },
      current_revision: { id: 'rev-d', number: 1, char_count: Array.from(text).length },
      prev: null,
      next: null,
    },
    body: { revision_id: 'rev-d', number: 1, char_count: Array.from(text).length, text },
  };
  const timingsResponse = {
    body: {
      version: 1,
      granularity: 'word',
      chunks: [{ range: [0, text.length], start: 0, end: 20 }],
      words: [
        { range: [0, 4], start: 0, end: 10 },
        { range: [5, 9], start: 10, end: 20 },
      ],
    },
    headers: new Headers({
      'x-rendition-id': 'rend-d',
      'x-section-id': 's9',
      'x-revision-id': 'rev-d',
      'x-current-revision-id': 'rev-d',
      'x-alignment-status': 'done',
    }),
  };
  const pendingTimings = [];
  const api = {
    requestWithMeta: (path) => {
      if (path === '/audio/{id}/timings') {
        return new Promise((resolve) => pendingTimings.push(resolve));
      }
      return Promise.resolve({
        body: {
          theme: 'light',
          font_family: 'serif',
          font_size: 18,
          line_height: 1.8,
          reader_width: 'medium',
          style: 'reading-room',
          reader_background: 'theme',
          reader_text: 'theme',
          playback_rate: 1,
        },
        etag: '"1"',
      });
    },
    request: async () => ({ items: [] }),
  };

  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: 'rend-d' },
    src: 'https://synthetic/api/v1/audio/rend-d/file',
    currentSrc: 'https://synthetic/api/v1/audio/rend-d/file',
    currentTime: 12,
    duration: 20,
    paused: true,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {},
    play: async () => {},
    load() {},
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute() {},
  });

  const mainEvents = new EventTarget();
  const scrolls = [];
  const mainEl = {
    scrollTop: 500,
    scrollHeight: 2000,
    clientHeight: 600,
    dataset: {},
    getBoundingClientRect: () => ({ top: 0, bottom: 600, height: 600 }),
    scrollTo: (opts) => {
      scrolls.push(opts);
      const max = Math.max(0, mainEl.scrollHeight - mainEl.clientHeight);
      mainEl.scrollTop = Math.max(0, Math.min(opts.top, max));
    },
    addEventListener: (...a) => mainEvents.addEventListener(...a),
    removeEventListener: (...a) => mainEvents.removeEventListener(...a),
  };
  const focused = [];
  const pNodes = [0, 1].map((i) => ({
    dataset: { start: String(i * 5) },
    isConnected: true,
    getBoundingClientRect: () => ({ top: 200 + i * 250, bottom: 260 + i * 250, height: 60 }),
    focus() {
      focused.push(i);
    },
  }));
  const rootDiv = {
    closest: (sel) => (sel === '.section-main' ? mainEl : null),
    querySelectorAll: (sel) => (sel === 'p[data-start]' ? pNodes : []),
    focus() {},
  };
  env.doc.querySelector = (sel) =>
    sel === 'audio:not([data-preview-audio])' ? audioEl : sel === '.section-main' ? mainEl : null;

  let player;
  function Harness() {
    player = usePlayer();
    return React.createElement(ReadAlong, {
      api,
      snapshot,
      enabled: false,
      audio: audioData,
      activeParagraph: 0,
      setActiveParagraph() {},
      suspended: false,
    });
  }

  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(PlayerProvider, { api }, React.createElement(Harness)),
        ),
        {
          createNodeMock(el) {
            if (el.type === 'audio') return audioEl;
            if (el.type === 'div' && el.props.role === 'group') return rootDiv;
            return {
              getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
              getClientRects: () => [{ width: 10, height: 10 }],
              parentElement: null,
              contains: () => false,
              closest: () => null,
              matches: () => false,
              querySelector: () => null,
              querySelectorAll: () => [],
              scrollIntoView() {},
              focus() {},
            };
          },
        },
      );
    });
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'paused',
        book: snapshot.directory,
        queue: [{ id: 's9', title: '节', chapterId: 'c2' }],
        index: 0,
        rendition,
        versions: [rendition],
        position: 12,
        duration: 20,
      };
      for (const l of player.listeners) l();
    });

    // 1) Delayed timings: request stays armed while fetch is in flight, then locates on resolution.
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-d' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    assert.equal(pendingTimings.length, 1);
    assert.ok(currentReadAlongLocate(), 'locate stays armed while delayed timings are in flight');
    await act(async () => {
      pendingTimings.shift()(timingsResponse);
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(scrolls.length, 1);
    assert.equal(currentReadAlongLocate(), null);

    // 2) Manual wheel input while delayed timings are in flight cancels pending locate.
    scrolls.length = 0;
    focused.length = 0;
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-d' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    assert.equal(pendingTimings.length, 1);
    await act(async () => {
      mainEvents.dispatchEvent(new Event('wheel'));
    });
    assert.equal(currentReadAlongLocate(), null, 'manual wheel cancels pending delayed locate');
    await act(async () => {
      pendingTimings.shift()(timingsResponse);
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(scrolls.length, 0, 'cancelled delayed locate must not scroll after timings arrive');
  } finally {
    await act(async () => tree?.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-21 P1 regression: playing with follow ON retains manual hold before delayed timings arrive and recovers on explicit locate/rejoin or rendition change without affecting touch tap', async () => {
  const env = setupDomEnv();
  const stopNav = installNavigation(env.win, () => {});
  globalThis.CSS = {};
  globalThis.Highlight = undefined;

  const text = '第一段。\n第二段。';
  const makeRendition = (id) => ({
    id,
    revision_id: 'rev-d',
    revision_number: 1,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 20000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: `/api/v1/audio/${id}/file`,
  });
  const r1 = makeRendition('rend-p1');
  const r2 = makeRendition('rend-p2');
  const r3 = makeRendition('rend-p3');
  const r4 = makeRendition('rend-p4');
  const audioData = {
    section_id: 's9',
    current_revision_id: 'rev-d',
    selected_rendition_id: null,
    effective_rendition_id: 'rend-p1',
    items: [r1, r2, r3, r4],
    active_jobs: [],
  };
  const snapshot = {
    directory: { id: 'b1', title: '书', author: '作者', version: 1, cover_url: null, chapters: [] },
    section: {
      id: 's9',
      book_id: 'b1',
      book_title: '书',
      chapter_id: 'c2',
      chapter_title: '章',
      title: '节',
      position: 0,
      version: 1,
      char_count: Array.from(text).length,
      revision_number: 1,
      audio: { state: 'current', rendition_count: 4 },
      current_revision: { id: 'rev-d', number: 1, char_count: Array.from(text).length },
      prev: null,
      next: null,
    },
    body: { revision_id: 'rev-d', number: 1, char_count: Array.from(text).length, text },
  };
  const makeTimingsResponse = (renditionId) => ({
    body: {
      version: 1,
      granularity: 'word',
      chunks: [
        { range: [0, 5], start: 0, end: 10 },
        { range: [5, 9], start: 10, end: 20 },
      ],
      words: [
        { range: [0, 4], start: 0, end: 10 },
        { range: [5, 9], start: 10, end: 20 },
      ],
    },
    headers: new Headers({
      'x-rendition-id': renditionId,
      'x-section-id': 's9',
      'x-revision-id': 'rev-d',
      'x-current-revision-id': 'rev-d',
      'x-alignment-status': 'done',
    }),
  });
  const pendingTimings = [];
  const api = {
    requestWithMeta: (path, opts) => {
      if (path === '/audio/{id}/timings') {
        return new Promise((resolve) =>
          pendingTimings.push({ id: opts.pathParams.id, resolve }),
        );
      }
      return Promise.resolve({
        body: {
          theme: 'light',
          font_family: 'serif',
          font_size: 18,
          line_height: 1.8,
          reader_width: 'medium',
          style: 'reading-room',
          reader_background: 'theme',
          reader_text: 'theme',
          playback_rate: 1,
        },
        etag: '"1"',
      });
    },
    request: async () => ({ items: [] }),
  };

  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: 'rend-p1' },
    src: 'https://synthetic/api/v1/audio/rend-p1/file',
    currentSrc: 'https://synthetic/api/v1/audio/rend-p1/file',
    currentTime: 12,
    duration: 20,
    paused: false,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {},
    play: async () => {},
    load() {},
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute() {},
  });

  const mainEvents = new EventTarget();
  const scrolls = [];
  const mainEl = {
    scrollTop: 500,
    scrollHeight: 2000,
    clientHeight: 600,
    dataset: {},
    getBoundingClientRect: () => ({ top: 0, bottom: 600, height: 600 }),
    scrollTo: (opts) => {
      scrolls.push(opts);
      const max = Math.max(0, mainEl.scrollHeight - mainEl.clientHeight);
      mainEl.scrollTop = Math.max(0, Math.min(opts.top, max));
    },
    addEventListener: (...a) => mainEvents.addEventListener(...a),
    removeEventListener: (...a) => mainEvents.removeEventListener(...a),
  };
  const focused = [];
  const pNodes = [0, 1].map((i) => ({
    dataset: { start: String(i * 5) },
    isConnected: true,
    getBoundingClientRect: () => ({ top: 200 + i * 250, bottom: 260 + i * 250, height: 60 }),
    focus() {
      focused.push(i);
    },
  }));
  const rootDiv = {
    closest: (sel) => (sel === '.section-main' ? mainEl : null),
    querySelectorAll: (sel) => (sel === 'p[data-start]' ? pNodes : []),
    focus() {},
  };
  env.doc.querySelector = (sel) =>
    sel === 'audio:not([data-preview-audio])' ? audioEl : sel === '.section-main' ? mainEl : null;

  let latestRejoin = null;
  const onRejoin = (e) => {
    latestRejoin = e.detail;
  };
  env.win.addEventListener('taleshelf:read-along-rejoin', onRejoin);

  let player;
  function Harness() {
    player = usePlayer();
    return React.createElement(ReadAlong, {
      api,
      snapshot,
      enabled: true,
      audio: audioData,
      activeParagraph: 0,
      setActiveParagraph() {},
      suspended: false,
    });
  }

  const switchRendition = async (r) => {
    audioEl.dataset.rendition = r.id;
    audioEl.src = `https://synthetic/api/v1/audio/${r.id}/file`;
    audioEl.currentSrc = audioEl.src;
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'playing',
        book: snapshot.directory,
        queue: [{ id: 's9', title: '节', chapterId: 'c2' }],
        index: 0,
        rendition: r,
        versions: [r1, r2, r3, r4],
        position: 12,
        duration: 20,
      };
      for (const l of player.listeners) l();
    });
  };

  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(PlayerProvider, { api }, React.createElement(Harness)),
        ),
        {
          createNodeMock(el) {
            if (el.type === 'audio') return audioEl;
            if (el.type === 'div' && el.props.role === 'group') return rootDiv;
            return {
              getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
              getClientRects: () => [{ width: 10, height: 10 }],
              parentElement: null,
              contains: () => false,
              closest: () => null,
              matches: () => false,
              querySelector: () => null,
              querySelectorAll: () => [],
              scrollIntoView() {},
              focus() {},
            };
          },
        },
      );
    });
    await switchRendition(r1);
    assert.equal(pendingTimings.length, 1);

    // 1) Playing + follow ON + delayed locate/timings in flight: manual wheel must cancel locate AND keep manual hold after timings arrive.
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-p1' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    assert.ok(currentReadAlongLocate());
    await act(async () => {
      mainEvents.dispatchEvent(new Event('wheel'));
    });
    assert.equal(currentReadAlongLocate(), null, 'manual wheel cancels pending locate');
    await act(async () => {
      const req = pendingTimings.shift();
      req.resolve(makeTimingsResponse(req.id));
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(
      scrolls.length,
      0,
      'playing + follow ON manual scroll before timings arrive must not auto-scroll when timings resolve',
    );
    assert.equal(typeof latestRejoin, 'function', 'manual hold exposes rejoin action once timings resolve');

    // 2) Explicit title-link locate clears manual hold, scrolls/focuses, and resumes normal follow.
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: 'rend-p1' },
        () => player.snapshot(),
        env.win.location,
      );
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(scrolls.length, 1, 'explicit locate scrolls back to reading position');
    assert.equal(focused.at(-1), 1, 'explicit locate focuses owning paragraph');
    assert.equal(latestRejoin, null, 'explicit locate clears manual hold');

    // 3) Rejoin button also recovers cleanly from manual hold.
    scrolls.length = 0;
    await act(async () => {
      mainEvents.dispatchEvent(new Event('wheel'));
    });
    assert.equal(typeof latestRejoin, 'function');
    await act(async () => {
      latestRejoin();
      env.runFrames();
    });
    assert.equal(scrolls.length, 1, 'rejoin scrolls back to reading position');
    assert.equal(latestRejoin, null, 'rejoin clears manual hold');

    // 4) Switching rendition clears prior playback identity hold so new rendition auto-follows when its timings resolve.
    await switchRendition(r2);
    assert.equal(pendingTimings.length, 1);
    await act(async () => {
      mainEvents.dispatchEvent(new Event('wheel'));
    });
    await switchRendition(r3);
    scrolls.length = 0;
    assert.equal(pendingTimings.length, 2);
    pendingTimings.shift(); // stale r2 aborted
    await act(async () => {
      const req = pendingTimings.shift();
      req.resolve(makeTimingsResponse(req.id));
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(scrolls.length, 1, 'new rendition identity must not inherit previous manual hold');

    // 5) Non-scroll touch tap before timings arrive does NOT trigger hold.
    await switchRendition(r4);
    scrolls.length = 0;
    assert.equal(pendingTimings.length, 1);
    await act(async () => {
      const ptr = new Event('pointerdown');
      ptr.pointerType = 'touch';
      mainEvents.dispatchEvent(ptr);
      const end = new Event('touchend');
      end.touches = [];
      env.win.dispatchEvent(end);
    });
    await act(async () => {
      const req = pendingTimings.shift();
      req.resolve(makeTimingsResponse(req.id));
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(scrolls.length, 1, 'touch tap without drag must not block auto-follow');
  } finally {
    env.win.removeEventListener('taleshelf:read-along-rejoin', onRejoin);
    await act(async () => tree?.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-21 P2 regression: non-owned assistive scroll cancels pending locate and preserves hold across follow ON/OFF while ignoring reflow, dock clearance clamp, navigation reset, and owned smooth scroll', async (t) => {
  const env = setupDomEnv();
  let documentScrollMode = false;
  globalThis.getComputedStyle = () => ({
    overflowY: documentScrollMode ? 'visible' : 'auto',
    bottom: '22px',
  });
  const stopNav = installNavigation(env.win, () => {});
  globalThis.CSS = {};
  globalThis.Highlight = undefined;

  const text = '第一段。\n第二段。';
  const makeRendition = (id) => ({
    id,
    revision_id: 'rev-s',
    revision_number: 1,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 20000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: `/api/v1/audio/${id}/file`,
  });
  const renditions = Array.from({ length: 16 }, (_, i) => makeRendition(`rend-s${i + 1}`));
  const audioData = {
    section_id: 's9',
    current_revision_id: 'rev-s',
    selected_rendition_id: null,
    effective_rendition_id: renditions[0].id,
    items: renditions,
    active_jobs: [],
  };
  const snapshot = {
    directory: { id: 'b1', title: '书', author: '作者', version: 1, cover_url: null, chapters: [] },
    section: {
      id: 's9',
      book_id: 'b1',
      book_title: '书',
      chapter_id: 'c2',
      chapter_title: '章',
      title: '节',
      position: 0,
      version: 1,
      char_count: Array.from(text).length,
      revision_number: 1,
      audio: { state: 'current', rendition_count: renditions.length },
      current_revision: { id: 'rev-s', number: 1, char_count: Array.from(text).length },
      prev: null,
      next: null,
    },
    body: { revision_id: 'rev-s', number: 1, char_count: Array.from(text).length, text },
  };
  const makeTimingsResponse = (renditionId) => ({
    body: {
      version: 1,
      granularity: 'word',
      chunks: [
        { range: [0, 5], start: 0, end: 10 },
        { range: [5, 9], start: 10, end: 20 },
      ],
      words: [
        { range: [0, 4], start: 0, end: 10 },
        { range: [5, 9], start: 10, end: 20 },
      ],
    },
    headers: new Headers({
      'x-rendition-id': renditionId,
      'x-section-id': 's9',
      'x-revision-id': 'rev-s',
      'x-current-revision-id': 'rev-s',
      'x-alignment-status': 'done',
    }),
  });
  const pendingTimings = [];
  const api = {
    requestWithMeta: (path, opts) => {
      if (path === '/audio/{id}/timings') {
        return new Promise((resolve) =>
          pendingTimings.push({ id: opts.pathParams.id, resolve }),
        );
      }
      return Promise.resolve({
        body: {
          theme: 'light',
          font_family: 'serif',
          font_size: 18,
          line_height: 1.8,
          reader_width: 'medium',
          style: 'reading-room',
          reader_background: 'theme',
          reader_text: 'theme',
          playback_rate: 1,
        },
        etag: '"1"',
      });
    },
    request: async () => ({ items: [] }),
  };

  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: renditions[0].id },
    src: `https://synthetic/api/v1/audio/${renditions[0].id}/file`,
    currentSrc: `https://synthetic/api/v1/audio/${renditions[0].id}/file`,
    currentTime: 12,
    duration: 20,
    paused: false,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {
      this.paused = true;
    },
    play: async () => {
      audioEl.paused = false;
    },
    load() {},
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute() {},
  });

  const mainEvents = new EventTarget();
  const scrolls = [];
  const mainEl = {
    scrollTop: 500,
    scrollHeight: 2000,
    clientHeight: 600,
    dataset: {},
    getBoundingClientRect: () => ({ top: 0, bottom: 600, height: 600 }),
    scrollTo: (opts) => {
      scrolls.push(opts);
      const max = Math.max(0, mainEl.scrollHeight - mainEl.clientHeight);
      mainEl.scrollTop = Math.max(0, Math.min(opts.top, max));
    },
    addEventListener: (...a) => mainEvents.addEventListener(...a),
    removeEventListener: (...a) => mainEvents.removeEventListener(...a),
  };
  const pNodes = [0, 1].map((i) => ({
    dataset: { start: String(i * 5) },
    isConnected: true,
    getBoundingClientRect: () => ({ top: 200 + i * 250, bottom: 260 + i * 250, height: 60 }),
    focus() {},
  }));
  const rootDiv = {
    closest: (sel) => (sel === '.section-main' ? mainEl : null),
    querySelectorAll: (sel) => (sel === 'p[data-start]' ? pNodes : []),
    focus() {},
  };
  env.doc.querySelector = (sel) =>
    sel === 'audio:not([data-preview-audio])' ? audioEl : sel === '.section-main' ? mainEl : null;

  let latestRejoin = null;
  const onRejoin = (e) => {
    latestRejoin = e.detail;
  };
  env.win.addEventListener('taleshelf:read-along-rejoin', onRejoin);

  let player;
  let setEnabledFn;
  function Harness({ initialEnabled = true }) {
    const [enabled, setEnabled] = React.useState(initialEnabled);
    setEnabledFn = setEnabled;
    player = usePlayer();
    return React.createElement(ReadAlong, {
      api,
      snapshot,
      enabled,
      audio: audioData,
      activeParagraph: 0,
      setActiveParagraph() {},
      suspended: false,
    });
  }

  let cursor = 0;
  const armRendition = async ({ enabled, playing }) => {
    const r = renditions[cursor++];
    pendingTimings.length = 0;
    audioEl.dataset.rendition = r.id;
    audioEl.src = `https://synthetic/api/v1/audio/${r.id}/file`;
    audioEl.currentSrc = audioEl.src;
    audioEl.paused = !playing;
    await act(async () => {
      setEnabledFn(enabled);
      player.state = {
        ...player.state,
        phase: playing ? 'playing' : 'paused',
        book: snapshot.directory,
        queue: [{ id: 's9', title: '节', chapterId: 'c2' }],
        index: 0,
        rendition: r,
        versions: renditions,
        position: 12,
        duration: 20,
      };
      for (const l of player.listeners) l();
    });
    scrolls.length = 0;
    env.win.scrollCalls.length = 0;
    return r;
  };

  let tree;
  try {
    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(PlayerProvider, { api }, React.createElement(Harness, {})),
        ),
        {
          createNodeMock(el) {
            if (el.type === 'audio') return audioEl;
            if (el.type === 'div' && el.props.role === 'group') return rootDiv;
            return {
              getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
              getClientRects: () => [{ width: 10, height: 10 }],
              parentElement: null,
              contains: () => false,
              closest: () => null,
              matches: () => false,
              querySelector: () => null,
              querySelectorAll: () => [],
              scrollIntoView() {},
              focus() {},
            };
          },
        },
      );
    });

    // 1) Playing + follow ON + delayed timings: assistive scroll (scroll event only) cancels locate AND retains manual hold.
    const r1 = await armRendition({ enabled: true, playing: true });
    assert.equal(pendingTimings.length, 1);
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r1.id },
        () => player.snapshot(),
        env.win.location,
      );
    });
    assert.ok(currentReadAlongLocate());
    await act(async () => {
      mainEl.scrollTop = 950;
      mainEvents.dispatchEvent(new Event('scroll'));
    });
    assert.equal(currentReadAlongLocate(), null, 'assistive scroll cancels pending locate (follow ON)');
    await act(async () => {
      const req = pendingTimings.shift();
      req.resolve(makeTimingsResponse(req.id));
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(scrolls.length, 0, 'assistive scroll must keep manual hold once timings resolve');
    assert.equal(mainEl.scrollTop, 950, 'scrollTop must stay at 950 instead of being pulled back');
    assert.equal(typeof latestRejoin, 'function', 'assistive scroll exposes rejoin after timings arrive');

    // 2) Paused + follow ON and Playing/Paused + follow OFF: assistive scroll cancels pending locate.
    for (const [enabled, playing] of [
      [true, false],
      [false, true],
      [false, false],
    ]) {
      const r = await armRendition({ enabled, playing });
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      assert.ok(currentReadAlongLocate());
      assert.equal(pendingTimings.length, 1);
      await act(async () => {
        mainEl.scrollTop = 950;
        mainEvents.dispatchEvent(new Event('scroll'));
      });
      assert.equal(
        currentReadAlongLocate(),
        null,
        `assistive scroll cancels pending locate (enabled=${enabled}, playing=${playing})`,
      );
      await act(async () => {
        const req = pendingTimings.shift();
        req.resolve(makeTimingsResponse(req.id));
      });
      await flush();
      await act(async () => {
        env.runFrames();
      });
      assert.equal(scrolls.length, 0);
      assert.equal(mainEl.scrollTop, 950);
    }

    // 3) Layout reflow (main.dataset.reflow='true') must NOT cancel locate or set hold (follow ON & OFF).
    for (const enabled of [true, false]) {
      const r = await armRendition({ enabled, playing: true });
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      assert.ok(currentReadAlongLocate());
      await act(async () => {
        mainEl.dataset.reflow = 'true';
        mainEl.scrollTop = 620;
        mainEvents.dispatchEvent(new Event('scroll'));
        delete mainEl.dataset.reflow;
      });
      assert.ok(currentReadAlongLocate(), `reflow scroll must not cancel locate (enabled=${enabled})`);
      await act(async () => {
        const req = pendingTimings.shift();
        req.resolve(makeTimingsResponse(req.id));
      });
      await flush();
      await act(async () => {
        env.runFrames();
      });
      assert.equal(currentReadAlongLocate(), null);
      assert.equal(scrolls.length, 1, `locate completes after reflow scroll (enabled=${enabled})`);
    }

    // 4) Dock clearance clamp must NOT cancel locate (follow ON & OFF).
    for (const enabled of [true, false]) {
      const r = await armRendition({ enabled, playing: true });
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      await act(async () => {
        mainEl.scrollHeight = 2000;
        mainEl.scrollTop = 1400;
        env.win.dispatchEvent(new Event('taleshelf:dock-clearance-before'));
        mainEl.scrollHeight = 1920;
        env.win.dispatchEvent(new Event('taleshelf:dock-clearance-after'));
        mainEl.scrollTop = 1320;
        mainEvents.dispatchEvent(new Event('scroll'));
      });
      assert.ok(currentReadAlongLocate(), `dock clearance clamp must not cancel locate (enabled=${enabled})`);
      await act(async () => {
        const req = pendingTimings.shift();
        req.resolve(makeTimingsResponse(req.id));
      });
      await flush();
      await act(async () => {
        env.runFrames();
      });
      assert.equal(currentReadAlongLocate(), null);
      assert.equal(scrolls.length, 1, `locate completes after dock clearance clamp (enabled=${enabled})`);
    }
    // Non-clamped scroll after dock-clearance-after (scrollTop !== clamped target) DOES cancel locate.
    {
      const r = await armRendition({ enabled: false, playing: true });
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      await act(async () => {
        mainEl.scrollHeight = 2000;
        mainEl.scrollTop = 1400;
        env.win.dispatchEvent(new Event('taleshelf:dock-clearance-before'));
        mainEl.scrollHeight = 1920;
        env.win.dispatchEvent(new Event('taleshelf:dock-clearance-after'));
        mainEl.scrollTop = 950;
        mainEvents.dispatchEvent(new Event('scroll'));
      });
      assert.equal(currentReadAlongLocate(), null, 'user scroll away from clamp target must still cancel locate');
    }
    mainEl.scrollHeight = 2000;

    // 5) Mobile document-scroll navigation reset (win.scrollTo(0, 0) queued scroll) must NOT cancel locate; subsequent assistive scroll DOES cancel.
    documentScrollMode = true;
    env.win.innerHeight = 600;
    for (const enabled of [true, false]) {
      const r = await armRendition({ enabled, playing: true });
      env.win.history.replaceState(null, '', '/library');
      env.win.scrollY = 500;
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      assert.equal(env.win.scrollY, 500, 'scroll reset defers until navigation rAF so outgoing reader keeps real viewport');
      assert.ok(currentReadAlongLocate());
      await act(async () => {
        env.runFrames();
      });
      assert.equal(env.win.scrollY, 0, 'cross-page readAlongJump resets document scroll to 0 on navigation rAF');
      assert.ok(currentReadAlongLocate());
      await act(async () => {
        env.win.dispatchEvent(new Event('scroll'));
      });
      assert.ok(
        currentReadAlongLocate(),
        `navigation scroll reset event at 0 must not cancel locate (enabled=${enabled})`,
      );
      await act(async () => {
        const req = pendingTimings.shift();
        req.resolve(makeTimingsResponse(req.id));
      });
      await flush();
      await act(async () => {
        env.runFrames();
      });
      assert.equal(currentReadAlongLocate(), null);
      assert.ok(
        env.win.scrollCalls.some((c) => typeof c.top === 'number' && c.top > 0),
        `locate completes after navigation reset (enabled=${enabled})`,
      );
    }
    // Real assistive scroll on window to 950 cancels locate both after and before navigation rAF, and pre-rAF scroll is not yanked back to 0.
    for (const beforeReset of [false, true]) {
      const r = await armRendition({ enabled: true, playing: true });
      env.win.history.replaceState(null, '', '/library');
      env.win.scrollY = 500;
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      if (!beforeReset) {
        await act(async () => {
          env.runFrames();
        });
        assert.equal(env.win.scrollY, 0);
      }
      await act(async () => {
        env.win.scrollY = 950;
        env.win.dispatchEvent(new Event('scroll'));
      });
      assert.equal(currentReadAlongLocate(), null, `assistive window scroll to 950 cancels locate (beforeReset=${beforeReset})`);
      if (beforeReset) {
        await act(async () => {
          env.runFrames();
        });
        assert.equal(env.win.scrollY, 950, 'deferred navigation reset must not yank pre-rAF assistive scroll back to 0');
      }
    }

    // 6) Internal owned scroll (e.g. in-flight own follow/locate scroll) must NOT cancel locate or trigger hold,
    // including a low-FPS mid-flight smooth scroll frame arriving >150ms after the prior frame.
    documentScrollMode = false;
    t.mock.timers.enable({ apis: ['setTimeout'] });
    try {
      const r = await armRendition({ enabled: true, playing: true });
      mainEl.scrollTop = 100;
      let syntheticTarget = 0;
      const origScrollTo = mainEl.scrollTo;
      mainEl.scrollTo = (opts) => {
        scrolls.push(opts);
        syntheticTarget = opts.top;
        // Simulate smooth scroll: do NOT jump instantly to target!
        if (opts.behavior === 'instant') mainEl.scrollTop = opts.top;
      };
      await act(async () => {
        const req = pendingTimings.shift();
        req.resolve(makeTimingsResponse(req.id));
      });
      await flush();
      await act(async () => {
        env.runFrames();
      });
      assert.equal(scrolls.length, 1);
      assert.equal(scrolls[0].behavior, 'smooth');
      // Arm a locate while own smooth scroll is still in flight; low-FPS mid-flight own scroll frames must not cancel it or trigger hold.
      await act(async () => {
        navigateToPlayerSection(
          { bookId: 'b1', chapterId: 'c2', sectionId: 's9', renditionId: r.id },
          () => player.snapshot(),
          env.win.location,
        );
      });
      assert.ok(currentReadAlongLocate());
      await act(async () => {
        mainEl.scrollTop = Math.round(syntheticTarget * 0.4);
        mainEvents.dispatchEvent(new Event('scroll'));
        t.mock.timers.tick(220);
        mainEl.scrollTop = Math.round(syntheticTarget * 0.8);
        mainEvents.dispatchEvent(new Event('scroll'));
      });
      assert.ok(currentReadAlongLocate(), 'low-FPS mid-flight own smooth scroll must not cancel pending locate');
      assert.equal(latestRejoin, null, 'low-FPS mid-flight own smooth scroll must not trigger manual hold');
      mainEl.scrollTo = origScrollTo;
    } finally {
      t.mock.timers.reset();
    }
  } finally {
    env.win.removeEventListener('taleshelf:read-along-rejoin', onRejoin);
    await act(async () => tree?.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-21 P1 regression: same-section ?revision=rev1 to current revision keeps locate alive through real SectionPage+ReadAlong transition across paused/playing, follow ON/OFF, Dock/Full, and explicit current selector', async () => {
  const env = setupDomEnv();
  env.win.history.replaceState(null, '', '/books/b1/chapters/c2/sections/s9?revision=rev1');
  globalThis.CSS = { escape: (s) => s };
  globalThis.Highlight = undefined;

  const paragraphsRev1 = Array.from({ length: 20 }, (_, i) => `旧版第${i + 1}段正文。`);
  const paragraphsRev2 = Array.from({ length: 20 }, (_, i) => `当前第${i + 1}段正文。`);
  const textRev1 = paragraphsRev1.join('\n');
  const textRev2 = paragraphsRev2.join('\n');
  const startsRev2 = [];
  let offset = 0;
  for (const p of paragraphsRev2) {
    startsRev2.push(offset);
    offset += Array.from(p).length + 1;
  }
  const directory = {
    id: 'b1',
    title: '群星之海',
    author: '作者',
    version: 1,
    cover_url: null,
    chapters: [
      {
        id: 'c2',
        title: '第二章',
        version: 1,
        position: 0,
        sections: [
          {
            id: 's9',
            title: '第九节 · 灯塔',
            position: 0,
            version: 1,
            char_count: Array.from(textRev2).length,
            revision_number: 2,
            audio: { state: 'current', rendition_count: 1 },
          },
        ],
      },
    ],
  };
  const sectionDetail = {
    id: 's9',
    book_id: 'b1',
    book_title: '群星之海',
    chapter_id: 'c2',
    chapter_title: '第二章',
    title: '第九节 · 灯塔',
    position: 0,
    version: 1,
    char_count: Array.from(textRev2).length,
    revision_number: 2,
    audio: { state: 'current', rendition_count: 1 },
    current_revision: { id: 'rev2', number: 2, char_count: Array.from(textRev2).length },
    prev: null,
    next: null,
  };
  const renditionCur = {
    id: 'rend-cur',
    revision_id: 'rev2',
    revision_number: 2,
    is_current_revision: true,
    provider_label: '测试',
    model_display_name: 'OmniVoice',
    voice_display_name: '沉稳',
    options: {},
    duration_ms: 60000,
    byte_size: 1000,
    created_at_ms: 1,
    file_url: '/api/v1/audio/rend-cur/file',
  };
  const renditionOld = {
    ...renditionCur,
    id: 'rend-old',
    revision_id: 'rev1',
    revision_number: 1,
    is_current_revision: false,
    file_url: '/api/v1/audio/rend-old/file',
  };
  const audioPayload = {
    section_id: 's9',
    current_revision_id: 'rev2',
    selected_rendition_id: null,
    effective_rendition_id: 'rend-cur',
    items: [renditionCur, renditionOld],
    active_jobs: [],
  };
  const wordsRev2 = startsRev2.map((start, i) => ({
    range: [start, start + Array.from(paragraphsRev2[i]).length],
    start: i * 2.5,
    end: (i + 1) * 2.5,
  }));
  const chunksRev2 = startsRev2.map((start, i) => ({
    range: [start, i + 1 < startsRev2.length ? startsRev2[i + 1] : Array.from(textRev2).length],
    start: i * 2.5,
    end: (i + 1) * 2.5,
  }));
  // Paragraph index 16 covers 40s..42.5s -> currentTime = 42s hits paragraph 16!
  const timingsPayload = {
    version: 1,
    granularity: 'word',
    chunks: chunksRev2,
    words: wordsRev2,
  };
  const timingsHeaders = new Headers({
    'x-rendition-id': 'rend-cur',
    'x-section-id': 's9',
    'x-revision-id': 'rev2',
    'x-current-revision-id': 'rev2',
    'x-alignment-status': 'done',
  });

  let timingReads = 0;
  let textReads = 0;
  let pendingTextResolve = null;
  const api = {
    request: async (path, opts) => {
      if (path === '/sections/{id}') return sectionDetail;
      if (path === '/books/{id}') return directory;
      if (path === '/sections/{id}/text') {
        textReads++;
        const revId = opts?.query?.revision_id;
        if (pendingTextResolve) {
          await new Promise((resolve) => {
            const prev = pendingTextResolve;
            pendingTextResolve = null;
            prev(resolve);
          });
        }
        if (revId === 'rev1') {
          return {
            revision_id: 'rev1',
            number: 1,
            char_count: Array.from(textRev1).length,
            text: textRev1,
          };
        }
        return {
          revision_id: 'rev2',
          number: 2,
          char_count: Array.from(textRev2).length,
          text: textRev2,
        };
      }
      if (path === '/sections/{id}/audio') return audioPayload;
      if (path === '/books/{id}/tts-defaults') {
        return { preset_id: null, reference_voice_id: null, options: {}, preset: null };
      }
      if (path === '/bookmarks') return { items: [], next_cursor: null };
      if (path === '/books/{book_id}/reading-progress') return null;
      return { items: [] };
    },
    requestWithMeta: async (path) => {
      if (path === '/audio/{id}/timings') {
        timingReads++;
        return { body: timingsPayload, headers: timingsHeaders };
      }
      return {
        body: {
          theme: 'light',
          font_family: 'serif',
          font_size: 18,
          line_height: 1.8,
          reader_width: 'medium',
          style: 'reading-room',
          reader_background: 'theme',
          reader_text: 'theme',
          playback_rate: 1,
        },
        etag: '"1"',
      };
    },
  };

  let loadCalls = 0;
  let emitLoadedMetadataOnLoad = false;
  const audioEl = new EventTarget();
  Object.assign(audioEl, {
    dataset: { rendition: 'rend-cur' },
    src: 'https://synthetic/api/v1/audio/rend-cur/file',
    currentSrc: 'https://synthetic/api/v1/audio/rend-cur/file',
    currentTime: 42,
    duration: 60,
    paused: true,
    ended: false,
    seeking: false,
    error: null,
    playbackRate: 1,
    volume: 1,
    pause() {
      this.paused = true;
    },
    play: async () => {
      audioEl.paused = false;
    },
    load() {
      loadCalls++;
      if (emitLoadedMetadataOnLoad && this.src) {
        this.currentSrc = new URL(this.src, 'https://synthetic/').href;
        this.duration = 60;
        queueMicrotask(() => {
          if (this.src) this.dispatchEvent(new Event('loadedmetadata'));
        });
      }
    },
    getAttribute(name) {
      return name === 'src' ? this.src : null;
    },
    removeAttribute(name) {
      if (name === 'src') {
        this.src = '';
        this.currentSrc = '';
      }
    },
  });

  const scrolls = [];
  let activeMain = null;
  let activeParagraphNodes = [];
  const makeParagraphNode = (idx, revisionId, start) => {
    const node = {
      id: `reading-s9-${revisionId}-${start}`,
      dataset: { start: String(start), revision: revisionId },
      index: idx,
      isConnected: true,
      matches: () => false,
      getBoundingClientRect: () => ({
        top: 160 + idx * 125 - (activeMain?.scrollTop ?? 0),
        bottom: 220 + idx * 125 - (activeMain?.scrollTop ?? 0),
        height: 60,
      }),
      focus() {
        env.doc.activeElement = node;
      },
    };
    return node;
  };
  const makeMain = () => {
    const main = {
      id: 'main',
      scrollTop: 0,
      scrollHeight: 4000,
      clientHeight: 600,
      dataset: {},
      matches: () => false,
      getBoundingClientRect: () => ({ top: 0, bottom: 600, height: 600 }),
      scrollTo: (opts) => {
        scrolls.push(opts);
        const max = Math.max(0, main.scrollHeight - main.clientHeight);
        main.scrollTop = Math.max(0, Math.min(opts.top, max));
      },
      focus() {
        env.doc.activeElement = main;
      },
      addEventListener() {},
      removeEventListener() {},
      querySelectorAll: (sel) => (sel === 'p[data-start]' ? activeParagraphNodes : []),
    };
    return main;
  };
  const makeRootDiv = (revisionId) => {
    const starts = revisionId === 'rev2' ? startsRev2 : paragraphsRev1.map((_, i) => i * 10);
    const pNodes = starts.map((s, i) => makeParagraphNode(i, revisionId, s));
    activeParagraphNodes = pNodes;
    return {
      closest: (sel) => (sel === '.section-main' ? activeMain : null),
      matches: () => false,
      querySelectorAll: (sel) => (sel === 'p[data-start]' ? pNodes : []),
      focus() {
        env.doc.activeElement = this;
      },
    };
  };
  let openDialog = null;
  env.doc.body = { id: 'BODY', matches: () => false };
  env.doc.activeElement = env.doc.body;
  env.doc.querySelector = (sel) => {
    if (sel === 'audio:not([data-preview-audio])') return audioEl;
    if (sel === '.section-main') return activeMain;
    if (sel === 'dialog[open]') return openDialog;
    return null;
  };
  env.doc.getElementById = (id) => (id === 'main' ? activeMain : null);

  let player;
  let setPathFn;
  let changePreferences;
  function ShellHarness({ initialFollow }) {
    changePreferences = usePreferences().change;
    const [path, setPath] = React.useState(
      env.win.location.pathname + env.win.location.search,
    );
    setPathFn = setPath;
    player = usePlayer();
    React.useEffect(() => {
      env.ls.setItem('taleshelf:read-along', initialFollow ? 'on' : 'off');
    }, [initialFollow]);
    return React.createElement(
      TrailProvider,
      { path, register() {}, items: [] },
      // The shell owns the book key and SectionPage keys its document by pathname.
      React.createElement(SectionPage, {
        key: 'b1',
        api,
        params: { bookId: 'b1', chapterId: 'c2', sectionId: 's9' },
      }),
    );
  }

  const stopNav = installNavigation(env.win, () => {
    setPathFn?.(env.win.location.pathname + env.win.location.search);
  });

  let tree = null;
  const mountScenario = async ({ followOn, playing, useFull }) => {
    env.ls.setItem('taleshelf:read-along', followOn ? 'on' : 'off');
    env.win.history.replaceState(null, '', '/books/b1/chapters/c2/sections/s9?revision=rev1');
    audioEl.dataset.rendition = 'rend-cur';
    audioEl.src = 'https://synthetic/api/v1/audio/rend-cur/file';
    audioEl.currentSrc = audioEl.src;
    audioEl.currentTime = 42;
    audioEl.paused = !playing;
    loadCalls = 0;
    timingReads = 0;
    scrolls.length = 0;
    activeMain = makeMain();
    openDialog = null;
    env.doc.activeElement = env.doc.body;

    await act(async () => {
      tree = create(
        React.createElement(
          PreferencesProvider,
          { api, actor: 'u1' },
          React.createElement(
            PlayerProvider,
            { api },
            React.createElement(ShellHarness, { initialFollow: followOn }),
          ),
        ),
        {
          createNodeMock(el) {
            if (el.type === 'audio') return audioEl;
            if (el.type === 'div' && el.props.role === 'group') {
              const firstChild = Array.isArray(el.props.children)
                ? el.props.children[0]
                : el.props.children;
              const firstParagraph = Array.isArray(firstChild?.props?.children)
                ? firstChild.props.children[0]
                : firstChild?.props?.children;
              const revId = firstParagraph?.props?.revisionId ?? 'rev2';
              return makeRootDiv(revId);
            }
            if (el.type === 'dialog') {
              const dialog = {
                open: false,
                showModal() {
                  this.open = true;
                  openDialog = dialog;
                },
                close() {
                  this.open = false;
                  if (openDialog === dialog) openDialog = null;
                },
                querySelector: () => null,
                querySelectorAll: () => [],
                contains: () => false,
                focus() {},
                setAttribute() {},
                removeAttribute() {},
              };
              return dialog;
            }
            return {
              getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
              getClientRects: () => [{ width: 10, height: 10 }],
              parentElement: null,
              contains: () => false,
              closest: () => null,
              removeAttribute() {},
              matches: () => false,
              querySelector: () => null,
              querySelectorAll: () => [],
              scrollIntoView() {},
              focus() {},
            };
          },
        },
      );
    });
    await flush();
    await act(async () => {
      player.state = {
        ...player.state,
        phase: playing ? 'playing' : 'paused',
        book: directory,
        queue: [{ id: 's9', title: '第九节 · 灯塔', chapterId: 'c2' }],
        index: 0,
        rendition: renditionCur,
        versions: [renditionCur, renditionOld],
        position: 42,
        duration: 60,
      };
      for (const l of player.listeners) l();
    });
    await flush();

    // Confirm we are viewing historical rev1.
    const mainBefore = tree.root.findByProps({ id: 'main' });
    assert.equal(mainBefore.props['data-reader-revision'], 'rev1');
    assert.equal(timingReads, 0, 'historical rev1 must not fetch timings for rev2 audio');

    if (playing && followOn) {
      const engine = player;
      const before = textReads;
      await act(async () => {
        changePreferences({ style: 'orbit-glass', reader_background: 'ivory', reader_text: 'brown' });
      });
      const column = tree.root.findByProps({ className: 'section-column' });
      assert.equal(column.props.style['--paper'], 'var(--paper-ivory)');
      assert.equal(column.props.style['--paper-text'], 'var(--tone-brown)');
      assert.equal(env.doc.documentElement.dataset.siteStyle, 'orbit-glass');
      assert.equal(tree.root.findByProps({ id: 'main' }), mainBefore);
      assert.equal(textReads, before);
      assert.equal(player, engine);
      assert.equal(audioEl.paused, false);
      assert.equal(audioEl.currentTime, 42);
    }

    // Hold rev2 text fetch briefly so rev1 stays mounted during the first commit after navigation!
    let releaseRev2Text;
    pendingTextResolve = (resolve) => {
      releaseRev2Text = resolve;
    };

    const clickEvent = {
      defaultPrevented: false,
      button: 0,
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      altKey: false,
      preventDefault() {
        this.defaultPrevented = true;
      },
    };
    if (useFull) {
      const expand = tree.root
        .findAllByProps({ 'aria-label': '展开播放器' })
        .find((b) => b.props.className?.includes('player-expand'));
      await act(async () => {
        expand.props.onClick();
      });
      const fullLink = tree.root.findByProps({ className: 'player-full-link' });
      await act(async () => {
        fullLink.props.onClick(clickEvent);
      });
      assert.equal(tree.root.findAllByType(PlayerFull).length, 0, 'PlayerFull closes on click');
    } else {
      const dockLink = tree.root.findByProps({ className: 'title player-title-link' });
      await act(async () => {
        dockLink.props.onClick(clickEvent);
      });
    }
    assert.equal(env.win.location.pathname + env.win.location.search, '/books/b1/chapters/c2/sections/s9');
    assert.ok(
      currentReadAlongLocate(),
      'stale rev1 ReadAlong must NOT consume or clear the new locate request before rev2 loads',
    );

    // Release rev2 load (simulating browser focus drop to BODY and scrollTop=0 while loading <main> was shown) and settle frames.
    activeMain.scrollTop = 0;
    env.doc.activeElement = env.doc.body;
    await act(async () => {
      releaseRev2Text?.();
      await flush();
    });
    await flush();
    await act(async () => {
      env.runFrames();
      env.runFrames();
    });

    const mainAfter = tree.root.findByProps({ id: 'main' });
    assert.equal(mainAfter.props['data-reader-revision'], 'rev2');
    assert.ok(timingReads >= 1, 'rev2 must fetch timings (even when follow is OFF)');
    assert.equal(currentReadAlongLocate(), null, 'locate request is consumed once rev2 locates');
    assert.ok(
      activeMain.scrollTop > 1800 && activeMain.scrollTop < 2200,
      `expected scrollTop near paragraph 16 (~1995px), got ${activeMain.scrollTop}`,
    );
    assert.equal(
      env.doc.activeElement?.index,
      16,
      `expected focus on paragraph 16, got ${env.doc.activeElement?.id ?? env.doc.activeElement}`,
    );
    assert.equal(env.doc.activeElement?.dataset?.revision, 'rev2');
    assert.equal(loadCalls, 0, 'navigation/locate must never reload audio');
    assert.equal(audioEl.currentTime, 42, 'navigation/locate must never seek audio');
    assert.equal(audioEl.paused, !playing, 'navigation/locate must preserve play/pause state');
    assert.equal(env.ls.getItem('taleshelf:read-along'), followOn ? 'on' : 'off');

    return tree;
  };

  try {
    // 1) Paused + follow OFF + Dock link
    tree = await mountScenario({ followOn: false, playing: false, useFull: false });
    await act(async () => tree.unmount());
    tree = null;

    // 2) Paused + follow ON + PlayerFull link
    tree = await mountScenario({ followOn: true, playing: false, useFull: true });
    await act(async () => tree.unmount());
    tree = null;

    // 3) Playing + follow ON + Dock link (previously lost focus to BODY!)
    tree = await mountScenario({ followOn: true, playing: true, useFull: false });

    // 4) Explicit ?revision=rev2 (already confirmed current revision) -> Dock link stays in-place without reloading text.
    await act(async () => {
      navigate('/books/b1/chapters/c2/sections/s9?revision=rev2');
    });
    await flush();
    scrolls.length = 0;
    env.doc.activeElement = env.doc.body;
    const textReadsBefore4 = textReads;
    const historyLenBefore4 = env.win.history.length;
    const dockLink2 = tree.root.findByProps({ className: 'title player-title-link' });
    await act(async () => {
      dockLink2.props.onClick({
        defaultPrevented: false,
        button: 0,
        metaKey: false,
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        preventDefault() {},
      });
    });
    assert.ok(currentReadAlongLocate(), 'confirmed current ?revision=rev2 arms locate immediately');
    assert.equal(textReads, textReadsBefore4, 'confirmed current ?revision=rev2 must not reload section text');
    assert.equal(env.win.history.length, historyLenBefore4, 'confirmed current ?revision=rev2 must not push redundant history');
    await flush();
    await act(async () => {
      env.runFrames();
      env.runFrames();
    });
    assert.equal(currentReadAlongLocate(), null);
    assert.ok(activeMain.scrollTop > 1800 && activeMain.scrollTop < 2200);
    assert.equal(env.doc.activeElement?.index, 16);

    // 5) True mismatch on current rev2 with old-revision audio still degrades cleanly.
    audioEl.dataset.rendition = 'rend-old';
    audioEl.src = 'https://synthetic/api/v1/audio/rend-old/file';
    audioEl.currentSrc = audioEl.src;
    await act(async () => {
      player.state = {
        ...player.state,
        phase: 'paused',
        rendition: renditionOld,
      };
      for (const l of player.listeners) l();
    });
    scrolls.length = 0;
    env.doc.activeElement = env.doc.body;
    await act(async () => {
      tree.root.findByProps({ className: 'title player-title-link' }).props.onClick({
        defaultPrevented: false,
        button: 0,
        metaKey: false,
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        preventDefault() {},
      });
    });
    await flush();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(currentReadAlongLocate(), null, 'true old-audio mismatch clears locate');
    assert.equal(scrolls.length, 0, 'true old-audio mismatch must not scroll');
    assert.notEqual(env.doc.activeElement?.index, 16, 'true old-audio mismatch must not focus paragraph');

    await act(async () => tree.unmount());
    tree = null;

    // 6) Real usePreparedSection + player.prepare() + loadedmetadata lifecycle on ?revision=rev2:
    // Dock/Full × follow ON/OFF must NOT drop ready->idle->ready, must NOT call extra audio.load(),
    // must keep explicit seek clock at 42s, and must focus & scroll to paragraph 16.
    emitLoadedMetadataOnLoad = true;
    const mountPrepared = async ({ url, followOn }) => {
      env.ls.setItem('taleshelf:read-along', followOn ? 'on' : 'off');
      env.win.history.replaceState(null, '', url);
      audioEl.dataset.rendition = '';
      audioEl.src = '';
      audioEl.currentSrc = '';
      audioEl.currentTime = 0;
      audioEl.duration = 0;
      audioEl.paused = true;
      loadCalls = 0;
      timingReads = 0;
      scrolls.length = 0;
      activeMain = makeMain();
      openDialog = null;
      env.doc.activeElement = env.doc.body;
      let mounted;
      await act(async () => {
        mounted = create(
          React.createElement(
            PreferencesProvider,
            { api, actor: 'u1' },
            React.createElement(
              PlayerProvider,
              { api },
              React.createElement(ShellHarness, { initialFollow: followOn }),
            ),
          ),
          {
            createNodeMock(el) {
              if (el.type === 'audio') return audioEl;
              if (el.type === 'div' && el.props.role === 'group') {
                const firstChild = Array.isArray(el.props.children)
                  ? el.props.children[0]
                  : el.props.children;
                const firstParagraph = Array.isArray(firstChild?.props?.children)
                  ? firstChild.props.children[0]
                  : firstChild?.props?.children;
                const revId = firstParagraph?.props?.revisionId ?? 'rev2';
                return makeRootDiv(revId);
              }
              if (el.type === 'dialog') {
                const dialog = {
                  open: false,
                  showModal() {
                    this.open = true;
                    openDialog = dialog;
                  },
                  close() {
                    this.open = false;
                    if (openDialog === dialog) openDialog = null;
                  },
                  querySelector: () => null,
                  querySelectorAll: () => [],
                  contains: () => false,
                  focus() {},
                  setAttribute() {},
                  removeAttribute() {},
                };
                return dialog;
              }
              return {
                getBoundingClientRect: () => ({ height: 64, top: 536, bottom: 600 }),
                getClientRects: () => [{ width: 10, height: 10 }],
                parentElement: null,
                contains: () => false,
                closest: () => null,
                removeAttribute() {},
                matches: () => false,
                querySelector: () => null,
                querySelectorAll: () => [],
                scrollIntoView() {},
                focus() {},
              };
            },
          },
        );
      });
      // Let real SectionPage load + useSectionAudio + usePreparedSection -> player.prepare() -> loadedmetadata settle.
      for (let i = 0; i < 6; i++) await flush();
      assert.equal(player.snapshot().phase, 'ready', `real prepare must reach ready (${url}, follow=${followOn})`);
      assert.equal(player.snapshot().rendition?.id, 'rend-cur');
      await act(async () => {
        player.seek(42);
      });
      assert.equal(audioEl.currentTime, 42);
      assert.equal(player.snapshot().position, 42);
      return mounted;
    };

    const mkClick = () => ({
      defaultPrevented: false,
      button: 0,
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      altKey: false,
      preventDefault() {
        this.defaultPrevented = true;
      },
    });

    for (const useFull of [false, true]) {
      for (const followOn of [false, true]) {
        tree = await mountPrepared({
          url: '/books/b1/chapters/c2/sections/s9?revision=rev2',
          followOn,
        });
        const phases = [];
        const unsub = player.subscribe(() => phases.push(player.snapshot().phase));
        const loadsBefore = loadCalls;
        const textReadsBefore = textReads;
        const historyBefore = env.win.history.length;
        scrolls.length = 0;
        activeMain.scrollTop = 0;
        env.doc.activeElement = env.doc.body;

        if (useFull) {
          const expand = tree.root
            .findAllByProps({ 'aria-label': '展开播放器' })
            .find((b) => b.props.className?.includes('player-expand'));
          await act(async () => {
            expand.props.onClick();
          });
          const fullLink = tree.root.findByProps({ className: 'player-full-link' });
          await act(async () => {
            fullLink.props.onClick(mkClick());
          });
          assert.equal(tree.root.findAllByType(PlayerFull).length, 0);
        } else {
          const dockLink = tree.root.findByProps({ className: 'title player-title-link' });
          await act(async () => {
            dockLink.props.onClick(mkClick());
          });
        }
        await flush();
        await act(async () => {
          env.runFrames();
          env.runFrames();
        });
        unsub();

        const label = `useFull=${useFull}, followOn=${followOn}`;
        assert.equal(player.snapshot().phase, 'ready', `must stay ready (${label})`);
        assert.equal(phases.includes('idle'), false, `must not dip to idle (${label}): ${phases}`);
        assert.equal(phases.includes('loading'), false, `must not re-enter loading (${label}): ${phases}`);
        assert.equal(loadCalls, loadsBefore, `must not call extra audio.load() (${label})`);
        assert.equal(audioEl.currentTime, 42, `must preserve 42s clock (${label})`);
        assert.equal(player.snapshot().position, 42, `must preserve store position (${label})`);
        assert.equal(audioEl.paused, true, `must not start playback (${label})`);
        assert.equal(textReads, textReadsBefore, `must not reload text (${label})`);
        assert.equal(env.win.history.length, historyBefore, `must not push redundant history (${label})`);
        assert.equal(env.doc.activeElement?.index, 16, `must focus paragraph 16 (${label})`);
        assert.ok(
          activeMain.scrollTop > 1800 && activeMain.scrollTop < 2200,
          `must scroll to paragraph 16 (${label}), got ${activeMain.scrollTop}`,
        );
        assert.equal(currentReadAlongLocate(), null);

        await act(async () => tree.unmount());
        tree = null;
      }
    }

    // 7) ResumeCard/Bookmark URL (?revision=rev2&offset=0) preserves prepared ready state & 42s clock and does not jump back to offset 0.
    tree = await mountPrepared({
      url: '/books/b1/chapters/c2/sections/s9?revision=rev2&offset=0',
      followOn: false,
    });
    const loadsBeforeOffset = loadCalls;
    activeMain.scrollTop = 0;
    env.doc.activeElement = env.doc.body;
    await act(async () => {
      tree.root.findByProps({ className: 'title player-title-link' }).props.onClick(mkClick());
    });
    await flush();
    await act(async () => {
      env.runFrames();
      env.runFrames();
    });
    assert.equal(player.snapshot().phase, 'ready');
    assert.equal(loadCalls, loadsBeforeOffset);
    assert.equal(audioEl.currentTime, 42);
    assert.equal(env.doc.activeElement?.index, 16);
    assert.ok(activeMain.scrollTop > 1800 && activeMain.scrollTop < 2200);

    // 8) Guardrails on ?revision=rev2:
    // (a) Edit guard (taleshelf:before-navigate) still fires and blocks until confirmed.
    let deferredTx = null;
    const dirtyGuard = (e) => {
      e.preventDefault();
      deferredTx = e.detail;
    };
    env.win.addEventListener('taleshelf:before-navigate', dirtyGuard);
    await act(async () => {
      tree.root.findByProps({ className: 'title player-title-link' }).props.onClick(mkClick());
    });
    assert.ok(deferredTx, 'edit guard must still intercept navigation on confirmed current ?revision=rev2');
    assert.equal(currentReadAlongLocate(), null, 'locate must remain deferred while edit guard is open');
    deferredTx.cancel();
    env.win.removeEventListener('taleshelf:before-navigate', dirtyGuard);

    // (b) True revision switch (?revision=rev2 -> ?revision=rev1) still releases prepared ownership.
    await act(async () => {
      navigate('/books/b1/chapters/c2/sections/s9?revision=rev1');
    });
    for (let i = 0; i < 4; i++) await flush();
    assert.equal(player.snapshot().phase, 'idle', 'true revision switch to historical rev1 must release preparation');

    // (c) Leaving page (unmounting SectionPage) still releases prepared ownership.
    await act(async () => tree.unmount());
    tree = null;
    tree = await mountPrepared({
      url: '/books/b1/chapters/c2/sections/s9?revision=rev2',
      followOn: false,
    });
    assert.equal(player.snapshot().phase, 'ready');
    const engineRef = player;
    await act(async () => tree.unmount());
    tree = null;
    assert.equal(engineRef.snapshot().phase, 'idle', 'leaving SectionPage must release preparation');
  } finally {
    emitLoadedMetadataOnLoad = false;
    if (tree) await act(async () => tree.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});

test('FE-21 mobile cross-book readAlongJump reports outgoing book true visible offset before scroll reset, preserves nav-scroll exemption, Back restore, degrade reset, and input cancellation', async () => {
  const env = setupDomEnv();
  globalThis.CSS = { escape: (s) => s };
  env.win.innerHeight = 600;
  env.win.history.replaceState(null, '', '/books/bookA/chapters/cA/sections/sA');
  // Mobile document-scroll layout: .section-main is not an element scroll container.
  globalThis.getComputedStyle = () => ({ overflowY: 'visible', bottom: '22px' });

  const makeMobileMain = (path, revisionId) => {
    const paragraphs = [
      { dataset: { start: '0' }, getBoundingClientRect: () => ({ top: 60 - env.win.scrollY, bottom: 200 - env.win.scrollY }) },
      { dataset: { start: '150' }, getBoundingClientRect: () => ({ top: 200 - env.win.scrollY, bottom: 450 - env.win.scrollY }) },
      { dataset: { start: '300' }, getBoundingClientRect: () => ({ top: 450 - env.win.scrollY, bottom: 750 - env.win.scrollY }) },
      { dataset: { start: '500' }, getBoundingClientRect: () => ({ top: 750 - env.win.scrollY, bottom: 1100 - env.win.scrollY }) },
    ];
    return {
      id: 'main',
      scrollTop: 0,
      dataset: {
        readerPath: path,
        readerSelector: '',
        readerRevision: revisionId,
        readerCurrent: 'true',
      },
      getBoundingClientRect: () => ({ top: 60 - env.win.scrollY, bottom: 1200 - env.win.scrollY, height: 1140 }),
      getClientRects: () => [{ width: 320, height: 600 }],
      matches: () => false,
      closest: () => null,
      querySelectorAll: (sel) => (sel === 'p[data-start]' ? paragraphs : []),
      focus() {
        env.doc.activeElement = this;
        env.doc.dispatchEvent(new Event('focusin'));
      },
    };
  };

  let currentMain = makeMobileMain('/books/bookA/chapters/cA/sections/sA', 'revA');
  env.doc.querySelector = (sel) => (sel === '.section-main' ? currentMain : null);
  env.doc.getElementById = (id) => (id === 'main' ? currentMain : null);

  const progressPuts = [];
  const api = {
    async request(path, init) {
      if (path === '/books/{book_id}/reading-progress' && init?.method === 'PUT') {
        const body = JSON.parse(init.body);
        progressPuts.push({
          bookId: init.pathParams.book_id,
          sectionId: body.section_id,
          revisionId: body.revision_id,
          charOffset: body.char_offset,
          clientTsMs: body.client_ts_ms,
          keepalive: !!init.keepalive,
        });
        return {};
      }
      throw new Error(`unexpected api call ${path}`);
    },
  };

  const makeSnapshot = (bookId, chapterId, sectionId, revisionId) => ({
    directory: { id: bookId, title: bookId, author: 'A', version: 1, cover_url: null, chapters: [] },
    section: {
      id: sectionId,
      book_id: bookId,
      chapter_id: chapterId,
      chapter_title: '章',
      title: sectionId,
      position: 0,
      version: 1,
      current_revision: { id: revisionId, number: 1, char_count: 600, created_at: '2026-01-01T00:00:00Z' },
      prev: null,
      next: null,
    },
    body: { revision_id: revisionId, number: 1, char_count: 600, text: 'a\nb\nc\nd', created_at: '2026-01-01T00:00:00Z' },
  });
  const snapA = makeSnapshot('bookA', 'cA', 'sA', 'revA');
  const snapB = makeSnapshot('bookB', 'cB', 'sB', 'revB');

  function BookReader({ snapshot }) {
    useReadingPosition(api, snapshot, false, true);
    return React.createElement('div', { 'data-book': snapshot.section.book_id });
  }

  let notifyRoute = null;
  function MiniShell() {
    const [route, setRoute] = React.useState(() => env.win.location.pathname);
    notifyRoute = () => setRoute(env.win.location.pathname);
    if (route === '/books/bookA/chapters/cA/sections/sA') {
      currentMain = makeMobileMain(route, 'revA');
      return React.createElement(BookReader, { key: route, snapshot: snapA });
    }
    currentMain = makeMobileMain(route, 'revB');
    return React.createElement(BookReader, { key: route, snapshot: snapB });
  }

  const stopNav = installNavigation(env.win, () => notifyRoute?.());
  let tree;
  try {
    resetReadAlongLocate();
    await act(async () => {
      tree = create(React.createElement(MiniShell));
    });

    // Helper: set Book A at scrollY=650 (first visible paragraph is data-start=300) and record baseline PUT.
    const reportBookAAt650 = async () => {
      progressPuts.length = 0;
      env.win.scrollY = 650;
      env.doc.visibilityState = 'hidden';
      await act(async () => {
        env.doc.dispatchEvent(new Event('visibilitychange'));
      });
      env.doc.visibilityState = 'visible';
      const bookAPuts = progressPuts.filter((p) => p.bookId === 'bookA');
      assert.equal(bookAPuts.length, 1);
      assert.equal(bookAPuts[0].charOffset, 300, 'baseline PUT at scrollY=650 reports offset 300');
    };

    // 1) Control: normal cross-book navigation reports 300 -> 300 and resets scroll on rAF.
    await reportBookAAt650();
    await act(async () => {
      navigate('/books/bookB/chapters/cB/sections/sB');
    });
    const normalBookAPuts = progressPuts.filter((p) => p.bookId === 'bookA');
    assert.deepEqual(
      normalBookAPuts.map((p) => p.charOffset),
      [300, 300],
      'normal mobile cross-book navigation preserves offset 300 on unmount',
    );
    await act(async () => {
      env.runFrames();
    });
    assert.equal(env.win.scrollY, 0, 'normal navigation resets scroll to 0 after unmount');

    // Back to Book A restores scrollY=650.
    await act(async () => {
      env.win.history.go(-1);
      await flush();
    });
    await act(async () => {
      env.runFrames();
    });
    assert.equal(env.win.location.pathname, '/books/bookA/chapters/cA/sections/sA');
    assert.equal(env.win.scrollY, 650, 'Back to Book A restores scrollY=650');

    // 2) Player title cross-book jump (readAlongJump: true) must ALSO report 300 -> 300 (never 300 -> 0),
    // then reset scrollY to 0 on the navigation frame, and still restore Book A scrollY=650 on Back.
    await reportBookAAt650();
    await act(async () => {
      const result = navigateToPlayerSection(
        { bookId: 'bookB', chapterId: 'cB', sectionId: 'sB', renditionId: 'rend-B' },
        undefined,
        env.win.location,
      );
      assert.equal(result, 'committed');
    });
    const titleBookAPuts = progressPuts.filter((p) => p.bookId === 'bookA');
    assert.ok(titleBookAPuts.length >= 2, 'Book A should report on unmount');
    assert.equal(
      titleBookAPuts.at(-1).charOffset,
      300,
      `title cross-book jump must report final Book A offset 300 (got ${titleBookAPuts.map((p) => p.charOffset).join(' -> ')})`,
    );
    assert.ok(
      titleBookAPuts.at(-1).clientTsMs > titleBookAPuts[0].clientTsMs,
      'unmount report carries strictly increasing client_ts_ms',
    );
    assert.ok(currentReadAlongLocate(), 'locate request stays armed for Book B');

    // Even if degrade focuses #main (emitting focusin) before the navigation rAF, scrollY must still reset to 0.
    currentMain.focus();
    await act(async () => {
      env.runFrames();
    });
    assert.equal(env.win.scrollY, 0, 'cross-book readAlongJump resets stale scrollY to 0 on navigation frame');

    // Back to Book A still restores captured scrollY=650.
    clearReadAlongLocate();
    await act(async () => {
      env.win.history.go(-1);
      await flush();
    });
    await act(async () => {
      env.runFrames();
    });
    assert.equal(env.win.location.pathname, '/books/bookA/chapters/cA/sections/sA');
    assert.equal(env.win.scrollY, 650, 'Back after title cross-book jump restores Book A scrollY=650');

    // 3) Real user scroll input before the navigation rAF prevents the deferred reset from yanking scroll back to 0.
    await reportBookAAt650();
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'bookB', chapterId: 'cB', sectionId: 'sB', renditionId: 'rend-B' },
        undefined,
        env.win.location,
      );
    });
    assert.equal(progressPuts.filter((p) => p.bookId === 'bookA').at(-1).charOffset, 300);
    env.doc.dispatchEvent(new Event('touchstart'));
    env.win.scrollY = 920;
    await act(async () => {
      env.runFrames();
    });
    assert.equal(env.win.scrollY, 920, 'real user input before navigation rAF must not be yanked back to 0');

    // 4) Canonical chapter replace (preserveView: true, readAlongJump: true) before navigation rAF preserves pending scroll reset.
    clearReadAlongLocate();
    await act(async () => {
      env.win.history.go(-1);
      await flush();
      env.runFrames();
    });
    env.win.scrollY = 650;
    await act(async () => {
      navigateToPlayerSection(
        { bookId: 'bookB', chapterId: 'cB-old', sectionId: 'sB', renditionId: 'rend-B' },
        undefined,
        env.win.location,
      );
      const prevVisit = navigationVisit().id;
      navigate('/books/bookB/chapters/cB/sections/sB', {
        replace: true,
        preserveView: true,
        readAlongJump: true,
        onCommit: (nextVisit) => preserveReadAlongLocate(prevVisit, nextVisit, 'sB'),
      });
    });
    await act(async () => {
      env.runFrames();
    });
    assert.equal(env.win.scrollY, 0, 'canonical chapter replace before rAF still resets stale scrollY to 0');
  } finally {
    if (tree) await act(async () => tree.unmount());
    resetReadAlongLocate();
    stopNav();
    env.restore();
  }
});
