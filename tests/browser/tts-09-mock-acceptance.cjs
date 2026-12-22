const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {chromium} = require('playwright-core');
const {executablePath} = require('./design-compare.cjs');
const {configurePreset,api, login, until, mock, done, generate, fixture, hash, sectionUrl, row, audio, playing, Run, origin, out} = require('./tts-09-support.cjs');
const stateFile = path.join(out, 'fixture-state.json');
const saveState = state => fs.writeFileSync(stateFile, JSON.stringify(state, null, 2));
const sheet = page => page.getByRole('dialog', {name: '生成本节音频', exact: true});
const keyboard = async (page, locator, key = 'Enter') => {
  await locator.waitFor();
  await until(page, async () => {
    if (!await locator.isEnabled()) return false;
    // Model/voice reads can replace the control between enabled and focus.
    await locator.focus();
    return locator.evaluate(n => n === document.activeElement && !n.matches(':disabled'));
  }, Boolean, 30000);
  await page.keyboard.press(key);
};

async function primary(page, run) {
  const state = {providers: [], models: [], sections: [], longJobs: []};
  await run.scenario('sources', async () => {
    const specs = [
      ['minimax', 'MiniMax（模拟）', 8101, 'MiniMax 云端 需要 API key', ['speech-2.8-hd', 'speech-2.8-turbo'], 3000, 9000],
      ['xai', 'Grok（模拟）', 8102, 'xAI Grok 云端 需要 API key', ['grok-tts'], 3000, 15000],
      ['voicestudio', '家里 PC VoiceStudio（模拟）', 3901, 'VoiceStudio（本地） 内网电脑 通常需要 VoiceStudio 的 API key', ['omnivoice', 'qwen3-tts'], 240, 4000],
    ];
    for (const [kind, label, port, radio, keys, chunk, cap] of specs) {
      await mock(page, kind);
      await page.goto(origin + '/admin/providers');
      await keyboard(page, page.getByRole('button', {name: '添加来源', exact: true}));
      const dialog = page.getByRole('dialog');
      await keyboard(page, dialog.getByRole('radio', {name: radio, exact: true}), 'Space');
      await dialog.getByLabel('名称', {exact: true}).fill(label);
      await dialog.getByLabel('地址', {exact: true}).fill(`http://mock-tts:${port}`);
      await dialog.getByLabel('API key', {exact: true}).fill('mock-key');
      await keyboard(page, dialog.getByRole('button', {name: '保存并测试连接', exact: true}));
      await page.waitForURL('**/admin/providers/*');
      await page.locator('.preset-list').waitFor();
      const id = page.url().split('/').at(-1);
      for (const [name, suffix] of [['测试连接', 'test'], ['刷新目录', 'refresh']]) {
        const response = page.waitForResponse(r => r.request().method() === 'POST' && r.url().endsWith(`/providers/${id}/${suffix}`));
        await keyboard(page, page.getByRole('button', {name, exact: true}));
        assert.equal((await response).status(), 200);
      }
      const models = (await api(page, 'GET', `/admin/tts/providers/${id}/models`)).items;
      for (const key of keys) {
        const model = models.find(m => m.model_key === key); assert.ok(model, key);
        state.models.push({...await configurePreset(page,model,{voice_key:kind==='minimax'?'旁白_温柔':kind==='xai'?'eve':model.studio_policy?.voice==='reference'?'demo0001':'default'}),kind,provider_id:id});
      }

      const provider = await api(page, 'GET', `/admin/tts/providers/${id}`);
      assert.equal(provider.chunk_chars, chunk); assert.equal(provider.health_status, 'ok');
      if (kind === 'voicestudio') {
        assert.equal(provider.max_concurrency, 1);
        assert.equal(provider.settings.auth_header ?? 'bearer', 'bearer');
        await keyboard(page,page.getByRole('button',{name:'编辑连接',exact:true}));assert.equal(await page.getByLabel('鉴权方式', {exact: true}).inputValue(), 'bearer');await page.getByRole('dialog').getByRole('button',{name:'关闭',exact:true}).click();
      }
      state.providers.push({...provider, cap});
      await run.shots(page, `source-${kind}`, 'provider', false);
    }
    await page.goto(origin + '/admin/providers'); await page.locator('.p0-prow').first().waitFor();
    await run.shots(page, 'sources', 'providers', false);
    saveState(state);
    return state.providers.map(p => ({kind: p.kind, label: p.label, chunk_chars: p.chunk_chars, cap: p.cap, concurrency: p.max_concurrency}));
  });
  await run.scenario('structure', async () => {
    const root = path.join(out, 'fixtures', 'TTS-09 示例作者书');
    const folder = path.join(root, '第一卷_合成中央诸国篇I');
    fs.mkdirSync(folder, {recursive: true});
    for (let i = 0; i < 18; i++) {
      const length = [4732, 12399, 36203][i] ?? (i < 8 ? 2400 : 700);
      const title = `${String(i + 1).padStart(3, '0')}_合成${['序章', '异世界', '结界之外'][i] ?? (i === 14 ? '终章' : '章节' + (i + 1))}`;
      fs.writeFileSync(path.join(folder, title + '.txt'), fixture(length, i + 1));
    }
    await page.goto(origin + '/import/new');
    await page.getByLabel('选择文件夹', {exact: true}).setInputFiles(root);
    await page.getByLabel('作者', {exact: true}).fill('合成作者');
    await run.shots(page, 'folder-import-plan', 'import', false);
    await keyboard(page, page.getByRole('button', {name: '开始上传', exact: true}));
    await page.waitForURL('**/import/*');
    const commit = page.getByRole('button', {name: '完成导入', exact: true});
    await until(page, () => commit.isEnabled(), Boolean);
    await run.shots(page, 'folder-import-review', 'import-review', false);
    const committed = page.waitForResponse(r => r.request().method() === 'POST' && /\/imports\/[^/]+\/commit$/.test(new URL(r.url()).pathname));
    await keyboard(page, commit);
    const response = await committed; assert.equal(response.status(), 201);
    let book = await response.json();
    state.book = book.id; state.chapter = book.chapters[0].id;
    assert.equal(book.chapters.length, 1); assert.equal(book.chapters[0].sections.length, 18);
    for (const [i, summary] of book.chapters[0].sections.entries()) {
      const length = [4732, 12399, 36203][i] ?? (i < 8 ? 2400 : 700);
      const section = await api(page, 'GET', `/sections/${summary.id}`);
      assert.equal(section.current_revision.char_count, length);
      assert.equal((await api(page, 'GET', `/sections/${summary.id}/text`)).text, fixture(length, i + 1));
      state.sections.push({...section, fixture_length: length, fixture_sha256: hash(fixture(length, i + 1))});
    }
    const before = state.sections.map(s => s.current_revision.id), last = state.sections[14];
    const edited = await api(page, 'POST', `/sections/${last.id}/revisions`, {
      base_revision_id: last.current_revision.id, text: fixture(700, 15) + '\n合成修订第二版。',
    });
    assert.equal(edited.current_revision.number, 2);
    for (let i = 0; i < 18; i++) {
      const current = await api(page, 'GET', `/sections/${state.sections[i].id}`);
      if (i !== 14) assert.equal(current.current_revision.id, before[i]);
    }
    book = await api(page, 'GET', `/books/${state.book}`);
    assert.deepEqual(book.chapters[0].sections.map(s => s.id), state.sections.map(s => s.id));
    await page.goto(origin + `/books/${state.book}`); await page.locator('.p0-srow').nth(17).waitFor();
    await run.shots(page, 'book-18-sections', 'book');
    await page.goto(sectionUrl(state)(state.sections[2]));
    await page.getByRole('heading', {name: state.sections[2].title, exact: true}).first().waitFor();
    await run.shots(page, 'long-section', 'section');
    saveState(state);
    return {chapters: 1, sections: 18, first_lengths: state.sections.slice(0, 3).map(s => s.fixture_length), edited_section: 15, other_revisions_unchanged: true, actual_folder_import_with_synthetic_files: true};
  });
  await run.scenario('auditions', async () => {
    const hdModel=state.models.find(m=>m.model_key==='speech-2.8-hd');
    state.auditionPresets={};
    for(const [voice,name]of [['Calm_Woman','平静女声'],['Deep_Voice_Man','低沉男声'],['my-clone-01','my-clone-01']])state.auditionPresets[name]=await configurePreset(page,hdModel,{voice_key:voice,name:hdModel.display_name+' · '+name,warm:false});
    saveState(state);
    await page.getByRole('button', {name: '生成本节音频', exact: true}).click();
    const dialog = sheet(page), played = [];
    for (const model of state.models) {
      const button = dialog.getByRole('button', {name: new RegExp(`^试听：${model.display_name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} ·`)}).first();
      await keyboard(page, button);
      await page.waitForFunction(() => { const a = document.querySelector('audio[data-preview-audio]'); return a && !a.paused && a.readyState >= 2; });
      played.push({model: model.model_key, src: await page.locator('audio[data-preview-audio]').getAttribute('src')});
      await dialog.locator('.p0-demo.playing').first().click();
    }
    const hd = state.models.find(m => m.model_key === 'speech-2.8-hd');
    await keyboard(page, dialog.locator(`[data-preset="${hd.generation_preset_id}"]`));
    for (const name of ['平静女声', '低沉男声', 'my-clone-01']) {
      const button = dialog.getByRole('button', {name: `试听：${hd.display_name} · ${name}`, exact: true});
      const submitted = page.waitForResponse(r => r.request().method() === 'POST' && r.url().endsWith('/tts/demos'));
      await keyboard(page, button);
      const requested = await (await submitted).json();
      const ready = await until(page, () => api(page, 'GET', `/tts/demos/${requested.id}`), d => d.status === 'ready');
      await button.waitFor();
      // The first request prepares a voice; explicit Play starts the ready clip.
      if (!(await page.locator('audio[data-preview-audio]').evaluate(a => !a.paused))) await keyboard(page, button);
      await page.waitForFunction(() => !document.querySelector('audio[data-preview-audio]').paused);
      assert.equal(await page.locator('audio[data-preview-audio]').getAttribute('src'), ready.file_url);
      played.push({voice: name, src: await page.locator('audio[data-preview-audio]').getAttribute('src')});
      await dialog.locator('.p0-demo.playing').first().click();
    }
    await run.shots(page, 'five-models-three-voices', 'generate');
    await page.keyboard.press('Escape');
    return {played};
  });
  await run.scenario('long-generation', async () => {
    for (const [index, key] of ['speech-2.8-hd', 'grok-tts', 'omnivoice'].entries()) {
      const model = state.models.find(m => m.model_key === key), section = state.sections[index];
      assert.equal((await page.request.post('http://mock-tts:8199/__mock/reset')).status(), 204);
      for (const target of ['minimax', 'xai', 'voicestudio']) await mock(page, target);
      await page.goto(sectionUrl(state)(section));
      await keyboard(page, page.getByRole('button', {name: '生成本节', exact: true}));
      await keyboard(page, sheet(page).locator(`[data-preset="${model.generation_preset_id}"]`));
      const [response] = await Promise.all([
        page.waitForResponse(r => r.request().method() === 'POST' && r.url().endsWith(`/sections/${section.id}/generate`)),
        keyboard(page, sheet(page).getByRole('button', {name: '加入生成队列', exact: true})),
      ]);
      assert.equal(response.status(), 201);
      const job = await response.json(); assert.equal(job.provider_id, model.provider_id);
      assert.equal(job.model_display_name, model.display_name);
      await sheet(page).waitFor({state: 'hidden'});
      const complete = await done(page, job.id);
      assert.equal(complete.chunks_done, complete.chunks_total); assert.equal(complete.chars_done, section.fixture_length);
      const renditions = await api(page, 'GET', `/sections/${section.id}/audio`);
      assert.ok(renditions.items.some(r => r.id === complete.result_rendition_id));
      const observed = await (await page.request.get(`http://mock-tts:8199/__mock/requests?target=${model.kind}`)).json();
      const speechPath = {minimax: '/v1/t2a_v2', xai: '/v1/tts', voicestudio: '/v1/audio/speech'}[model.kind];
      const requests = observed.items.filter(r => r.path === speechPath);
      assert.equal(requests.length, complete.chunks_total);
      // The merged worker trims only each chunk's boundary whitespace before
      // synthesis. The read-only verifier reconstructs these exact wire spans.
      assert.ok(requests.reduce((n, r) => n + r.char_count, 0) <= section.fixture_length);
      assert.ok(requests.every(r => r.char_count <= state.providers.find(p => p.id === model.provider_id).chunk_chars));
      state.longJobs.push({section: section.id, revision: section.current_revision.id, length: section.fixture_length,
        sha256: section.fixture_sha256, provider: model.kind, model_key: model.model_key, job: complete, mock_speech_requests: requests});
      saveState(state);
    }
    await api(page, 'PUT', `/books/${state.book}/tts-defaults`, {
      preset_id: state.models[0].generation_preset_id,
    });
    await page.goto(sectionUrl(state)(state.sections[0])); await page.locator('.p0-version').first().waitFor();
    await run.shots(page, 'section-published', 'section');
    return state.longJobs.map(j => ({provider: j.provider, input_scalars: j.length, chunks_total: j.job.chunks_total, chars_done: j.job.chars_done, rendition: j.job.result_rendition_id}));
  });
  await run.scenario('queue-controls', async () => {
    const model = state.models.find(m => m.model_key === 'omnivoice');
    await mock(page, 'voicestudio', {latency_ms: 10000});
    await page.goto(origin + '/queue');
    // The active-empty page intentionally has no global pause control. Hold admission before seeding.
    await api(page, 'POST', '/queue/pause');
    const jobs = [];
    for (const section of state.sections.slice(3, 8)) jobs.push(await generate(page, section, model));
    state.queueJobs = jobs; saveState(state);
    // API fixture seeding does not emit the app's queue refresh event. Reload
    // explicitly instead of racing the empty queue's 30-second idle poll.
    await page.reload();
    await page.getByRole('button', {name: '继续排队', exact: true}).waitFor();
    const moved = jobs.at(-1), section = state.sections[7];
    const handle = row(page, moved.id).locator('.p0-handle');
    await handle.waitFor();
    assert.equal(await handle.getAttribute('aria-label'), `移动 ${section.title}`);
    assert.equal(await handle.evaluate(n => n.closest('[data-job-id]')?.dataset.jobId), moved.id);
    await handle.waitFor(); await keyboard(page, handle, 'Space');
    for (let i = 0; i < 4; i++) await page.keyboard.press('ArrowUp');
    const orderWrite = page.waitForResponse(r => r.request().method() === 'PUT' && r.url().endsWith('/queue/order'));
    await page.keyboard.press('Enter'); assert.equal((await orderWrite).status(), 200);
    const order = (await api(page, 'GET', '/queue')).active.map(j => j.id);
    assert.deepEqual(order, [moved.id, ...jobs.slice(0, 4).map(j => j.id)]);
    await run.shots(page, 'queue-paused-reordered', 'queue');
    const speechRequests = async () => (await (await page.request.get('http://mock-tts:8199/__mock/requests?target=voicestudio')).json()).items.filter(r => r.path === '/v1/audio/speech');
    const beforeRequests = (await speechRequests()).length;
    await keyboard(page, page.getByRole('button', {name: '继续排队', exact: true}));
    // Ordinary mock latency holds the second chunk in flight during all captures.
    // The first request already sampled 10s; subsequent requests sample 90s.
    // This spans the capture set and still permits the real boundary pause.
    // No routes, queue responses, worker settings or production clocks are changed.
    await until(page, speechRequests, requests => requests.length === beforeRequests + 1);
    await mock(page, 'voicestudio', {latency_ms: 90000});
    await until(page, () => api(page, 'GET', `/jobs/${moved.id}`), j => j.status === 'running' && j.chunks_done === 1);
    for (const job of jobs.slice(0, 4)) assert.equal((await api(page, 'GET', `/jobs/${job.id}`)).status, 'queued');
    const progress = (await api(page, 'GET', '/queue')).active;
    for (const job of progress.filter(j => j.status === 'queued')) {
      assert.ok(job.position >= 1 && job.eta_seconds >= 0, JSON.stringify(job));
    }
    const running = progress.find(j => j.id === moved.id);
    assert.ok(running.chunks_done >= 1 && running.chunks_total > running.chunks_done && running.eta_seconds > 0);
    const captures = [];
    const renderedProgress = async viewport => {
      const expectedRows = [running, ...progress.filter(j => j.status === 'queued')];
      await until(page, async () => {
        const observations = [];
        for (const job of expectedRows) {
          const item = row(page, job.id);
          if (!await item.isVisible()) return false;
          const observation = await item.evaluate(n => {
            const bar = n.querySelector('[role=progressbar]');
            return {id: n.dataset.jobId, status: n.dataset.status, text: n.innerText,
              ratio: n.querySelector('.status .muted')?.textContent,
              percent: bar ? Number(bar.getAttribute('aria-valuenow')) : null,
              barWidth: bar?.firstElementChild.getBoundingClientRect().width ?? 0};
          });
          if (job.id === moved.id) {
            if (observation.status !== 'running' || !observation.text.includes('生成中') ||
                observation.ratio !== `1 / ${running.chunks_total} 块` ||
                !(observation.percent > 0 && observation.percent < 100 && observation.barWidth > 0) ||
                !/预计还要 \d+ 分钟/.test(observation.text)) return false;
          } else if (observation.status !== 'queued' || observation.ratio !== `第 ${job.position} 位` ||
              !/预计 \d+ 分钟后开始/.test(observation.text)) return false;
          observations.push(observation);
        }
        return observations;
      }, Boolean, 30000).then(rows => captures.push({...viewport, rows}));
      const held = (await api(page, 'GET', '/queue')).active;
      assert.equal(held.find(j => j.id === moved.id).chunks_done, 1);
      assert.equal(held.filter(j => j.status === 'queued').length, 4);
    };
    await run.shots(page, 'queue-progress-position-eta', 'queue', true, true, renderedProgress);
    await keyboard(page, row(page, moved.id).getByRole('button', {name: `暂停 ${section.title}`, exact: true}));
    const paused = await until(page, () => api(page, 'GET', `/jobs/${moved.id}`), j => j.status === 'paused');
    await mock(page, 'voicestudio', {latency_ms: 1800});
    await keyboard(page, row(page, moved.id).getByRole('button', {name: `继续 ${section.title}`, exact: true}));
    await until(page, () => api(page, 'GET', `/jobs/${moved.id}`), j => j.status === 'running');
    await keyboard(page, row(page, moved.id).getByRole('button', {name: `取消 ${section.title}`, exact: true}));
    const canceled = await until(page, () => api(page, 'GET', `/jobs/${moved.id}`), j => j.status === 'canceled');
    for (const job of jobs.slice(0, 4)) await done(page, job.id);
    await mock(page, 'voicestudio');
    state.queueJobs = jobs; saveState(state);
    return {order, first_running: moved.id, other_jobs_queued_at_first_start: true, progress, captures,
      capture_fixture: 'ordinary mock first-request 10000ms, subsequent-request 90000ms latency; held at 1 chunk; pause takes effect at the actual chunk boundary',
      paused_chunks: paused.chunks_done, canceled_status: canceled.status, keyboard: 'pause/resume all; Space/arrows/Enter reorder; individual pause/resume/cancel'};
  });
  await run.scenario('offline', async () => {
    const model = state.models.find(m => m.model_key === 'omnivoice');
    await mock(page, 'voicestudio', {offline: true});
    const job = await generate(page, state.sections[8], model);
    const provider = await until(page, () => api(page, 'GET', `/admin/tts/providers/${model.provider_id}`), p => p.health_status === 'offline');
    await page.goto(origin + '/queue'); await row(page, job.id).getByText('来源离线', {exact: true}).waitFor();
    await run.shots(page, 'queue-offline', 'queue');
    await mock(page, 'voicestudio');
    const complete = await done(page, job.id);
    return {job: job.id, provider_status: provider.health_status, automatically_resumed: complete.status};
  });
  await run.scenario('busy-retry', async () => {
    const model = state.models.find(m => m.model_key === 'speech-2.8-hd');
    await mock(page, 'minimax', {fail_next: [{kind: 'biz_1002', times: 2}]});
    const job = await generate(page, state.sections[9], model);
    const retry = await until(page, () => api(page, 'GET', `/jobs/${job.id}`), j => j.status === 'retry_wait');
    await page.goto(origin + '/queue'); await row(page, job.id).getByText('等待重试', {exact: true}).waitFor();
    await run.shots(page, 'queue-retry', 'queue');
    const complete = await done(page, job.id);
    const observations = await (await page.request.get('http://mock-tts:8199/__mock/requests?target=minimax')).json();
    const requests = observations.items.filter(r => r.path === '/v1/t2a_v2');
    assert.equal(requests.length, 3);
    state.retryJob = job.id; state.retryRequests = requests; saveState(state);
    return {job: job.id, intermediate: retry.status, error: retry.error_code, final: complete.status, synthesis_requests: 3,
      first_attempt_scalars: requests[0].char_count, retry_attempt_scalars: requests.slice(1).reduce((n, r) => n + r.char_count, 0), real_backoff_not_modified: true};
  });
  await run.scenario('invalid-key', async () => {
    const model = state.models.find(m => m.model_key === 'grok-tts'), id = model.provider_id;
    let provider = await api(page, 'GET', `/admin/tts/providers/${id}`);
    await api(page, 'PATCH', `/admin/tts/providers/${id}`, {secret: 'synthetic-wrong-key'}, {'If-Match': `"${provider.version}"`});
    const job = await generate(page, state.sections[10], model);
    provider = await until(page, () => api(page, 'GET', `/admin/tts/providers/${id}`), p => p.health_status === 'auth_failed');
    const queued = await api(page, 'GET', `/jobs/${job.id}`); assert.equal(queued.status, 'queued');
    await page.goto(origin + '/queue'); await row(page, job.id).getByText('来源密钥无效', {exact: true}).waitFor();
    await run.shots(page, 'queue-key-invalid', 'queue');
    await api(page, 'PATCH', `/admin/tts/providers/${id}`, {secret: 'mock-key'}, {'If-Match': `"${provider.version}"`});
    await api(page, 'POST', `/admin/tts/providers/${id}/test`);
    const complete = await done(page, job.id);
    return {provider: provider.health_status, job_when_invalid: queued.status, final: complete.status};
  });
  saveState(state);
}

