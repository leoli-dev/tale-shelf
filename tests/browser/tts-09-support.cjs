const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {randomUUID, createHash} = require('node:crypto');
const {Evidence} = require('./core-01-evidence.cjs');
const {compare} = require('./design-compare.cjs');
const origin = 'https://gateway';
const out = process.env.EVIDENCE_DIR;
const expected = {
  primary: ['sources', 'structure', 'auditions', 'long-generation', 'queue-controls', 'offline', 'busy-retry', 'invalid-key'],
  lifecycle: ['continuous-playback', 'versions', 'deletion-recovery', 'two-users', 'responsive-keyboard'],
};

async function api(page, method, endpoint, data, headers = {}) {
  const session = await (await page.request.get(origin + '/api/v1/auth/session')).json();
  const response = await page.request.fetch(origin + '/api/v1' + endpoint, {
    method, headers: {Origin: origin, 'X-CSRF-Token': session.csrf_token, ...headers},
    ...(data === undefined ? {} : {data}),
  });
  assert.ok(response.ok(), `${method} ${endpoint}: ${response.status()} ${await response.text()}`);
  return response.status() === 204 ? null : response.json();
}
async function login(page, username = 'admin', password = 'synthetic-admin-password') {
  await page.goto(origin + '/library');
  await page.getByLabel('用户名', {exact: true}).fill(username);
  await page.getByLabel('密码', {exact: true}).fill(password);
  await page.getByRole('button', {name: '登录', exact: true}).click();
}
async function until(page, read, predicate, timeout = 180000) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    last = await read();
    if (predicate(last)) return last;
    await page.waitForTimeout(200);
  }
  throw Error('Condition did not settle: ' + JSON.stringify(last));
}
async function mock(page, target, changes = {}) {
  const response = await page.request.post('http://mock-tts:8199/__mock/state', {
    data: {target, seconds_per_char: 0.02, offline: false, latency_ms: 0, fail_next: [], ...changes},
  });
  assert.equal(response.status(), 204);
}
async function done(page, id) {
  return until(page, () => api(page, 'GET', `/jobs/${id}`), job => {
    assert.ok(!['failed', 'canceled'].includes(job.status), JSON.stringify(job));
    return job.status === 'completed';
  });
}
async function configurePreset(page, model, overrides={}) {
  const voices=(await api(page,'GET',`/admin/tts/models/${model.id}/voices`)).items;
  const voice=overrides.voice_key??voices[0]?.voice_key;
  const voiceName=voices.find(v=>v.voice_key===voice)?.display_name??voice;
  assert.ok(voice,'Synthetic model has an eligible voice');
  const options={...Object.fromEntries(model.option_schema.fields.filter(f=>f.default!==null).map(f=>[f.key,f.default])),...overrides.options};
  const preset=await api(page,'POST','/admin/tts/presets',{provider_id:model.provider_id,model_key:model.model_key,voice_key:voice,options,name:overrides.name??(model.display_name+' · '+voiceName+' '+randomUUID().slice(0,4)).slice(0,40),enabled:true});
  let demo=null;
  if(overrides.warm!==false){const prepared=await api(page,'POST','/tts/demos',{preset_id:preset.id});demo=await until(page,()=>api(page,'GET',`/tts/demos/${prepared.id}`),d=>d.status==='ready');}
  return {...model,default_voice_key:preset.voice_key,default_options:preset.options,generation_preset_id:preset.id,generation_preset_name:preset.name,model_demo:demo};
}
async function generate(page, section, model) {
  assert.ok(model.generation_preset_id,'Fixture must explicitly configure its generation preset');
  return api(page, 'POST', `/sections/${section.id}/generate`, {
    preset_id:model.generation_preset_id,
  }, {'Idempotency-Key': randomUUID()});
}
function fixture(length, index) {
  const paragraph = `第${index}节合成正文。海边的灯塔亮起，邮差带着信件走过长街。\n\n`;
  return paragraph.repeat(Math.ceil(length / paragraph.length)).slice(0, length);
}
const hash = text => createHash('sha256').update(text).digest('hex');
const sectionUrl = state => section => `${origin}/books/${state.book}/chapters/${state.chapter}/sections/${section.id}`;
const row = (page, id) => page.locator(`[data-job-id="${id}"]`);
const audio = page => page.locator('audio:not([data-preview-audio])');
const playing = page => page.waitForFunction(() => {
  const a = document.querySelector('audio:not([data-preview-audio])');
  return a && !a.paused && a.readyState >= 2;
});

