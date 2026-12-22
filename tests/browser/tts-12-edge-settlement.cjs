const assert = require("node:assert/strict");

// Derived from the independent upper-edge repro: native clock, measurable
// travel, trusted click and compositor events, with no injected scroll events.
module.exports = async ({ page, timing, audio, nativeSeek, resume, rejoin, log }) => {
  const boundary = timing.chunks.at(-1).start_ms / 1000;
  let full = 0, partial = 0;
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
    await page.emulateMedia({ reducedMotion: "no-preference" });
    for (const mode of ["Escape", "outside", "expiry", "wheel", "keyboard", "keyboard-pill", "touch", "scrollbar", "touch-tap", "close-now", "pause-now", "seek-now", "focus"]) {
      await page.keyboard.press("Escape");
      if (await audio().evaluate(a => a.paused)) await resume();
      if (await rejoin().count()) await rejoin().click();
      await nativeSeek(boundary - 3.2);
      await page.waitForFunction(() => document.querySelector(".rl-status").textContent.includes("第 2 /"));
      if (await rejoin().count()) await rejoin().click();
      await page.waitForTimeout(1100);
      await page.evaluate(() => {
        const main = document.querySelector(".section-main"), original = main.scrollTo;
        const calls = [], traces = [];
        const record = (type, e) => {
          const r = main.querySelector(".rl-actrow")?.getBoundingClientRect();
          traces.push({ type, trusted: e?.isTrusted, at: performance.now(), scroll: main.scrollTop,
            top: r?.top, bottom: r?.bottom, paragraph: e?.target.closest?.("p[data-start]")?.dataset.start });
        };
        main.scrollTo = function(options) {
          calls.push({ ...options, before: main.scrollTop, at: performance.now() });
          return original.call(this, options);
        };
        const input = e => {
          if (e.type !== "scroll" || e.target === main) record(e.type, e);
        };
        for (const name of ["click", "wheel", "keydown", "touchmove", "pointerdown", "scroll"])
          window.addEventListener(name, input, true);
        const observer = new MutationObserver(list => {
          for (const m of list) for (const n of m.addedNodes)
            if (n.matches?.(".rl-actrow")) record("inserted");
        });
        observer.observe(main, { childList: true, subtree: true });
        window.__edge = { calls, traces, top: main.getBoundingClientRect().top, dispose() {
          main.scrollTo = original; observer.disconnect();
          for (const name of ["click", "wheel", "keydown", "touchmove", "pointerdown", "scroll"])
            window.removeEventListener(name, input, true);
        } };
      });
      try {
        const point = await (await page.waitForFunction(mode => {
          const main = document.querySelector(".section-main"), first = window.__edge.calls[0], top = window.__edge.top;
          if (first?.behavior !== "smooth" || main.scrollTop < first.before + 380 || main.scrollTop > first.top - 600) return false;
          const p = Array.from(main.querySelectorAll("p[data-start]")).find(p => {
            const r = p.getBoundingClientRect();
            return r.bottom > top + (mode === "outside" ? 60 : 12) && r.bottom < top + 98;
          });
          if (!p) return false;
          const r = p.getBoundingClientRect();
          return { x: r.x + r.width / 2, y: Math.max(top + 8, r.top + 10), start: p.dataset.start };
        }, mode)).jsonValue();
        await page.mouse.click(point.x, point.y);
        if (mode === "close-now") await page.keyboard.press("Escape");
        if (mode === "pause-now")
          await page.locator(".p0-capsule").getByRole("button", { name: "暂停", exact: true }).click();
        if (mode === "seek-now") await nativeSeek(boundary + 1);
        if (mode === "focus") await page.locator(".rl-pill").focus();
        if (mode === "wheel") await page.mouse.wheel(0, 650);
        if (mode === "keyboard" || mode === "keyboard-pill") {
          await page.locator(mode === "keyboard-pill" ? ".rl-pill" : ".section-main").evaluate(m => m.focus({ preventScroll: true }));
          await page.keyboard.press("PageDown");
        }
        if (mode === "touch" || mode === "touch-tap") {
          const cdp = await page.context().newCDPSession(page);
          await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
          const x = mode === "touch-tap" ? await page.locator(".section-main").evaluate(m => m.getBoundingClientRect().left + 2) : point.x;
          await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y: 400 }] });
          if (mode === "touch") for (const y of [360, 300, 220])
            await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y }] });
          await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
          await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
          await cdp.detach();
        }
        if (mode === "scrollbar") {
          const gutter = await page.locator(".section-main").evaluate(m => {
            const r = m.getBoundingClientRect();
            return { x: r.right - 3, y: r.top + m.clientHeight * 0.7 };
          });
          await page.mouse.click(gutter.x, gutter.y);
        }
        await page.waitForTimeout(450);
        const capture = () => page.evaluate(() => {
          const main = document.querySelector(".section-main"), row = main.querySelector(".rl-actrow"), r = row?.getBoundingClientRect();
          return { calls: window.__edge.calls.slice(), traces: window.__edge.traces.slice(), top: window.__edge.top,
            bottom: document.querySelector(".p0-player").getBoundingClientRect().top,
            row: r && { top: r.top, bottom: r.bottom }, scroll: main.scrollTop,
            rail: document.querySelector(".rl-block").getBoundingClientRect().top,
            comfortable: window.__edge.top + main.clientHeight * 0.28, hold: !!document.querySelector(".rl-rejoin") };
        });
        const settled = await capture(), inserted = settled.traces.find(e => e.type === "inserted");
        assert.ok(settled.traces.some(e => e.type === "click" && e.trusted && e.paragraph === point.start));
        assert.ok(inserted && inserted.top >= settled.top && inserted.bottom < settled.bottom, JSON.stringify(settled));
        const manual = ["wheel", "keyboard", "keyboard-pill", "touch", "scrollbar"].includes(mode);
        if (manual) {
          log("native-upper-edge-fresh-input-trace", { width, mode, point, settled });
          const kind = { wheel: "wheel", keyboard: "keydown", "keyboard-pill": "keydown", touch: "touchmove", scrollbar: "pointerdown" }[mode];
          assert.ok(settled.traces.some(e => e.type === kind && e.trusted && e.at > inserted.at && e.at - inserted.at < 150), JSON.stringify(settled));
          assert.equal(settled.hold, true, JSON.stringify(settled));
          assert.equal(settled.calls.filter(c => c.behavior === "smooth").length, 1);
          assert.ok(settled.calls.slice(2).every(c => c.top === c.before || c.top !== settled.calls[1].top), "fresh input must revoke the old anchor");
          assert.ok(Math.abs(settled.scroll - inserted.scroll) > 1, "require physical reader movement after fresh input");
          await page.keyboard.press("Escape");
        } else if (mode === "pause-now" || mode === "seek-now") {
          assert.equal(settled.calls.filter(c => c.behavior === "smooth").length, 1);
          assert.ok(settled.calls.slice(2).every(c => c.top === c.before || c.top !== settled.calls[1].top));
          assert.equal(await audio().evaluate(a => a.paused), mode === "pause-now");
          await page.keyboard.press("Escape");
        } else if (mode === "touch-tap" || mode === "close-now") {
          assert.equal(settled.hold, false);
          assert.equal(settled.row, undefined);
          assert.ok(settled.traces.some(e => e.type === (mode === "touch-tap" ? "pointerdown" : "keydown") && e.trusted && e.at > inserted.at));
        } else {
          const clips = settled.traces.filter(e => e.type === "scroll" && e.top < settled.top);
          if (clips.some(e => e.bottom <= settled.top)) full++;
          if (clips.some(e => e.bottom > settled.top)) partial++;
          assert.ok(settled.row && settled.row.top >= settled.top && settled.row.bottom <= settled.bottom, JSON.stringify(settled));
          assert.equal(settled.hold, false);
          assert.ok(settled.calls.length <= 3, "at most one settlement correction");
          if (mode === "Escape" || mode === "outside")
            await page.screenshot({ path: `${process.env.EVIDENCE_DIR}/edge-${width}-${mode}.png` });
          await page.waitForTimeout(700);
          assert.ok(Math.abs((await capture()).scroll - settled.scroll) <= 1);
          if (mode === "focus") {
            await page.waitForTimeout(3300);
            assert.equal(await page.locator(".rl-pill").evaluate(p => p === document.activeElement), true);
            await page.keyboard.press("Escape");
            assert.equal(await page.evaluate(() => document.activeElement.dataset.start), point.start);
          } else if (mode === "Escape") await page.keyboard.press("Escape");
          else if (mode === "outside") {
            const gap = await page.locator(".p0-header .crumbs [aria-current]").boundingBox();
            assert.ok(gap.width > 2);
            await page.mouse.click(gap.x + gap.width / 2, gap.y + gap.height / 2);
          }
          else await page.mouse.move(0, 0);
        }
        await page.locator(".rl-actrow").waitFor({ state: "detached", timeout: 5500 });
        await page.waitForTimeout(1400);
        const dismissed = await capture();
        if (manual || mode === "pause-now" || mode === "seek-now")
          assert.equal(dismissed.calls.filter(c => c.behavior === "smooth").length, 1, JSON.stringify({ mode, settled, dismissed }));
        else {
          assert.ok(Math.abs(dismissed.rail - dismissed.comfortable) <= 2, JSON.stringify(dismissed));
          assert.equal(dismissed.calls.filter(c => c.behavior === "smooth").length, 2);
        }
        await page.waitForTimeout(400);
        assert.equal((await capture()).calls.length, dismissed.calls.length);
        log("native-upper-edge-owned-settlement", { width, mode, point, settled, dismissed });
      } finally { await page.evaluate(() => window.__edge.dispose()); }
    }
  }
  assert.ok(full > 0, "require useful compositor travel causing full top clipping");
  assert.ok(partial > 0, "require useful compositor travel causing partial top clipping");
  log("native-upper-edge-clipping-coverage", { full, partial });
  await page.setViewportSize({ width: 1440, height: 900 });
  // Reflow can produce an unowned native scroll. Restore fixture follow state
  // before handing back to the retained desktop regression sequence.
  await page.waitForTimeout(200);
  if (await rejoin().count()) {
    await rejoin().click();
    await page.waitForTimeout(1250);
  }
};