async function lifecycle(page, run) {
  const state = JSON.parse(fs.readFileSync(stateFile)), url = sectionUrl(state);
  await run.scenario('continuous-playback', async () => {
    await page.goto(url(state.sections[0]));
    await keyboard(page, page.locator('.section-audio-main > button')); await playing(page);
    const transitions = [];
    for (const index of [1, 2]) {
      await audio(page).evaluate(a => { a.currentTime = a.duration - 0.2; });
      await page.waitForFunction(id => document.querySelector('audio:not([data-preview-audio])')?.dataset.rendition === id, state.longJobs[index].job.result_rendition_id);
      await playing(page); transitions.push(state.sections[index].title);
    }
    await run.shots(page, 'continuous-long-third', 'section');
    // Queue scenarios generated sections 4–7 and canceled section 8. Continue
    // through the same imported book to its genuine missing-audio boundary.
    for (const section of state.sections.slice(3, 7)) {
      const versions = await api(page, 'GET', `/sections/${section.id}/audio`);
      assert.ok(versions.effective_rendition_id);
      await audio(page).evaluate(a => { a.currentTime = a.duration - 0.2; });
      await page.waitForFunction(id => document.querySelector('audio:not([data-preview-audio])')?.dataset.rendition === id, versions.effective_rendition_id);
      await playing(page); transitions.push(section.title);
    }
    const missing = state.sections[7];
    assert.equal((await api(page, 'GET', `/sections/${missing.id}/audio`)).items.length, 0);
    await audio(page).evaluate(a => { a.currentTime = a.duration - 0.2; });
    await page.getByText(`下一节「${missing.title}」还没有音频`, {exact: true}).waitFor();
    assert.equal(await audio(page).evaluate(a => a.paused), true);
    await run.shots(page, 'player-missing-next', 'section');
    await keyboard(page, page.getByRole('button', {name: '生成', exact: true}));
    await sheet(page).waitFor();
    await keyboard(page, sheet(page).getByRole('button', {name: '加入生成队列', exact: true}));
    await sheet(page).waitFor({state: 'hidden'});
    await page.getByText('下一节已生成', {exact: true}).waitFor({timeout: 45000});
    await keyboard(page, page.getByRole('button', {name: '继续播放', exact: true})); await playing(page);
    await page.getByLabel('播放速度', {exact: true}).selectOption('1.5');
    await page.waitForFunction(() => document.querySelector('audio:not([data-preview-audio])').playbackRate === 1.5);
    await audio(page).evaluate(a => { a.currentTime = 10; });
    await page.getByRole('button', {name: '暂停', exact: true}).click();
    await until(page, () => api(page, 'GET', `/books/${state.book}/listening`), p => p.position_ms >= 9000);
    await page.reload(); await page.goto(origin + `/books/${state.book}`);
    // The shipped book page now exposes reading entry rather than the retired
    // direct listening CTA. Follow its real directory link to the persisted
    // listening section, then activate the reader's native playback action.
    const savedListening=await api(page,'GET',`/books/${state.book}/listening`);
    await keyboard(page,page.locator(`a[href$="/sections/${savedListening.section_id}"]`).first());
    await keyboard(page,page.locator('.section-audio-main > button').first());await playing(page);
    const resume = await audio(page).evaluate(a => ({time: a.currentTime, rate: a.playbackRate}));
    assert.ok(resume.time >= 6 && resume.time < 12, JSON.stringify(resume)); assert.equal(resume.rate, 1.5);
    await page.getByRole('button', {name: '展开播放器', exact: true}).click();
    const player = page.getByRole('dialog', {name: '播放器', exact: true});
    await player.getByLabel('睡眠定时', {exact: true}).selectOption('end');
    await run.capture(page, 'player-sleep-end');
    await page.keyboard.press('Escape');
    assert.equal(await page.getByRole('button', {name: '展开播放器', exact: true}).evaluate(n => n === document.activeElement), true);
    const next = state.sections[8];
    const nextAudio = await api(page, 'GET', `/sections/${next.id}/audio`);
    assert.ok(nextAudio.effective_rendition_id);
    assert.equal((await page.request.get(origin + `/api/v1/audio/${nextAudio.effective_rendition_id}/file`)).status(), 200);
    const sleepRendition = await audio(page).getAttribute('data-rendition');
    // Install before seeking; paused alone can precede the application's ended handler.
    await audio(page).evaluate(a => {
      window.__tts09SleepEnded = null;
      a.addEventListener('ended', event => { window.__tts09SleepEnded = {rendition: a.dataset.rendition, time: a.currentTime, trusted: event.isTrusted}; }, {once: true});
      a.currentTime = a.duration - 0.2;
    });
    await page.waitForFunction(id => window.__tts09SleepEnded?.rendition === id, sleepRendition);
    await page.waitForFunction(id => {
      const a = document.querySelector('audio:not([data-preview-audio])');
      return a?.dataset.rendition === id && a.paused && a.ended &&
        [...document.querySelectorAll('select[aria-label="睡眠定时"]')].every(s => s.value === 'off');
    }, sleepRendition);
    await page.getByRole('button', {name: '展开播放器', exact: true}).click();
    await until(page, () => player.getByLabel('睡眠定时', {exact: true}).inputValue(), value => value === 'off');
    assert.equal(await player.getByRole('button', {name: '下一节', exact: true}).isEnabled(), true);
    await run.capture(page, 'player-sleep-end-settled');
    const sleepEnded = await audio(page).evaluate(a => ({event: window.__tts09SleepEnded, rendition: a.dataset.rendition, paused: a.paused, ended: a.ended}));
    assert.equal(sleepEnded.rendition, sleepRendition); assert.equal(sleepEnded.paused, true); assert.equal(sleepEnded.ended, true);
    assert.equal(sleepEnded.event.trusted, true);
    assert.equal(await player.getByLabel('睡眠定时', {exact: true}).inputValue(), 'off');
    assert.equal(await page.locator('.p0-capsule .title b').innerText(), missing.title);
    await page.keyboard.press('Escape');
    return {transitions, real_native_ended_after_seek: true, missing_section: missing.title,
      missing_prompt_generation_and_explicit_continue: true, resume, sleep: 'end of section', sleepEnded,
      sleep_timer_reset: 'off', playable_next_section: next.id, playable_next_rendition: nextAudio.effective_rendition_id,
      other_timer_durations_not_waited: true};
  });
  await run.scenario('versions', async () => {
    const section = state.sections[0];
    await page.goto(url(section));
    await page.getByRole('button', {name: '本节操作', exact: true}).click();
    await keyboard(page, page.getByRole('menuitem', {name: '编辑正文', exact: true}));
    await page.locator('#section-text').fill(fixture(4732, 1) + '\n合成第二版正文。');
    await keyboard(page, page.getByRole('button', {name: '预览差异', exact: true}));
    await keyboard(page, page.getByRole('button', {name: '提交正文', exact: true}));
    await page.getByRole('heading', {name: '旧版本音频（第 1 版正文）', exact: true}).waitFor();
    const before = await api(page, 'GET', `/sections/${section.id}/audio`);
    assert.equal(before.effective_rendition_id, null);
    await keyboard(page, page.getByRole('button', {name: '用本书默认声音生成', exact: true}));
    const job = await until(page, () => api(page, 'GET', `/sections/${section.id}/audio`), a => a.active_jobs.length > 0 || a.items.length === 2);
    if (job.active_jobs.length) await done(page, job.active_jobs[0].id);
    await page.waitForFunction(() => document.querySelectorAll('.p0-version').length === 2);
    await run.shots(page, 'two-revisions', 'section');
    const oldId = state.longJobs[0].job.result_rendition_id;
    const old = page.locator(`[data-rendition-id="${oldId}"]`);
    await old.locator('.action-menu > button').click();
    await keyboard(page, page.getByRole('menuitem', {name: '删除', exact: true}));
    const confirmation = page.getByRole('dialog', {name: '删除这个音频？', exact: true});
    await confirmation.waitFor();
    assert.equal(await confirmation.getByRole('button', {name: '取消', exact: true}).evaluate(n => n === document.activeElement), true);
    await run.shots(page, 'delete-old-audio', 'states', false);
    await keyboard(page, confirmation.getByRole('button', {name: '永久删除', exact: true}));
    await old.waitFor({state: 'detached'});
    assert.equal((await api(page, 'GET', `/sections/${section.id}/audio`)).items.length, 1);
    state.deletedRenditions = [oldId]; saveState(state);
    return {old_rendition: oldId, new_current_revision: true, versions_before_delete: 2, after_delete: 1};
  });
  await run.scenario('deletion-recovery', async () => {
    const section = state.sections[8];
    const renditions = (await api(page, 'GET', `/sections/${section.id}/audio`)).items;
    assert.equal(renditions.length, 1);
    await page.goto(origin + `/books/${state.book}`);
    const sectionRow = page.locator('.p0-srow').filter({has: page.locator(`a[href$="/${section.id}"]`)});
    await sectionRow.getByRole('button', {name: /的操作/}).click();
    await keyboard(page, page.getByRole('menuitem', {name: '删除这一节', exact: true}));
    const confirmation = page.getByRole('dialog', {name: '永久删除这一节？', exact: true});
    await confirmation.getByText(/以及 1 个音频/).waitFor();
    await run.shots(page, 'delete-section-with-audio', 'states', false);
    await keyboard(page, confirmation.getByRole('button', {name: '永久删除', exact: true}));
    await sectionRow.waitFor({state: 'detached'});
    state.deletedSection = section.id;
    state.deletedRenditions.push(...renditions.map(r => r.id)); saveState(state);
    const smallRoot = path.join(out, 'fixtures', '可删除恢复的合成小书');
    fs.mkdirSync(path.join(smallRoot, '合成章'), {recursive: true});
    fs.writeFileSync(path.join(smallRoot, '合成章', '合成小节.txt'), '这是合成回收站恢复正文。');
    await page.goto(origin + '/import/new');
    await page.getByLabel('选择文件夹', {exact: true}).setInputFiles(smallRoot);
    await keyboard(page, page.getByRole('button', {name: '开始上传', exact: true}));
    const commit = page.getByRole('button', {name: '完成导入', exact: true});
    await until(page, () => commit.isEnabled(), Boolean);
    const committed = page.waitForResponse(r => r.request().method() === 'POST' && /\/imports\/[^/]+\/commit$/.test(new URL(r.url()).pathname));
    await keyboard(page, commit);
    const small = await (await committed).json(), s = small.chapters[0].sections[0];
    await page.waitForURL(`${origin}/books/${small.id}`);
    await keyboard(page, page.getByRole('button', {name: '书的操作', exact: true}));
    await keyboard(page, page.getByRole('menuitem', {name: '删除书', exact: true}));
    await keyboard(page, page.getByRole('dialog', {name: '把这本书移到回收站？', exact: true}).getByRole('button', {name: '移到回收站', exact: true}));
    await page.waitForURL(origin + '/trash');
    const trash = await api(page, 'GET', '/trash/books');
    const trashed = trash.items.find(b => b.id === small.id); assert.ok(trashed);
    await page.goto(origin + '/trash'); await page.getByText(small.title, {exact: true}).waitFor();
    await run.capture(page, 'trash-synthetic-book');
    await keyboard(page, page.locator(`#trash-restore-${small.id}`));
    await page.getByRole('heading', {name: '确认恢复书籍', exact: true}).waitFor();
    await keyboard(page, page.getByRole('button', {name: '确认恢复', exact: true}));
    await page.getByText('书籍已恢复', {exact: true}).waitFor();
    const restored = await api(page, 'GET', `/books/${small.id}`);
    assert.equal(restored.chapters[0].sections[0].id, s.id);
    const body = await api(page, 'GET', `/sections/${s.id}/text`); assert.equal(body.text, '这是合成回收站恢复正文。');
    return {deleted_section: section.id, dialog_audio_count: 1, deleted_renditions: state.deletedRenditions, restored_small_book: small.id, folder_import_and_UI_trash_recovery: true};
  });
  await run.scenario('two-users', async () => {
    await api(page, 'POST', '/admin/users', {username: 'synthetic-listener', display_name: '合成听者', password: 'synthetic-listener-password', role: 'user'});
    const context = await run.browser.newContext({viewport: {width: 390, height: 844}, deviceScaleFactor: 2, ignoreHTTPSErrors: true, colorScheme: 'dark'});
    const other = await context.newPage();
    try {
      run.evidence.observe(other);
      // Expected owner-scoped 404 responses are explicitly inspected below.
      const errors = []; other.on('pageerror', e => errors.push(e.message));
      await login(other, 'synthetic-listener', 'synthetic-listener-password');
      await other.getByRole('heading', {name: '需要修改密码', exact: true}).waitFor();
      await api(other, 'POST', '/auth/password', {current_password: 'synthetic-listener-password', new_password: 'synthetic-listener-changed'});
      await other.goto(origin + '/library'); await other.locator('.library-toolbar').waitFor();
      assert.equal((await api(other, 'GET', '/books')).items.length, 0);
      assert.equal((await api(other, 'GET', '/queue')).active.length, 0);
      const foreign = [
        `/books/${state.book}`, `/sections/${state.sections[0].id}`, `/sections/${state.sections[0].id}/audio`,
        `/audio/${state.longJobs[1].job.result_rendition_id}/file`, `/jobs/${state.longJobs[1].job.id}`,
      ];
      for (const endpoint of foreign) assert.equal((await other.request.get(origin + '/api/v1' + endpoint)).status(), 404, endpoint);
      const shared = (await api(other, 'GET', '/tts/presets')).items;
      assert.equal(shared.length, 8);
      assert.ok(!JSON.stringify(shared).includes('mock-key'));
      for (const model of state.models) {
        const common = shared.find(p => p.id === model.generation_preset_id); assert.ok(common);
        assert.equal(common.demo.id, model.model_demo.id);
        const clip = await other.request.get(origin + common.demo.file_url); assert.equal(clip.status(), 200);
      }
      await run.capture(other, 'second-user-empty-library');
      let own = await api(other, 'POST', '/books', {title: '合成听者私有书'});
      own = await api(other, 'POST', `/books/${own.id}/chapters`, {title: '合成私有章'}, {'If-Match': `"${own.version}"`});
      const ownSection = await api(other, 'POST', `/chapters/${own.chapters[0].id}/sections`, {title: '合成私有节', text: '这是第二个合成用户自己的正文。'}, {'If-Match': `"${own.chapters[0].version}"`});
      await other.goto(`${origin}/books/${own.id}/chapters/${own.chapters[0].id}/sections/${ownSection.id}`);
      await keyboard(other, other.getByRole('button', {name: '生成本节音频', exact: true}));
      for (const provider of state.providers) await sheet(other).locator('.preset-pick-group').filter({hasText: provider.label}).waitFor();
      await keyboard(other, sheet(other).getByRole('button', {name: /^试听：Speech 2.8 HD ·/}).first());
      await other.waitForFunction(() => !document.querySelector('audio[data-preview-audio]').paused);
      await run.capture(other, 'second-user-shared-models-playing');
      assert.equal((await page.request.get(origin + `/api/v1/books/${own.id}`)).status(), 404);
      await other.keyboard.press('Escape');
      assert.deepEqual(errors, []);
      return {private_library_initially_empty: true, foreign_paths_404: foreign, reverse_isolation_404: true, five_shared_model_demo_files: true, shared_sources_visible_and_demo_played: true, separate_browser_context: true};
    } catch (error) {
      await run.capture(other, 'second-user-failure').catch(() => {});
      fs.writeFileSync(path.join(out, 'second-user-failure.txt'), await other.locator('body').innerText().catch(() => 'unavailable'));
      throw error;
    } finally { await context.close(); }
  });
  await run.scenario('responsive-keyboard', async () => {
    await page.goto(url(state.sections[0]));
    await page.setViewportSize({width: 390, height: 844});
    const toggle = page.getByRole('button', {name: '本节音频面板', exact: true});
    await keyboard(page, toggle);
    const panel = page.getByRole('dialog', {name: '本节音频', exact: true}); await panel.waitFor();
    await page.keyboard.press('Escape'); assert.equal(await toggle.evaluate(n => n === document.activeElement), true);
    await page.setViewportSize({width: 1440, height: 900});
    await keyboard(page, page.getByRole('button', {name: '生成另一版', exact: true})); await sheet(page).waitFor();
    const close = sheet(page).getByRole('button', {name: '关闭', exact: true});
    await close.focus(); assert.ok(await close.evaluate(n => getComputedStyle(n).outlineStyle !== 'none'));
    await run.shots(page, 'keyboard-generation', 'generate');
    await page.keyboard.press('Escape');
    await page.goto(origin + `/books/${state.book}`); await run.evidence.matrix(page, 'final book');
    await page.goto(origin + '/queue'); await run.evidence.matrix(page, 'final queue');
    return {widths: [320, 390, 768, 1440], themes: ['dark', 'light'], focus_visible: true, mobile_panel_Escape_restoration: true, keyboard_generation_and_queue: 'earlier scenarios', full_all_screen_FE00: 'deferred'};
  });
}