class Run {
  constructor(browser, phase) {
    this.browser = browser;
    this.phase = phase;
    this.evidence = new Evidence(browser);
    this.manifest = [];
    this.result = {source: process.env.SOURCE_SHA, browser: browser.version(), phase,
      scope: 'disposable synthetic rehearsal; not 8443 or manual acceptance', scenarios: [], screenshots: []};
  }
  save() {
    fs.writeFileSync(path.join(out, this.phase + '.json'), JSON.stringify(this.result, null, 2));
    const runs = Object.keys(expected).flatMap(phase => {
      const file = path.join(out, phase + '.json');
      return fs.existsSync(file) ? [JSON.parse(fs.readFileSync(file))] : [];
    });
    let report = '# TTS-09 模拟语音服务检查\n\n';
    report += `代码版本 ${process.env.SOURCE_SHA}。浏览器为 Thorium ${this.browser.version()}。Linux 容器只使用内部网络，未向主机映射端口。账号、正文和音频均为合成数据。\n\n`;
    report += '结果仅覆盖自动化测试。真实服务、人工操作、终端设备和局域网访问需另行验证。\n\n';
    report += '运行环境见 `commands.txt`，代码版本和本地差异见 `source-sha.txt` 与 `working-tree.patch`。复现时请在对应源码根目录运行 `sh tests/browser/tts-09-mock-acceptance.sh`，使用仓库外的新空目录保存结果。请勿公开原始日志、补丁或本机路径。\n\n';
    for (const run of runs) if (run.failure) report += `阶段 ${run.phase} 失败，错误为 \`${run.failure.split('\n')[0]}\`。详见 ${run.phase}.json、失败截图和文字记录。\n\n`;
    report += '| 阶段与场景 | 结果 | 记录 |\n|---|---|---|\n';
    for (const [phase, names] of Object.entries(expected)) for (const name of names) {
      const item = runs.find(run => run.phase === phase)?.scenarios.find(item => item.name === name);
      report += `| ${phase} / ${name} | ${item?.status ?? '未运行'} | ${item ? `${phase}.json: ${JSON.stringify(item.details ?? item.error).replaceAll('|', '/')}` : '无完整记录'} |\n`;
    }
    const coverage = path.join(out, 'coverage.json');
    if (fs.existsSync(coverage)) {
      report += '\n长节成品核验结果\n\n| 来源 | 原文码点数 | 首轮提交码点数 | 略去的首尾空白 | 分块数 | 成品时长（秒） |\n|---|---:|---:|---:|---:|---:|\n';
      for (const item of JSON.parse(fs.readFileSync(coverage)).long_sections) report += `| ${item.provider} | ${item.length} | ${item.upstream_scalars} | ${item.boundary_whitespace_trimmed} | ${item.chunks_total} | ${item.probe.format.duration} |\n`;
    }
    report += '\n截图使用 1440×900 和 390×844 窗口，设备像素比为 2。对照图展示上下文，未进行逐像素判定。\n\n';
    for (const run of runs) for (const shot of run.screenshots) report += `- [${shot.name}](${path.basename(shot.actual)}) · [对照图](${shot.name}-compare.png).\n`;
    for (const run of runs) for (const shot of run.supplemental ?? []) report += `- [${shot.name}](${path.basename(shot.actual)})，仅记录功能状态。\n`;
    report += '\n`coverage.json` 校验正文摘要、连续的 Unicode 坐标、来源限制、分块完成情况、成品大小、FFmpeg 完整解码和时长。`file-cleanup.json` 检查删除前的文件路径和数据库行。环境清理情况以结束后的 `cleanup.txt` 和剩余资源清单为准。缺失的文件不计入已验证项。\n\n';
    report += '三种模拟来源的单次上限分别为 3000、3000、600 个字符，分块数以实测为准。示例一章有 18 节，前三节分别为 4732、12399、36203 个字符，其余用于布局与队列测试。播放时会跳到接近结尾以检查原生结束事件，未验证全程收听和音质。\n\n';
    report += '后台任务按块去除首尾空白后发出请求，见 `src/tts/worker/execute.rs`。`coverage.json` 独立计算原文连续范围与实际发送的长度，逐块和模拟服务记录核对，另列省略的空白。长文首轮请求统计不含重试，忙碌重试场景另计首次请求和两次重试。\n\n';
    report += '分块范围从 `audio_renditions.chunk_map_json` 读取。发布后会清理临时行和文件。验证程序逐一解码整节成品，不单独保留或探测临时分块，也不检查字幕的精确对齐。\n\n';
    fs.writeFileSync(path.join(out, 'report.md'), report);
  }
  async scenario(name, fn) {
    console.log(`${this.phase}: ${name}`);
    try {
      const details = await fn();
      this.result.scenarios.push({name, status: 'PASS', details});
    } catch (error) {
      this.result.scenarios.push({name, status: 'FAIL', error: error.stack});
      throw error;
    } finally { this.save(); }
  }
  async shots(page, name, reference, light = true, matrix = true, beforeCapture = async () => {}) {
    if (matrix) await this.evidence.matrix(page, name);
    for (const width of [390, 1440]) for (const theme of light ? ['dark', 'light'] : ['dark']) {
      await page.setViewportSize({width, height: width === 390 ? 844 : 900});
      await page.emulateMedia({colorScheme: theme});
      await page.waitForFunction(t => document.documentElement.dataset.theme === t, theme);
      await page.evaluate(() => document.fonts.ready);
      await page.evaluate(() => {
        window.scrollTo({top: 0, behavior: 'instant'});
        document.querySelector('dialog[open] .body')?.scrollTo({top: 0, behavior: 'instant'});
      });
      const actual = path.join(out, `${name}-${width}-${theme}.png`);
      await beforeCapture({width, theme});
      // Long synthetic text remains in the document; capture the usable viewport.
      await page.screenshot({path: actual, fullPage: reference !== 'section'});
      const entry = {name: `${name}-${width}-${theme}`, actual,
        design: `/design/p0-rebuild/png/${reference}-${width}${theme === 'light' && ['book', 'section', 'generate', 'queue'].includes(reference) ? '-light' : ''}.png`,
        viewport: page.viewportSize(), theme,
        caption: `LOCKED DESIGN-08 ${reference} | SYNTHETIC TTS-09 ${name}. Context comparison only; fixture content/state differs. No source design changes.`};
      this.manifest.push(entry); this.result.screenshots.push(entry);
    }
    await page.setViewportSize({width: 1440, height: 900});
    await page.emulateMedia({colorScheme: 'dark'});
    this.save();
  }
  async capture(page, name) {
    const actual = path.join(out, name + '.png');
    await page.screenshot({path: actual, fullPage: false});
    (this.result.supplemental ??= []).push({name, actual, viewport: page.viewportSize()});
    this.save();
  }
  async finish() {
    // Reuse the established matrix, contrast/font and console checks.
    await this.evidence.finish();
    await compare(this.browser, this.manifest);
    this.result.matrix = this.evidence.layout;
    this.result.textContrast = this.evidence.textContrast;
    this.result.consoleErrors = this.evidence.errors;
    this.result.expectedHttpErrors = this.evidence.expectedHttp;
    this.save();
  }
}
module.exports = {configurePreset,api, login, until, mock, done, generate, fixture, hash, sectionUrl, row, audio, playing, Run, origin, out};
