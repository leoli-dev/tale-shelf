const assert = require("node:assert/strict");

// Trusted pointer input during measurable native motion, rather than merely
// opening a row before a cue frame has committed its scroll.
module.exports = async function ({ page, timing, audio, nativeSeek, resume, rejoin, log }) {
  const finalStart = timing.chunks.at(-1).start_ms / 1000;
  const capture = () => page.evaluate(() => {
    const main = document.querySelector(".section-main"),
      row = document.querySelector(".rl-actrow"),
      rail = document.querySelector(".rl-block"),
      media = document.querySelector("audio:not([data-preview-audio])");
    return {
      scroll: main.scrollTop, top: main.getBoundingClientRect().top,
      bottom: document.querySelector(".p0-player").getBoundingClientRect().top,
      row: row && { top: row.getBoundingClientRect().top, bottom: row.getBoundingClientRect().bottom },
      rail: rail?.getBoundingClientRect().top,
      comfortable: main.getBoundingClientRect().top + main.clientHeight * 0.28,
      time: media.currentTime, paused: media.paused,
      hold: !!document.querySelector(".rl-rejoin"),
      calls: window.__pillMotion.calls.slice(), events: window.__pillMotion.events.slice(),
    };
  });
  await page.emulateMedia({ reducedMotion: "no-preference" });
  for (const mode of ["Escape", "outside", "expiry", "wheel-away", "pause", "seek", "activate", "replace", "selection", "bookmark"]) {
    await page.keyboard.press("Escape");
    if (await audio().evaluate((a) => a.paused)) await resume();
    if (await rejoin().count()) await rejoin().click();
    await nativeSeek(finalStart - 3.5);
    await page.waitForFunction(() => document.querySelector(".rl-status").textContent.includes("第 2 /"));
    await page.waitForTimeout(1050);
    await page.evaluate(() => {
      const main = document.querySelector(".section-main"), original = main.scrollTo;
      const calls = [], events = [];
      main.scrollTo = function (options) {
        calls.push({ ...options, before: main.scrollTop, at: performance.now() });
        return original.call(this, options);
      };
      const record = (e) => events.push({ type: e.type, trusted: e.isTrusted,
        paragraph: e.target.closest?.("p[data-start]")?.dataset.start });
      window.addEventListener("click", record, true);
      window.__pillMotion = { calls, events, restore() {
        main.scrollTo = original;
        window.removeEventListener("click", record, true);
      } };
    });
    try {
      await page.waitForFunction(() => {
        const main = document.querySelector(".section-main"),
          call = window.__pillMotion.calls.find((c) => c.behavior === "smooth");
        return call && main.scrollTop > call.before + 30 && main.scrollTop < call.top - 900;
      });
      const moving = await capture();
      const point = await page.locator(".rl-body p[data-start]").evaluateAll((nodes) => {
        const main = document.querySelector(".section-main").getBoundingClientRect(),
          bottom = document.querySelector(".p0-player").getBoundingClientRect().top;
        const p = nodes.find((p) => {
          const r = p.getBoundingClientRect();
          return r.top > main.top + 280 && r.top < main.top + 480 && r.bottom < bottom - 80;
        });
        const r = p.getBoundingClientRect(), b = p.querySelector("button").getBoundingClientRect();
        return { x: r.x + r.width / 2, y: r.top + r.height * 0.4, start: p.dataset.start,
          bookmark: { x: b.x + b.width / 2, y: b.y + b.height / 2 } };
      });
      if (mode === "selection") await page.locator(`p[data-start="${point.start}"] .reading-paragraph-text`).evaluate((p) => {
        const range = document.createRange(); range.selectNodeContents(p);
        getSelection().removeAllRanges(); getSelection().addRange(range);
      });
      const target = mode === "bookmark" ? point.bookmark : point;
      await page.mouse.click(target.x, target.y);
      if (["selection", "bookmark"].includes(mode)) {
        await page.waitForTimeout(1300);
        const settled = await capture();
        assert.equal(settled.row, null);
        assert.equal(settled.calls.length, 1, JSON.stringify(settled));
        assert.ok(Math.abs(settled.rail - settled.comfortable) <= 2);
        log("rejected-paragraph-activation-preserves-native-motion", { mode, moving, settled });
        await page.evaluate(() => getSelection().removeAllRanges());
        await page.keyboard.press("Escape");
        continue;
      }
      await page.locator(".rl-actrow").waitFor();
      const opened = await capture();
      assert.ok(opened.row.top > opened.top && opened.row.bottom < opened.bottom, JSON.stringify(opened));
      assert.equal(opened.calls.length, 2, "no reveal needed: original follow and instant stop only");
      assert.equal(opened.calls[1].behavior, "instant");
      assert.equal(opened.calls[1].top, opened.calls[1].before);
      // Chromium can publish a final compositor offset after the instant stop.
      // Sample that bounded native settlement, then require a stationary row
      // throughout the remainder of the original animation duration.
      await page.waitForTimeout(100);
      const stopped = await capture();
      const protectedSamples = [];
      for (let i = 0; i < 5; i++) {
        await page.waitForTimeout(250);
        const sample = await capture();
        protectedSamples.push(sample);
        assert.ok(sample.row && sample.row.top > sample.top && sample.row.bottom < sample.bottom, JSON.stringify(sample));
        assert.ok(Math.abs(sample.scroll - stopped.scroll) <= 1, JSON.stringify({ mode, opened, stopped, sample }));
      }
      const protectedRow = protectedSamples.at(-1);
      assert.equal(protectedRow.calls.length, 2);
      let interrupted;
      if (mode === "wheel-away") {
        await page.locator(".section-main").hover();
        await page.mouse.wheel(0, 1400);
        await rejoin().waitFor();
        await page.waitForTimeout(300);
        interrupted = await capture();
        await page.keyboard.press("Escape");
      } else if (mode === "pause") {
        await page.locator(".p0-capsule").getByRole("button", { name: "暂停", exact: true }).click();
        await page.waitForFunction(() => document.querySelector("audio:not([data-preview-audio])").paused);
        interrupted = await capture();
      } else if (mode === "seek") {
        await nativeSeek(timing.chunks[1].start_ms / 1000 + 1);
        await page.waitForTimeout(150);
        interrupted = await capture();
        await page.keyboard.press("Escape");
      } else if (mode === "activate") {
        await page.locator(".rl-pill").click();
      } else if (mode === "replace") {
        const other = await page.locator(".rl-body p[data-start]").evaluateAll((nodes) => {
          const tapped = document.querySelector("p.tapped"),
            top = document.querySelector(".section-main").getBoundingClientRect().top,
            bottom = document.querySelector(".p0-player").getBoundingClientRect().top;
          const p = nodes.find((p) => p !== tapped && p.getBoundingClientRect().top > top + 80 && p.getBoundingClientRect().bottom < bottom - 80);
          const box = p.getBoundingClientRect(); return { x: box.x + box.width / 2, y: box.top + 15 };
        });
        await page.mouse.click(other.x, other.y);
        await page.locator(".rl-actrow").waitFor();
        await page.keyboard.press("Escape");
      } else if (mode === "outside") await page.mouse.click(10, 10);
      else if (mode === "Escape") await page.keyboard.press("Escape");
      else await page.mouse.move(0, 0);
      await page.locator(".rl-actrow").waitFor({ state: "detached", timeout: 5500 });
      await page.waitForTimeout(1400);
      const settled = await capture();
      if (["wheel-away", "pause", "seek"].includes(mode)) {
        assert.ok(Math.abs(settled.scroll - interrupted.scroll) <= 1, JSON.stringify({ interrupted, settled }));
        assert.equal(settled.hold, mode === "wheel-away");
        assert.equal(settled.paused, mode === "pause");
        assert.equal(settled.calls.filter((c) => c.behavior === "smooth").length, 1);
      } else {
        assert.ok(Math.abs(settled.rail - settled.comfortable) <= 2, JSON.stringify(settled));
        assert.equal(settled.hold, false);
        assert.equal(settled.paused, false);
        assert.equal(settled.calls.filter((c) => c.behavior === "smooth").length, 2);
      }
      await page.waitForTimeout(450);
      assert.equal((await capture()).calls.length, settled.calls.length);
      assert.ok(settled.events.some((e) => e.type === "click" && e.trusted && e.paragraph === point.start));
      log("native-in-flight-paragraph-row-lifecycle", { mode, moving, opened, stopped, protectedSamples, interrupted, settled });
    } finally {
      await page.evaluate(() => window.__pillMotion.restore());
    }
  }
  // A settled follow followed by intentional row reveal must not become a new
  // deferred follow when another paragraph replaces the open row.
  for (const replace of [false, true]) {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.keyboard.press("Escape");
    if (await audio().evaluate((a) => a.paused)) await resume();
    if (await rejoin().count()) await rejoin().click();
    await nativeSeek(finalStart + 1);
    await page.waitForTimeout(1250);
    // Set a viewport edge through a real paragraph, avoiding a margin gap at a
    // fixed y coordinate. Resizing does not inject a reader scroll or hold.
    const edge = await page.locator(".rl-body p[data-start]").evaluateAll((nodes) => {
      const top = document.querySelector(".section-main").getBoundingClientRect().top,
        bottom = document.querySelector(".p0-player").getBoundingClientRect().top;
      const p = nodes.find((p) => p.getBoundingClientRect().bottom > top + 350 && p.getBoundingClientRect().bottom < bottom - 40);
      return { start: p.dataset.start, height: Math.round(p.getBoundingClientRect().bottom + 80) };
    });
    await page.setViewportSize({ width: 1440, height: edge.height });
    assert.equal(await rejoin().count(), 0);
    await page.evaluate(() => {
      const main = document.querySelector(".section-main"), original = main.scrollTo;
      const calls = [];
      main.scrollTo = function (options) { calls.push(options); return original.call(this, options); };
      window.__settledPill = { calls, restore() { main.scrollTo = original; } };
    });
    try {
      const lower = await page.locator(`.rl-body p[data-start="${edge.start}"]`).evaluate((p) => {
        const bottom = document.querySelector(".p0-player").getBoundingClientRect().top;
        const r = p.getBoundingClientRect();
        return { x: r.x + r.width / 2, y: Math.min(bottom - 25, r.bottom - 10) };
      });
      await page.mouse.click(lower.x, lower.y);
      await page.locator(".rl-actrow").waitFor();
      assert.equal(await page.evaluate(() => window.__settledPill.calls.length), 1, "intentional reveal only");
      if (replace) {
        const other = await page.locator(".rl-body p[data-start]").evaluateAll((nodes) => {
          const top = document.querySelector(".section-main").getBoundingClientRect().top;
          const p = nodes.find((p) => !p.matches(".tapped") && p.getBoundingClientRect().top > top + 100);
          const r = p.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.top + 15 };
        });
        await page.mouse.click(other.x, other.y);
        await page.locator(".rl-actrow").waitFor();
      }
      const before = await page.locator(".section-main").evaluate((n) => n.scrollTop);
      await page.keyboard.press("Escape");
      await page.waitForTimeout(450);
      const after = await page.locator(".section-main").evaluate((n) => n.scrollTop),
        calls = await page.evaluate(() => window.__settledPill.calls);
      assert.ok(Math.abs(after - before) <= 1);
      assert.ok(calls.every((c) => c.behavior === "instant"), JSON.stringify(calls));
      log("settled-follow-row-reveal-does-not-requeue-cue", { replace, before, after, calls });
    } finally {
      await page.evaluate(() => window.__settledPill.restore());
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
};