(async () => {
  fs.mkdirSync(out, {recursive: true});
  assert.ok(['primary', 'lifecycle'].includes(process.env.PHASE));
  const browser = await chromium.launch({executablePath, args: ['--no-sandbox', '--disable-dev-shm-usage', '--autoplay-policy=no-user-gesture-required']});
  assert.equal(browser.version(), '138.0.7204.303');
  const run = new Run(browser, process.env.PHASE);
  const context = await browser.newContext({viewport: {width: 1440, height: 900}, deviceScaleFactor: 2, ignoreHTTPSErrors: true, colorScheme: 'dark',
    ...(process.env.RECORD_VIDEO === '0' ? {} : {recordVideo: {dir: path.join(out, 'videos'), size: {width: 1440, height: 900}}})});
  const page = await context.newPage(); run.evidence.observe(page);
  try {
    await login(page); await page.locator('.library-toolbar').waitFor();
    await (process.env.PHASE === 'primary' ? primary : lifecycle)(page, run);
    await run.finish();
  } catch (error) {
    run.result.failure = error.stack; run.save();
    await page.screenshot({path: path.join(out, `${process.env.PHASE}-failure.png`), fullPage: false}).catch(() => {});
    fs.writeFileSync(path.join(out, `${process.env.PHASE}-failure.txt`), await page.locator('body').innerText().catch(() => 'unavailable'));
    fs.writeFileSync(path.join(out, `${process.env.PHASE}-failure-dom.json`), JSON.stringify(await page.locator('.p0-job').evaluateAll(nodes => nodes.map(n => ({id: n.dataset.jobId, text: n.innerText, controls: [...n.querySelectorAll('button')].map(b => ({label: b.getAttribute('aria-label'), disabled: b.disabled, rect: b.getBoundingClientRect().toJSON(), display: getComputedStyle(b).display, visibility: getComputedStyle(b).visibility, ancestorHidden: b.closest('[aria-hidden=true],[inert],dialog')?.outerHTML.slice(0, 300)}))}))).catch(() => []), null, 2));
    // Preserve available comparisons even when a later functional assertion fails.
    await require('./design-compare.cjs').compare(browser, run.manifest).catch(() => {});
    throw error;
  } finally {
    await context.close();
    if (page.video()) fs.writeFileSync(path.join(out, `${process.env.PHASE}-video.txt`), await page.video().path());
    await browser.close();
  }
})().catch(error => {console.error(error.stack); process.exitCode = 1;});
