const fs = require("node:fs"),
  path = require("node:path"),
  assert = require("node:assert/strict");
const { chromium } = require("playwright-core");
const { executablePath, compare } = require("./design-compare.cjs");
const { Evidence } = require("./core-01-evidence.cjs");
const {
  configurePreset,
  api,
  login,
  mock,
  generate,
  done,
  playing,
  until,
  origin,
  out,
} = require("./tts-09-support.cjs");

(async () => {
  const browser = await chromium.launch({
    executablePath,
    args: [
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--autoplay-policy=no-user-gesture-required",
    ],
  });
  assert.equal(browser.version(), "138.0.7204.303");
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 2,
    colorScheme: "dark",
    ignoreHTTPSErrors: true,
  });
  const page = await context.newPage(),
    evidence = new Evidence(browser),
    checks = [],
    manifest = [];
  evidence.observe(page);
  const log = (name, details = {}) => {
    checks.push({ name, details });
    console.log("PASS", name);
    fs.writeFileSync(
      path.join(out, "checks.json"),
      JSON.stringify(checks, null, 2),
    );
  };
  const toggle = () => page.getByRole("button", { name: "跟读", exact: true });
  let timing;
  const audio = () => page.locator("audio:not([data-preview-audio])");
  const nativeSeek = async (seconds) => {
    await audio().evaluate((a, s) => {
      a.currentTime = s;
    }, seconds);
    await page.waitForFunction(
      (s) =>
        Math.abs(
          document.querySelector("audio:not([data-preview-audio])")
            .currentTime - s,
        ) < 0.6,
      seconds,
    );
  };
  const pause = async () => {
    await page
      .locator(".p0-capsule")
      .getByRole("button", { name: "暂停", exact: true })
      .click();
    await page.waitForFunction(
      () => document.querySelector("audio:not([data-preview-audio])").paused,
    );
    await page.waitForFunction(() => !document.querySelector(".rl-rejoin"));
  };
  const resume = async () => {
    await page
      .locator(".p0-capsule")
      .getByRole("button", { name: "播放", exact: true })
      .click();
    await playing(page);
  };
  const rejoin = () =>
    page.getByRole("button", { name: "回到朗读位置", exact: true });
  const waitMarkers = () =>
    page.waitForFunction(
      () => document.querySelectorAll(".rl-block").length > 0,
    );
  const instructions = async () => {
    const available = await page.locator('.rl-body p[tabindex="0"]').count();
    assert.equal(
      (await page.locator(".rl-body").getAttribute("aria-label")).includes(
        "方向键",
      ),
      available === 1,
    );
  };
  async function capture(name, state = "follow", selector = ".rl-status") {
    for (const width of [390, 1440])
      for (const theme of ["dark", "light"]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await page.emulateMedia({ colorScheme: theme });
        await page.waitForFunction(
          (t) => document.documentElement.dataset.theme === t,
          theme,
        );
        await page.evaluate(() => document.fonts.ready);
        if (name === "follow" || name === "paused") {
          // Resizing changes the reading position. Establish actual block follow
          // again before every context capture, rather than photographing hold.
          if (name === "paused") await resume();
          await nativeSeek(0.1);
          await page.waitForFunction(() =>
            document.querySelector(".rl-status").textContent.includes("第 1 /"),
          );
          await nativeSeek(timing.chunks[1].start_ms / 1000 + 0.1);
          await page.waitForFunction(() =>
            document.querySelector(".rl-status").textContent.includes("第 2 /"),
          );
          if (await rejoin().count()) await rejoin().click();
          await page.waitForTimeout(1000);
          assert.equal(await rejoin().count(), 0);
          assert.ok(
            await page
              .locator(".rl-block")
              .first()
              .evaluate((n) => {
                const r = n.getBoundingClientRect(),
                  main = document
                    .querySelector(".section-main")
                    .getBoundingClientRect();
                return (
                  r.top >= main.top &&
                  r.top <
                    document.querySelector(".p0-player").getBoundingClientRect()
                      .top
                );
              }),
          );
          if (name === "paused") await pause();
          const glyph = await page
            .locator(".rl-block")
            .first()
            .evaluate((p) => {
              const rail = getComputedStyle(p, "::before"),
                box = p.getBoundingClientRect();
              const path = p.querySelector(".ts-button svg path"),
                shape = path.getBBox(),
                matrix = path.getScreenCTM();
              const left = new DOMPoint(shape.x, shape.y).matrixTransform(
                matrix,
              ).x;
              const stroke =
                (parseFloat(getComputedStyle(path).strokeWidth) * matrix.a) / 2;
              return {
                railRight:
                  box.left + parseFloat(rail.left) + parseFloat(rail.width),
                glyphLeft: left - stroke,
                targetWidth: p
                  .querySelector(".ts-button")
                  .getBoundingClientRect().width,
              };
            });
          assert.ok(glyph.glyphLeft > glyph.railRight, JSON.stringify(glyph));
          assert.equal(glyph.targetWidth, 44);
          evidence.geometry.push({
            name: `${name}-${width}-${theme}-bookmark-clearance`,
            actual: glyph,
            asserted: ["glyphLeft > railRight", "targetWidth = 44"],
            variance:
              "Desktop active-block glyph translated 4px; target and rail declarations unchanged.",
          });
        }
        if (selector === ".rl-pill") await page.locator(".rl-pill").hover();
        const stem = `${name}-${width}-${theme}`,
          actual = path.join(out, stem + ".png");
        await page.screenshot({ path: actual });
        const refContext = await browser.newContext({
          viewport: page.viewportSize(),
          deviceScaleFactor: 2,
        });
        const ref = await refContext.newPage();
        await ref.goto(
          `http://references:8000/p0-rebuild/tts-drafts/tts12-section.html?clean=1&state=${state}&level=block${name === "pill" ? "&pill=1" : ""}${theme === "light" ? "&theme=light" : ""}`,
        );
        await ref.evaluate(() => document.fonts.ready);
        await ref.waitForTimeout(100);
        const reference = path.join(out, stem + "-reference.png");
        await ref.screenshot({ path: reference });
        manifest.push({
          name: stem,
          actual,
          design: reference,
          viewport: page.viewportSize(),
          theme,
          caption:
            "Finalized TTS-12 context / synthetic generated audio. Text and chunk coverage differ; component geometry checked separately.",
        });
        if (selector) {
          const a = page.locator(selector).first(),
            b = ref.locator(selector).first();
          await a.waitFor();
          await b.waitFor();
          const measure = async (loc) =>
            loc.evaluate((n) => {
              const s = getComputedStyle(n),
                r = n.getBoundingClientRect();
              return {
                minHeight: parseFloat(s.minHeight) || 0,
                fontSize: parseFloat(s.fontSize),
                paddingTop: parseFloat(s.paddingTop),
                paddingRight: parseFloat(s.paddingRight),
                paddingBottom: parseFloat(s.paddingBottom),
                borderRadius: parseFloat(s.borderRadius),
                gap: parseFloat(s.gap) || 0,
                height: r.height,
              };
            });
          const av = await measure(a),
            bv = await measure(b),
            keys = [
              "minHeight",
              "fontSize",
              "paddingTop",
              "paddingRight",
              "paddingBottom",
              "borderRadius",
              "gap",
            ];
          for (const k of keys)
            assert.ok(
              Math.abs(av[k] - bv[k]) <= 2,
              `${stem} ${selector} ${k} ${av[k]}/${bv[k]}`,
            );
          evidence.geometry.push({
            name: stem,
            selector,
            actual: av,
            reference: bv,
            asserted: keys,
          });
          if (selector === ".rl-block") {
            const rail = async (loc) =>
              loc.evaluate((n) => {
                const s = getComputedStyle(n, "::before");
                return {
                  width: s.width,
                  left: s.left,
                  radius: s.borderRadius,
                  background: s.backgroundColor,
                };
              });
            const actualRail = await rail(a),
              referenceRail = await rail(b);
            assert.deepEqual(actualRail, referenceRail);
            evidence.geometry.push({
              name: stem,
              selector: "rail ::before",
              actual: actualRail,
              reference: referenceRail,
            });
          }
          const ac = path.join(out, stem + "-component.png"),
            bc = path.join(out, stem + "-component-reference.png");
          await a.screenshot({ path: ac });
          await b.screenshot({ path: bc });
          manifest.push({
            name: stem + "-component",
            actual: ac,
            design: bc,
            viewport: page.viewportSize(),
            theme,
            scoped: true,
            caption:
              "Matched component CSS properties within 2 CSS px; retained actual text.",
          });
        }
        await refContext.close();
      }
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: "dark" });
  }
  try {
    await login(page);
    await page.locator(".library-toolbar").waitFor();
    await mock(page, "minimax", { seconds_per_char: 0.025 });
    const provider = await api(page, "POST", "/admin/tts/providers", {
      kind: "minimax",
      label: "MiniMax",
      base_url: "http://mock-tts:8101",
      secret: "mock-key",
    });
    const models = await api(page, "GET", `/admin/tts/providers/${provider.id}/models`);
    const model = await configurePreset(page,models.items.find(m=>m.model_key==="speech-2.8-hd"),{voice_key:"旁白_温柔"});
    const book = await api(page, "POST", "/books", {
      title: "月下来信",
      author: "示例作者",
    });
    let directory = await api(
        page,
        "POST",
        `/books/${book.id}/chapters`,
        { title: "第一章　海上的灯" },
        { "If-Match": '"1"' },
      ),
      chapter = directory.chapters[0];
    const paragraph =
      "窗外的风比傍晚更紧了，码头那边传来铁链碰撞的声音。她把信收进口袋，向灯塔走去。中😀Á。";
    const text = Array.from(
      { length: 145 },
      (_, i) => `${i + 1}、${paragraph}`,
    ).join("\n");
    const section = await api(
      page,
      "POST",
      `/chapters/${chapter.id}/sections`,
      { title: "二、没有邮票的信", text },
      { "If-Match": `"${chapter.version}"` },
    );
    directory = await api(page, "GET", `/books/${book.id}`);
    chapter = directory.chapters[0];
    const other = await api(
      page,
      "POST",
      `/chapters/${chapter.id}/sections`,
      { title: "三、灯塔里的人", text: "另一节的合成正文。" },
      { "If-Match": `"${chapter.version}"` },
    );
    const job = await generate(page, section, model);
    await done(page, job.id);
    const versions = await api(page, "GET", `/sections/${section.id}/audio`),
      rid = versions.effective_rendition_id;
    timing = await api(page, "GET", `/audio/${rid}/timings?format=stored-chunks-v1`);
    assert.equal(timing.quality, "chunk");
    assert.ok(timing.chunks.length >= 3);
    assert.equal(timing.chunks.at(-1).end_char, Array.from(text).length);
    fs.writeFileSync(
      path.join(out, "timings.json"),
      JSON.stringify(timing, null, 2),
    );
    const url = (s) =>
      `${origin}/books/${book.id}/chapters/${chapter.id}/sections/${s.id}`;
    await page.goto(url(other));
    await toggle().waitFor();
    await toggle().click();
    await page
      .getByText("这一节还没有当前正文的音频。", { exact: true })
      .waitFor();
    assert.equal(await audio().getAttribute("src"), null);
    await instructions();
    await toggle().click();
    log("enabled-without-current-audio-does-not-autoplay");
    await page.goto(url(section));
    await toggle().waitFor();
    const topbar = await page
      .locator(".section-header button")
      .evaluateAll((nodes) =>
        nodes
          .filter((n) => n.getClientRects().length && !n.closest("dialog"))
          .map((n) => n.getAttribute("aria-label")),
      );
    assert.equal(topbar.indexOf("跟读"), topbar.indexOf("阅读设置") + 1);
    assert.equal(topbar.indexOf("本节音频面板"), topbar.indexOf("跟读") + 1);
    assert.equal(await toggle().getAttribute("aria-pressed"), "false");
    assert.equal(await page.locator(".rl-status").count(), 0);
    // FE-16 prepares independently of follow. Toggling follow must preserve
    // that source and must still never play it.
    await page.waitForFunction(() => {
      const a=document.querySelector('audio:not([data-preview-audio])');
      return a?.getAttribute('src')&&a.readyState>=1;
    });
    const preparedSource=await audio().getAttribute("src");
    await toggle().click();
    assert.equal(await audio().getAttribute("src"),preparedSource,"follow toggle must not select another source");
    assert.equal(await audio().evaluate(a=>a.paused),true,"follow toggle must not autoplay media");
    await page.getByRole("button", { name: "播放本节", exact: true }).click();
    await playing(page);
    await waitMarkers();
    await instructions();
    const start = timing.chunks[1].start_ms / 1000;
    await nativeSeek(start + 0.1);
    await page.waitForFunction(() =>
      document.querySelector(".rl-status").textContent.includes("第 2 /"),
    );
    const expected = await page.locator(".rl-body p[data-start]").evaluateAll(
      (nodes, c) =>
        nodes
          .filter((n) => {
            const start = Number(n.dataset.start);
            return (
              start < c.end_char &&
              start +
                Array.from(
                  n.querySelector(".reading-paragraph-text").textContent,
                ).length >
                c.start_char
            );
          })
          .map((n) => n.dataset.start),
      timing.chunks[1],
    );
    assert.deepEqual(
      await page
        .locator(".rl-block")
        .evaluateAll((nodes) => nodes.map((n) => n.dataset.start)),
      expected,
    );
    await page.waitForTimeout(1000);
    assert.equal(
      await rejoin().count(),
      0,
      "own follow scroll is not a manual hold",
    );
    log("exact-native-clock-and-overlapping-paragraphs", {
      chunks: timing.chunks.length,
      markers: expected.length,
      boundary: timing.chunks[1],
    });
    // UX-04 uses a separate pseudo-element and flash outline, preserving the
    // exact stored-cue rail and transport while a bookmark jump is highlighted.
    await pause();
    const markOffset = Number(await page.locator(".rl-block").first().getAttribute("data-start"));
    await page.evaluate(offset => window.dispatchEvent(new CustomEvent("taleshelf:bookmark", {detail:offset})), markOffset);
    await page.getByRole("dialog", {name:"书签已添加"}).waitFor();
    await page.keyboard.press("Escape");
    await page.getByRole("radio", {name:/^书签 /}).check();
    await page.locator(".section-reader-side [data-bookmark-id]>a").first().click();
    await page.locator("p.bookmark-flash[data-has-bookmark=true].rl-block").waitFor();
    const layering=await page.locator("p.bookmark-flash.rl-block").first().evaluate(p=>{
      const rail=getComputedStyle(p,"::before"),mark=getComputedStyle(p,"::after");
      return {railWidth:parseFloat(rail.width),markWidth:parseFloat(mark.width),separate:parseFloat(mark.left)+parseFloat(mark.width)<=parseFloat(rail.left),outline:getComputedStyle(p).outlineStyle};
    });
    assert.deepEqual(layering,{railWidth:3,markWidth:10,separate:true,outline:"solid"});
    await page.getByRole("radio",{name:"音频",exact:true}).check();
    await resume();
    log("bookmark-jump-flash-and-independent-read-along-rail",layering);
    await page.getByRole("radio", {name:/^书签 /}).check();
    const beforeBookmarkJump=await audio().evaluate(a=>{window.__ux04SeekCount=0;window.__ux04SeekListener=()=>window.__ux04SeekCount++;a.addEventListener('seeking',window.__ux04SeekListener);return {time:a.currentTime,src:a.currentSrc};});
    await page.locator(".section-reader-side [data-bookmark-id]>a").first().click();
    await rejoin().waitFor();
    const afterBookmarkJump=await audio().evaluate(a=>({time:a.currentTime,src:a.currentSrc,paused:a.paused}));
    assert.equal(afterBookmarkJump.src,beforeBookmarkJump.src);
    assert.equal(afterBookmarkJump.paused,false);
    assert.ok(afterBookmarkJump.time>=beforeBookmarkJump.time);
    await page.evaluate(()=>{
      window.__ux04History=[];
      const stops=[],listen=(target,name,handler)=>{target.addEventListener(name,handler);stops.push(()=>target.removeEventListener(name,handler));};window.__ux04StopHistory=()=>stops.forEach(stop=>stop());
      const record=label=>{const main=document.querySelector('.section-main'),a=document.querySelector('audio:not([data-preview-audio])');window.__ux04History.push({label,at:performance.now(),url:location.pathname+location.search,top:main?.scrollTop,focus:document.activeElement?.id||document.activeElement?.getAttribute('aria-label')||document.activeElement?.textContent?.slice(0,35),rejoin:!!document.querySelector('.rl-rejoin'),status:document.querySelector('.rl-status')?.textContent,audio:a?{src:a.currentSrc,time:a.currentTime,paused:a.paused}:null});};
      window.__ux04Record=record;for(const name of ['taleshelf:before-navigate','taleshelf:navigation-commit','popstate'])listen(window,name,()=>{record(name);requestAnimationFrame(()=>{record(name+':frame1');requestAnimationFrame(()=>record(name+':frame2'));});setTimeout(()=>record(name+':100ms'),100);setTimeout(()=>record(name+':500ms'),500);});
      listen(document.querySelector('.section-main'),'scroll',()=>record('scroll'));
      listen(document.querySelector('.section-main'),'taleshelf:bookmark-jump',()=>record('bookmark-jump'));
      listen(document,'focusin',()=>record('focusin'));record('before-manual-position');
    });
    // POP restores the manually held viewport; it must not dispatch another
    // bookmark jump, seek, pause, or surrender the matching read-along hold.
    await page.locator('.section-main').hover();await page.mouse.wheel(0,400);await page.waitForTimeout(200);
    const heldTop=await page.locator('.section-main').evaluate(n=>n.scrollTop);
    await page.evaluate(()=>window.__ux04Record('expected-heldTop-sampled'));
    await page.getByRole('radio',{name:'音频',exact:true}).check();
    const inheritedAction=page.locator('.section-reader-side button').filter({hasText:'生成'}).first();
    const inherited=await inheritedAction.evaluate(n=>({name:n.getAttribute('aria-label')||n.textContent,disabled:n.disabled,busy:n.getAttribute('aria-busy'),visible:!!n.getClientRects().length,hiddenAncestor:!!n.closest('[hidden]')}));await inheritedAction.focus();
    const inheritedFocus=await inheritedAction.evaluate(n=>({focused:n===document.activeElement,selectedAfter:n.getAttribute('aria-label')||n.textContent,disabled:n.disabled,busy:n.getAttribute('aria-busy'),visible:!!n.getClientRects().length,active:document.activeElement.getAttribute('aria-label')||document.activeElement.textContent}));
    const audioAction=page.locator('.section-reader-side').getByRole('button',{name:'生成另一版',exact:true});
    assert.equal(await audioAction.count(),1);await audioAction.waitFor();assert.equal(await audioAction.isEnabled(),true);await audioAction.focus();
    assert.equal(await audioAction.evaluate(n=>n===document.activeElement),true);
    fs.writeFileSync(path.join(out,'audio-generation-focus-target.json'),JSON.stringify({source:process.env.SOURCE_SHA,inherited,inheritedFocus,selected:await audioAction.evaluate(n=>({name:n.textContent,disabled:n.disabled,focused:n===document.activeElement}))},null,2));
    if(process.env.FE17_FOCUS_PROBE_ONLY==='1'){log('parent-alignment-UI-audio-generation-focus-probe');return;}
    await page.getByRole('radio',{name:/^书签 /}).check();
    await page.evaluate(()=>window.__ux04Record('immediately-before-next-navigation'));
    assert.equal(await page.locator('.section-main').evaluate(n=>n.scrollTop),heldTop,'manual wheel viewport must remain stable before navigation captures it');
    await page.evaluate(offset=>{const a=document.createElement('a');a.href=location.pathname+`?offset=${offset+200}`;document.body.append(a);a.click();a.remove();},markOffset);
    await page.waitForFunction(offset=>new URLSearchParams(location.search).get('offset')===String(offset+200),markOffset);await page.locator('.bookmark-flash').waitFor();await page.goBack();await page.locator('.rl-body').waitFor();
    await page.waitForTimeout(650);
    try{await page.waitForFunction(y=>Math.abs(document.querySelector('.section-main').scrollTop-y)<1,heldTop);}finally{fs.writeFileSync(path.join(out,'bookmark-history-trace.json'),JSON.stringify({heldTop,trace:await page.evaluate(()=>window.__ux04History)},null,2));await page.evaluate(()=>window.__ux04StopHistory());}
    assert.equal(await page.locator('.bookmark-flash').count(),0);
    const restoredAudio=await audio().evaluate(a=>({src:a.currentSrc,time:a.currentTime,paused:a.paused}));
    assert.equal(restoredAudio.src,beforeBookmarkJump.src);assert.equal(restoredAudio.paused,false);assert.ok(restoredAudio.time>=afterBookmarkJump.time);
    const nativeSeeks=await audio().evaluate(a=>{a.removeEventListener('seeking',window.__ux04SeekListener);return window.__ux04SeekCount;});assert.equal(nativeSeeks,0,'bookmark activation and history must not seek native audio');
    log('bookmark-history-restores-manual-view-with-playing-transport',{heldTop,nativeSeeks});
    await rejoin().click();
    await page.getByRole("radio",{name:"音频",exact:true}).check();
    log("playing-bookmark-jump-holds-follow-without-seeking-or-pausing");

    if(process.env.FE17_FALLBACK_ONLY!=='1')await require("./tts-12-regressions.cjs")({
      page,
      timing,
      audio,
      nativeSeek,
      toggle,
      rejoin,
      pause,
      resume,
      log,
    });
    await toggle().click();
    await page.route("**/api/v1/audio/*/timings*", async (route) => {
      if(new URL(route.request().url()).searchParams.get('format')!=='stored-chunks-v1')return route.fulfill({status:404,contentType:'application/json',body:'{}'});
      const response = await route.fetch();
      const body = await response.json();
      await route.fulfill({
        response,
        json: { ...body, quality: "unavailable", chunks: [] },
      });
    });
    await toggle().click();
    await page
      .getByText("这段音频没有可用的跟读位置。", { exact: true })
      .waitFor();
    assert.equal(await page.locator(".rl-block").count(), 0);
    await instructions();
    await playing(page);
    await page.unroute("**/api/v1/audio/*/timings*");
    await toggle().click();
    await page.route("**/api/v1/audio/*/timings*", (route) =>
      route.fulfill({
        status: 503,
        contentType: "application/json",
        body: JSON.stringify({
          error: { code: "UNAVAILABLE", message: "合成不可用" },
        }),
      }),
    );
    await toggle().click();
    await page
      .locator(".rl-status")
      .getByRole("button", { name: "重试", exact: true })
      .waitFor();
    assert.equal(await page.locator(".rl-block").count(), 0);
    await page.unroute("**/api/v1/audio/*/timings*");
    await page
      .locator(".rl-status")
      .getByRole("button", { name: "重试", exact: true })
      .click();
    await waitMarkers();
    log(
      "synthetic-unavailable-map-and-read-failure-clear-markers-with-normal-playback-and-retry",
    );
    if(process.env.FE17_FALLBACK_ONLY==='1'){await require("./tts-12-regressions.cjs")({page,timing,audio,nativeSeek,toggle,rejoin,pause,resume,log,onlyFallback:true});log('corrected-dual-wire-fallback-and-original-supported-tail-assertions');return;}
    await capture("follow", "follow", ".rl-block");
    // A native clock crossing advances the whole block, never an estimated paragraph.
    await nativeSeek(timing.chunks[1].start_ms / 1000 - 0.3);
    await page.waitForFunction(
      (start) => document.querySelector(".rl-block")?.dataset.start === start,
      expected[0],
    );
    log("native-clock-crosses-real-stored-boundary");
    await pause();
    await capture("paused", "paused", ".rl-block");
    assert.equal(await rejoin().count(), 0);
    assert.ok(await page.locator(".rl-body.paused .rl-block").count());
    await resume();
    await page.waitForTimeout(850);
    const main = page.locator(".section-main");
    await main.hover();
    await page.mouse.wheel(0, 1400);
    await rejoin().waitFor();
    await capture("hold", "hold", ".rl-rejoin");
    log("trusted-wheel-hold-and-pause-retains-markers");
    await rejoin().click();
    await page.waitForTimeout(850);
    assert.equal(await rejoin().count(), 0);
    assert.equal(
      await page.evaluate(() => document.activeElement.matches(".rl-block")),
      true,
    );
    await page
      .locator('.sr[role="status"]')
      .getByText("已回到朗读位置", { exact: true })
      .waitFor({ state: "attached" });
    log("rejoin-focus-and-announcement");
    await main.hover();
    await page.mouse.wheel(0, 20);
    await rejoin().waitFor();
    await page.waitForTimeout(3400);
    assert.equal(await rejoin().count(), 0);
    log("three-second-visible-position-rejoins");
    // Keyboard page hold, including repeated keydown, must cancel smooth scrolling.
    await main.focus();
    await page.keyboard.down("PageDown");
    await page.keyboard.down("PageDown");
    await page.keyboard.up("PageDown");
    await rejoin().waitFor();
    await pause();
    assert.equal(await rejoin().count(), 0);
    await resume();
    await page.waitForTimeout(850);
    assert.equal(
      await rejoin().count(),
      0,
      await page.locator(".rl-status").innerText(),
    );
    log("page-key-hold-pause-and-resume");
    // Emulated touch/scrollbar paths are explicitly synthetic, not physical device evidence.
    await main.dispatchEvent("touchmove", { touches: [] });
    await rejoin().waitFor();
    await rejoin().click();
    await page.waitForTimeout(850);
    await main.dispatchEvent("pointerdown", {
      pointerType: "mouse",
      clientX: 0,
    });
    await rejoin().waitFor();
    await rejoin().click();
    await page.waitForTimeout(850);
    log("synthetic-touch-and-scrollbar-intent");

    async function pointerTarget() {
      return page.locator(".rl-body p[data-start]").evaluateAll((nodes) => {
        const v = document
            .querySelector(".section-main")
            .getBoundingClientRect(),
          dock = document.querySelector(".p0-player").getBoundingClientRect();
        const i = nodes.findIndex((n) => {
          const r = n.getBoundingClientRect();
          return r.top > v.top + 40 && r.bottom < dock.top - 80;
        });
        const r = nodes[i].getBoundingClientRect();
        return {
          i,
          start: Number(nodes[i].dataset.start),
          text: nodes[i].querySelector(".reading-paragraph-text").textContent,
          x: r.left + r.width / 2,
          y: r.top + 20,
          top: r.top,
        };
      });
    }
    // All four phone/theme combinations exercise real hit testing and flow geometry.
    for (const width of [390, 320])
      for (const theme of ["dark", "light"]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 568,
        });
        await page.emulateMedia({ colorScheme: theme });
        await pause();
        await nativeSeek(start + 0.1);
        await resume();
        await page.waitForTimeout(850);
        const t = await pointerTarget();
        await page.evaluate(() => document.activeElement.blur());
        await page.mouse.click(t.x, t.y);
        await page.locator(".rl-pill").waitFor();
        const geo = await page.locator(".rl-pill").evaluate((n) => {
          const r = n.getBoundingClientRect(),
            row = n.parentElement,
            p = row.previousElementSibling;
          return {
            width: r.width,
            height: r.height,
            hit:
              document
                .elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)
                .closest(".rl-pill") !== null,
            after: p.matches("p.tapped"),
            overlap: p.getBoundingClientRect().bottom > r.top,
            belowDock:
              r.bottom >
              document.querySelector(".p0-player").getBoundingClientRect().top,
            focus: document.activeElement.tagName,
            pTop: p.getBoundingClientRect().top,
          };
        });
        assert.ok(
          geo.width >= 44 &&
            geo.height >= 44 &&
            geo.hit &&
            geo.after &&
            !geo.overlap &&
            !geo.belowDock,
        );
        assert.equal(geo.focus, "BODY");
        assert.ok(Math.abs(geo.pTop - t.top) <= 1);
        await page.keyboard.press("Escape");
        assert.equal(await page.locator(".rl-actrow").count(), 0);
        assert.ok(
          Math.abs(
            (await page
              .locator(".rl-body p[data-start]")
              .nth(t.i)
              .evaluate((n) => n.getBoundingClientRect().top)) - geo.pTop,
          ) <= 1,
        );
        await page.mouse.click(t.x, t.y);
        await page.locator(".rl-pill").hover();
        await page.waitForTimeout(4200);
        assert.equal(
          await page.locator(".rl-pill").count(),
          1,
          "hover pauses expiry",
        );
        const before = await audio().evaluate((a) => a.currentTime);
        await page.locator(".rl-pill").click();
        await playing(page);
        assert.equal(await page.locator(".rl-actrow").count(), 0);
        assert.equal(
          await page.evaluate(() =>
            document.activeElement.matches(".rl-block"),
          ),
          true,
        );
        const after = await audio().evaluate((a) => a.currentTime);
        const targetCue = timing.chunks.find(
          (c) =>
            t.start < c.end_char &&
            t.start + Array.from(t.text).length > c.start_char &&
            c.end_ms > c.start_ms,
        );
        assert.ok(
          Math.abs(after - targetCue.start_ms / 1000) < 1.5,
          `chunk start ${after}/${targetCue.start_ms / 1000}`,
        );
        log("pill-pointer-flow-focus-seek", {
          width,
          theme,
          geo,
          before,
          after,
        });
        await page.waitForTimeout(850);
        const again = await pointerTarget();
        await page.mouse.click(again.x, again.y);
        await page.locator(".rl-pill").waitFor();
        await main.hover();
        await page.mouse.wheel(0, 1);
        await page.waitForTimeout(100);
        // Move the row just above the viewport in one real scroll operation. The
        // following paragraph must move only by that scroll, not by the removed row.
        const compensation = await page.evaluate(() => {
          const main = document.querySelector(".section-main"),
            row = document.querySelector(".rl-actrow"),
            next = row.nextElementSibling;
          const y = next.getBoundingClientRect().top,
            top = main.scrollTop,
            height = row.getBoundingClientRect().height;
          const delta =
            row.getBoundingClientRect().bottom -
            main.getBoundingClientRect().top +
            2;
          main.scrollTop += delta;
          return { y, top, height, delta, start: next.dataset.start };
        });
        await page.waitForFunction(() => !document.querySelector(".rl-actrow"));
        const compensated = await page
          .locator(`.rl-body p[data-start="${compensation.start}"]`)
          .evaluate((n) => ({
            y: n.getBoundingClientRect().top,
            top: document.querySelector(".section-main").scrollTop,
          }));
        assert.ok(
          Math.abs(compensated.y - compensation.y + compensation.delta) <= 1,
          JSON.stringify({ compensation, compensated }),
        );
        assert.ok(
          Math.abs(
            compensated.top -
              compensation.top -
              compensation.delta +
              compensation.height,
          ) <= 1,
        );
        log("pill-measured-scroll-away-compensation", {
          width,
          theme,
          compensation,
          compensated,
        });
        await rejoin().click();
        await page.waitForTimeout(850);
      }
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ colorScheme: "light" });
    await page.waitForTimeout(850);
    let t = await pointerTarget();
    await page.mouse.click(t.x, t.y);
    await capture("pill", "follow", ".rl-pill");
    await page.keyboard.press("Escape");
    // Exercise the just-enough lower-edge reveal against the actual dock, then
    // dismissal without a layout jump and ordinary four-second expiry.
    const lower = await page
      .locator(".rl-body p[data-start]")
      .evaluateAll((nodes) => {
        const dock = document
          .querySelector(".p0-player")
          .getBoundingClientRect().top;
        const main = document.querySelector(".section-main");
        const candidate = nodes.find((n) => {
          const r = n.getBoundingClientRect();
          return (
            r.top > main.getBoundingClientRect().top + 40 && r.top < dock - 100
          );
        });
        if (candidate)
          main.scrollTop +=
            candidate.getBoundingClientRect().bottom - (dock + 20);
        const i = nodes.findIndex((n) => {
          const r = n.getBoundingClientRect();
          return r.top < dock - 60 && r.bottom > dock - 60;
        });
        if (i < 0) return null;
        const r = nodes[i].getBoundingClientRect();
        return {
          i,
          x: r.left + r.width / 2,
          y: Math.min(dock - 50, r.bottom - 10),
          top: r.top,
        };
      });
    assert.ok(lower);
    await page.mouse.click(lower.x, lower.y);
    await page.locator(".rl-pill").waitFor();
    const revealed = await page.locator(".rl-pill").evaluate((n) => ({
      bottom: n.getBoundingClientRect().bottom,
      top: n.parentElement.previousElementSibling.getBoundingClientRect().top,
      limit:
        document.querySelector(".p0-player").getBoundingClientRect().top - 12,
      viewport: document.querySelector(".section-main").getBoundingClientRect()
        .top,
    }));
    assert.ok(revealed.bottom <= revealed.limit + 1);
    assert.ok(lower.y + revealed.top - lower.top >= revealed.viewport + 24);
    await page.keyboard.press("Escape");
    assert.ok(
      Math.abs(
        (await page
          .locator(".rl-body p[data-start]")
          .nth(lower.i)
          .evaluate((n) => n.getBoundingClientRect().top)) - revealed.top,
      ) <= 1,
    );
    t = await pointerTarget();
    await page.mouse.click(t.x, t.y);
    await page.locator(".rl-pill").waitFor();
    await page.mouse.move(0, 0);
    await page.waitForTimeout(4300);
    assert.equal(await page.locator(".rl-pill").count(), 0);
    log("pill-lower-edge-reveal-escape-and-expiry", { lower, revealed });
    // Selection remains available for bookmarks and never opens a seek action.
    await page
      .locator(".rl-block .reading-paragraph-text")
      .first()
      .evaluate((n) => {
        const r = document.createRange();
        r.selectNodeContents(n);
        const s = getSelection();
        s.removeAllRanges();
        s.addRange(r);
      });
    await page.locator(".rl-block .reading-paragraph-text").first().click();
    assert.equal(await page.locator(".rl-pill").count(), 0);
    await page.evaluate(() => getSelection().removeAllRanges());
    log("selection-does-not-open-pill");
    await page.locator('.rl-body p[tabindex="0"]').focus();
    assert.equal(await page.locator('.rl-body p[tabindex="0"]').count(), 1);
    const firstRoving = await page.evaluate(
      () => document.activeElement.dataset.start,
    );
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("ArrowUp");
    assert.equal(
      await page.evaluate(() => document.activeElement.dataset.start),
      firstRoving,
    );
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await playing(page);
    assert.equal(await page.locator(".rl-pill").count(), 0);
    assert.equal(
      await page.evaluate(() => document.activeElement.matches(".rl-block")),
      true,
    );
    await page.keyboard.press(" ");
    assert.equal(await page.locator(".rl-pill").count(), 0);
    log("roving-up-down-enter-space-seek-without-pill");
    // Explicit off and persisted preference preserve normal audio playback.
    await toggle().click();
    assert.equal(
      await page.locator(".rl-status,.rl-block,.rl-pill").count(),
      0,
    );
    await playing(page);
    await capture("off", "off", null);
    await page.reload();
    await toggle().waitFor();
    assert.equal(await toggle().getAttribute("aria-pressed"), "false");
    await toggle().click();
    await page.getByRole("button", { name: /播放本节|从 .* 继续/ }).click();
    await playing(page);
    await waitMarkers();
    log("default-off-persisted-device-preference-without-autoplay");
    const revision = await api(
      page,
      "POST",
      `/sections/${section.id}/revisions`,
      {
        base_revision_id: section.current_revision.id,
        text: text + "\n新版本合成尾声。",
      },
    );
    await page
      .locator(`.section-toc a[href="${new URL(url(other)).pathname}"]`)
      .click();
    await page
      .locator(`.section-toc a[href="${new URL(url(section)).pathname}"]`)
      .click();
    await page.locator(".rl-status").waitFor();
    assert.equal(await page.locator(".rl-block").count(), 0);
    await page.getByText("这段音频对应旧版本正文", { exact: false }).waitFor();
    await instructions();
    await capture("old", "old");
    log("previous-revision-has-no-markers");
    const nextJob = await generate(page, { id: section.id }, model);
    await done(page, nextJob.id);
    await page
      .getByRole("link", { name: "改播当前版本", exact: true })
      .waitFor();
    await capture("old-with-current-link", "old");
    await page.getByRole("link", { name: "改播当前版本", exact: true }).click();
    await playing(page);
    await waitMarkers();
    assert.equal(
      (await api(page, "GET", `/sections/${section.id}/audio`))
        .current_revision_id,
      revision.current_revision.id,
    );
    log("generation-transition-and-current-version-link");
    await page
      .locator(`.section-toc a[href="${new URL(url(other)).pathname}"]`)
      .click();
    await page.getByRole("link", { name: "去那一节", exact: true }).waitFor();
    await instructions();
    assert.equal(await page.locator(".rl-block").count(), 0);
    await capture("other", "other");
    await page.getByRole("link", { name: "去那一节", exact: true }).click();
    await waitMarkers();
    log("other-section-link-restores-exact-rendition");
    await page.emulateMedia({ reducedMotion: "reduce" });
    await evidence.matrix(page, "read-along-reduced-motion");
    await page.emulateMedia({ reducedMotion: "no-preference" });
    // UX-04 keeps generation reveal/focus owned by its initiating interaction,
    // including a delayed authoritative audio read while Bookmarks is selected.
    await api(page,'PUT',`/books/${book.id}/tts-defaults`,{preset_id:model.generation_preset_id});
    await api(page,'POST','/queue/pause');
    for(const width of [1440,390])for(const moved of [false,true]){
      const directory=await api(page,'GET',`/books/${book.id}`),chapterNow=directory.chapters.find(c=>c.id===chapter.id);
      const fresh=await api(page,'POST',`/chapters/${chapter.id}/sections`,{title:`延迟音频 ${width} ${moved}`,text:'用于独立队列和焦点验收的合成正文。'},{'If-Match':`"${chapterNow.version}"`});
      await page.setViewportSize({width,height:width===390?844:900});await page.evaluate(href=>{const a=document.createElement("a");a.href=href;document.body.append(a);a.click();a.remove();},url(fresh));
      const quick=page.getByRole('button',{name:'用本书默认声音生成',exact:true});await quick.waitFor();
      if(width>=1024)await page.getByRole('radio',{name:/^书签 /}).check();
      let release,seen,armed=false,jobId;const gate=new Promise(r=>release=r),ready=new Promise(r=>seen=r);
      const generatePath=`**/api/v1/sections/${fresh.id}/generate`,audioPath=`**/api/v1/sections/${fresh.id}/audio`;
      const holdRead=async route=>{if(!armed)return route.continue();const response=await route.fetch();seen();await gate;await route.fulfill({response});};
      const post=async route=>{const response=await route.fetch();jobId=(await response.json()).id;armed=true;await route.fulfill({response});};
      await page.route(audioPath,holdRead);await page.route(generatePath,post);
      try{
        const before=await audio().evaluate(a=>({src:a.currentSrc,time:a.currentTime,paused:a.paused}));await quick.click();await Promise.race([ready,page.waitForTimeout(15000).then(()=>{throw Error('Delayed generation refresh was not observed');})]);
        if(moved)await page.getByRole('button',{name:'阅读设置',exact:true}).click();release();
        if(moved){await page.getByRole('dialog',{name:'阅读设置',exact:true}).waitFor();await page.waitForTimeout(150);assert.equal(await page.getByRole('dialog',{name:'本节音频',exact:true}).count(),0);if(width>=1024)assert.equal(await page.getByRole('radio',{name:/^书签 /}).isChecked(),true);await page.keyboard.press('Escape');}
        else{const surface=width>=1024?page.locator('.section-reader-side'):page.getByRole('dialog',{name:'本节音频',exact:true});await surface.locator(`#audio-job-${jobId}`).waitFor();await page.waitForFunction(id=>document.activeElement?.id===`audio-job-${id}`,jobId);assert.equal(await surface.getByRole('button',{name:'暂停',exact:true}).isEnabled(),true);if(width<1024)await page.keyboard.press('Escape');}
        const after=await audio().evaluate(a=>({src:a.currentSrc,time:a.currentTime,paused:a.paused}));assert.equal(after.src,before.src);assert.equal(after.paused,before.paused);assert.ok(after.time>=before.time);
        log(`delayed-generation-reveal-focus-owner-${width}-moved-${moved}`,{jobId,transport:after});
      }finally{release();await page.unroute(audioPath,holdRead);await page.unroute(generatePath,post);}
    }
    await api(page,'POST','/queue/resume');
    await evidence.finish();
    await compare(browser, manifest);
    fs.writeFileSync(
      path.join(out, "read-along-comparisons.json"),
      JSON.stringify(manifest, null, 2),
    );
    fs.writeFileSync(
      path.join(out, "report.md"),
      `# TTS-12 跟读检查\n\n代码版本 ${process.env.SOURCE_SHA}。使用 Linux 容器中的 Thorium ${browser.version()}，设备像素比为 2。全部 ${checks.length} 个场景通过。\n\n模拟 MiniMax 生成 MP3，由后台任务完成发布。检查了分段边界、原生音频控件的跳转、时间更新、播放与暂停。测试没有调用付费服务、开放宿主机端口或读取用户媒体。390×844 和 1440×900 窗口均对照了明暗两种主题的完整页面和对应组件，另检查 320、768 像素的重排和减少动效模式。合成正文与分段范围可能不同。组件属性见 results.json。\n\n点击、滚轮和键盘操作由浏览器自动完成。触摸和滚动条检查仅模拟事件，仍需在真机验证手势、滚动条拖动、屏幕阅读器播报和收听质量。详见 checks.json、timings.json、对照图和清理记录。\n`,
    );
  } catch (e) {
    await page
      .screenshot({ path: path.join(out, "failure.png") })
      .catch(() => {});
    fs.writeFileSync(
      path.join(out, "failure.txt"),
      e.stack + "\n" + (await page.locator("body").innerText()),
    );
    throw e;
  } finally {
    await context.close();
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
