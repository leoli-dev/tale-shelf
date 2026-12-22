// Real generated MP3/native clock. Only the supported-tail case intercepts the
// timing projection; it never changes audio duration or invents a final cue.
const assert = require("node:assert/strict");
module.exports = async function ({
  page,
  timing,
  audio,
  nativeSeek,
  toggle,
  rejoin,
  pause,
  resume,
  log,
  onlyFallback = false,
}) {
  const main = page.locator(".section-main");
  const row = page.locator(".rl-actrow");
  const position = () => main.evaluate((n) => n.scrollTop);
  const state = () =>
    page.evaluate(() => {
      const main = document.querySelector(".section-main"),
        rail = document.querySelector(".rl-block"),
        media = document.querySelector("audio:not([data-preview-audio])");
      return {
        scroll: main.scrollTop,
        railTop: rail?.getBoundingClientRect().top,
        comfortable:
          main.getBoundingClientRect().top + main.clientHeight * 0.28,
        hold: !!document.querySelector(".rl-rejoin"),
        focus: document.activeElement.className,
        time: media.currentTime,
        paused: media.paused,
        pill: !!document.querySelector(".rl-actrow"),
        status: document.querySelector(".rl-status").textContent,
      };
    });
  const open = async () => {
    const point = await page
      .locator(".rl-body p[data-start]")
      .evaluateAll((nodes) => {
        const top = document
          .querySelector(".section-main")
          .getBoundingClientRect().top;
        const bottom = document
          .querySelector(".p0-player")
          .getBoundingClientRect().top;
        const p = nodes.find((n) => {
          const r = n.getBoundingClientRect();
          return r.top > top + 40 && r.bottom < bottom - 80;
        });
        const r = p.getBoundingClientRect();
        return { x: r.x + r.width / 2, y: r.y + 15 };
      });
    await page.mouse.click(point.x, point.y);
    await row.waitFor();
    await page.mouse.move(0, 0);
  };
  const block = (n) =>
    page.waitForFunction(
      (n) =>
        document.querySelector(".rl-status").textContent.includes(`第 ${n} /`),
      n,
    );
  const finalStart = timing.chunks.at(-1).start_ms / 1000;
  if (onlyFallback) { await supportedTail(); return; }
  for (const reduced of [false, true]) {
    await page.emulateMedia({
      reducedMotion: reduced ? "reduce" : "no-preference",
    });
    await nativeSeek(finalStart - 2.5);
    await block(timing.chunks.length - 1);
    await page.waitForTimeout(1000);
    await open();
    const opened = await state();
    await block(timing.chunks.length);
    const deferred = await state();
    assert.ok(Math.abs(deferred.scroll - opened.scroll) <= 1);
    await page.keyboard.press("Escape");
    await page.waitForTimeout(1200);
    const flushed = await state();
    assert.ok(
      Math.abs(flushed.railTop - flushed.comfortable) <= 2,
      JSON.stringify(flushed),
    );
    assert.equal(flushed.hold, false);
    await open();
    const same = await position();
    await page.keyboard.press("Escape");
    await page.waitForTimeout(300);
    assert.ok(
      Math.abs((await position()) - same) <= 1,
      "same-block dismissal must not follow",
    );
    log("native-final-block-deferred-once-and-same-block-no-scroll", {
      reduced,
      opened,
      deferred,
      flushed,
    });
  }
  for (const dismissal of ["outside", "expiry"]) {
    await nativeSeek(finalStart - 2.5);
    await block(timing.chunks.length - 1);
    await page.waitForTimeout(200);
    await open();
    await block(timing.chunks.length);
    if (dismissal === "outside")
      await toggle()
        .focus()
        .then(() => page.mouse.click(10, 10));
    else await row.waitFor({ state: "detached", timeout: 5000 });
    await page.waitForTimeout(250);
    const flushed = await state();
    assert.ok(Math.abs(flushed.railTop - flushed.comfortable) <= 2);
    assert.equal(flushed.hold, false);
    log("deferred-follow-on-" + dismissal, { flushed });
  }
  await open();
  await nativeSeek(finalStart + 0.1);
  await page.waitForTimeout(150);
  const sought = await position();
  await page.keyboard.press("Escape");
  await page.waitForTimeout(250);
  assert.ok(
    Math.abs((await position()) - sought) <= 1,
    "native seek clears pending intent even in the same block",
  );
  log("native-seek-with-open-pill-does-not-fake-dismissal-follow");
  // A pause cancels deferred intent; dismissal must not scroll paused media.
  await nativeSeek(finalStart - 2.5);
  await block(timing.chunks.length - 1);
  await page.waitForTimeout(200);
  await open();
  await block(timing.chunks.length);
  await page.waitForTimeout(300);
  const paused = await position();
  const pauseButton = page.locator('.p0-player [aria-label="暂停"]');
  const pauseBox = await pauseButton.boundingBox();
  await page.mouse.move(
    pauseBox.x + pauseBox.width / 2,
    pauseBox.y + pauseBox.height / 2,
  );
  await page.mouse.down();
  const down = await position();
  await page.mouse.up();
  await page.waitForFunction(
    () => document.querySelector("audio:not([data-preview-audio])").paused,
  );
  const up = await position();
  assert.ok(
    Math.abs(down - paused) <= 1,
    "pointerdown must not flush before Pause click",
  );
  assert.ok(
    Math.abs(up - paused) <= 1,
    "pointerup/click must preserve paused position",
  );
  await page.keyboard.press("Escape");
  await page.waitForTimeout(300);
  assert.ok(Math.abs((await position()) - paused) <= 1);
  await resume();
  await page.waitForTimeout(250);
  log("pause-cancels-deferred-follow", { before: paused, down, up });

  await page.emulateMedia({ reducedMotion: "no-preference" });
  for (const mode of ["control", "ancestor-click", "pointerup-only", "pause", "scrub", "reader-wheel"]) {
    if (await audio().evaluate((a) => a.paused)) await resume();
    await nativeSeek(finalStart - 3.5);
    await block(timing.chunks.length - 1);
    await page.waitForTimeout(1050);
    const start = await state();
    assert.equal(start.pill, false);
    assert.ok(Math.abs(start.railTop - start.comfortable) <= 2);
    const button = await pauseButton.boundingBox();
    await page.mouse.move(button.x + button.width / 2, button.y + button.height / 2);
    await page.evaluate((forced) => {
      const main = document.querySelector(".section-main"), original = main.scrollTo;
      const records = { calls: [], events: [] };
      main.scrollTo = function (options) {
        records.calls.push({ ...options, before: main.scrollTop });
        return original.call(this, options);
      };
      const record = (e) => {
        records.events.push({ type: e.type, trusted: e.isTrusted,
          control: !!e.target.closest(".player-transport,.player-timeline") });
        if (forced && e.type === "click") e.stopImmediatePropagation();
      };
      for (const name of ["pointerdown", "pointerup", "click"])
        window.addEventListener(name, record, true);
      window.__flight = { records, restore() {
        main.scrollTo = original;
        for (const name of ["pointerdown", "pointerup", "click"])
          window.removeEventListener(name, record, true);
      } };
    }, mode === "pointerup-only");
    try {
      // Observe physical motion, not just a queued scrollTo or sampled store cue.
      await page.waitForFunction(() => {
        const call = window.__flight.records.calls.find((c) => c.behavior === "smooth");
        const main = document.querySelector(".section-main");
        return call && main.scrollTop > call.before + 30 && main.scrollTop < call.top - 200;
      });
      const moving = await state();
      assert.equal(moving.pill, false);
      let stopped, held;
      if (mode === "reader-wheel") {
        await page.mouse.down();
        const box = await main.boundingBox();
        await page.mouse.move(box.x + box.width / 2, box.y + 100);
        await page.mouse.wheel(0, -120);
        await rejoin().waitFor();
        await page.mouse.move(10, 10);
        await page.mouse.up();
        await page.waitForTimeout(150);
        stopped = await state();
      } else if (mode === "scrub") {
        const slider = await page.locator('.p0-capsule [role=slider][aria-label="播放进度"]:visible').boundingBox();
        await page.mouse.move(slider.x + slider.width * 0.55, slider.y + slider.height / 2);
        await page.mouse.down();
        await page.waitForTimeout(100);
        stopped = await state();
        await page.waitForTimeout(250);
        held = await state();
        assert.ok(Math.abs(held.scroll - stopped.scroll) <= 1, JSON.stringify({ stopped, held }));
        await page.mouse.up();
      } else if (mode !== "control") {
        await page.mouse.down();
        await page.waitForTimeout(200);
        held = await state();
        if (mode !== "pause") await page.mouse.move(10, 10);
        await page.mouse.up();
        if (mode === "pause") {
          await page.waitForFunction(() => document.querySelector("audio:not([data-preview-audio])").paused);
          await page.waitForTimeout(100);
          stopped = await state();
        }
      }
      await page.waitForTimeout(1650);
      const settled = await state();
      const records = await page.evaluate(() => window.__flight.records);
      if (["control", "ancestor-click", "pointerup-only"].includes(mode)) {
        assert.ok(Math.abs(settled.railTop - settled.comfortable) <= 2, JSON.stringify(settled));
        assert.equal(settled.paused, false);
        assert.equal(settled.hold, false);
        assert.equal(records.calls.length, 1, JSON.stringify(records));
        assert.equal(records.calls[0].behavior, "smooth");
        if (mode !== "control") {
          assert.ok(held.scroll > moving.scroll, "unactivated capture must let motion continue");
          assert.ok(records.events.some((e) => e.type === "click" && e.trusted && !e.control));
        }
      } else if (mode === "scrub") {
        assert.equal(settled.paused, false);
        assert.equal(settled.hold, false);
        assert.ok(Math.abs(settled.railTop - settled.comfortable) <= 2);
        assert.match(settled.focus, /ts-scrubber/);
      } else {
        assert.ok(Math.abs(settled.scroll - stopped.scroll) <= 1, JSON.stringify({ stopped, settled }));
        assert.equal(settled.paused, mode === "pause");
        assert.equal(settled.hold, mode === "reader-wheel");
      }
      await page.waitForTimeout(400);
      assert.equal(await page.evaluate(() => window.__flight.records.calls.length), records.calls.length,
        "later native timeupdates must not duplicate or resurrect motion");
      log("native-in-flight-follow-transport", { mode, start, moving, held, stopped, settled, ...records });
    } finally {
      await page.evaluate(() => window.__flight.restore());
    }
    if (mode === "reader-wheel") {
      await rejoin().click();
      await page.waitForTimeout(1050);
    }
  }
  if (await audio().evaluate((a) => a.paused)) await resume();

  await require("./tts-12-pill-motion.cjs")({ page, timing, audio, nativeSeek, resume, rejoin, log });
  await require("./tts-12-edge-settlement.cjs")({ page, timing, audio, nativeSeek, resume, rejoin, log });

  for (const reduced of [false, true]) {
    await page.emulateMedia({
      reducedMotion: reduced ? "reduce" : "no-preference",
    });
    for (const forced of [false, true]) {
      await nativeSeek(finalStart - 2.5);
      await block(timing.chunks.length - 1);
      await page.waitForTimeout(1000);
      await open();
      const opened = await state();
      // The native final crossover and its cue frame must precede pointerdown.
      // No later boundary exists to rescue a lost deferred transition.
      await block(timing.chunks.length);
      await page.waitForTimeout(300);
      const deferred = await state();
      assert.equal(await row.count(), 1);
      assert.ok(Math.abs(deferred.scroll - opened.scroll) <= 1);
      assert.ok(Math.abs(deferred.railTop - deferred.comfortable) > 100);
      await page.evaluate((forced) => {
        window.__transportEvents = [];
        window.__transportScrolls = [];
        const main = document.querySelector(".section-main"),
          original = main.scrollTo.bind(main);
        main.scrollTo = (...args) => {
          window.__transportScrolls.push(args[0]);
          original(...args);
        };
        window.__transportEvent = (e) => {
          window.__transportEvents.push({
            type: e.type,
            trusted: e.isTrusted,
            control: !!e.target.closest(".player-transport"),
          });
          if (forced && e.type === "click") e.stopImmediatePropagation();
        };
        for (const name of ["pointerdown", "pointerup", "click"])
          window.addEventListener(name, window.__transportEvent, true);
        window.__restoreTransportProbe = () => {
          main.scrollTo = original;
          for (const name of ["pointerdown", "pointerup", "click"])
            window.removeEventListener(name, window.__transportEvent, true);
        };
      }, forced);
      let released, calls, events;
      try {
        const dragButton = await pauseButton.boundingBox();
        await page.mouse.move(
          dragButton.x + dragButton.width / 2,
          dragButton.y + dragButton.height / 2,
        );
        await page.mouse.down();
        assert.ok(Math.abs((await position()) - deferred.scroll) <= 1);
        assert.equal(await row.count(), 0);
        await page.mouse.move(10, 10);
        await page.mouse.up();
        await page.waitForTimeout(1300);
        released = await state();
        ({ calls, events } = await page.evaluate(() => ({
          calls: window.__transportScrolls,
          events: window.__transportEvents,
        })));
        assert.ok(
          Math.abs(released.railTop - released.comfortable) <= 2,
          JSON.stringify(released),
        );
        assert.equal(released.hold, false);
        assert.equal(await audio().evaluate((a) => a.paused), false);
        assert.equal(calls.length, 1, JSON.stringify(calls));
        assert.equal(calls[0].behavior, reduced ? "instant" : "smooth");
        assert.ok(events.some((e) => e.type === "click" && e.trusted && !e.control));
        await page.waitForTimeout(400);
        assert.equal(
          await page.evaluate(() => window.__transportScrolls.length),
          1,
          "later native timeupdates must not duplicate the follow",
        );
      } finally {
        await page.evaluate(() => window.__restoreTransportProbe());
      }
      log("post-crossover-transport-drag-resumes-deferred-follow-once", {
        reduced,
        forced,
        opened,
        deferred,
        released,
        calls,
        events,
      });
    }
  }
  await page.emulateMedia({ reducedMotion: "reduce" });

  await nativeSeek(finalStart - 2.5);
  await block(timing.chunks.length - 1);
  await page.waitForTimeout(250);
  await open();
  await block(timing.chunks.length);
  await page.waitForTimeout(300);
  const beforeScrub = await state();
  const slider = await page
    .locator('.p0-capsule [role=slider][aria-label="播放进度"]:visible')
    .boundingBox();
  await page.mouse.move(
    slider.x + slider.width * 0.55,
    slider.y + slider.height / 2,
  );
  await page.mouse.down();
  await page.mouse.move(
    slider.x + slider.width * 0.92,
    slider.y + slider.height / 2,
    { steps: 8 },
  );
  await page.waitForTimeout(250);
  const duringScrub = await state();
  assert.equal(duringScrub.scroll, beforeScrub.scroll);
  assert.ok(duringScrub.time > finalStart);
  await page.mouse.up();
  await page.waitForTimeout(450);
  const afterScrub = await state();
  assert.ok(Math.abs(afterScrub.railTop - afterScrub.comfortable) <= 2);
  assert.equal(afterScrub.hold, false);
  log("pending-crossover-native-scrub-stays-until-real-release", {
    beforeScrub,
    duringScrub,
    afterScrub,
  });

  // Independent native-clock probe: Escape occurs in the same task as seeking,
  // before the browser delivers seeking or React samples the new position.
  await nativeSeek(timing.chunks[1].start_ms / 1000 - 2.5);
  await block(1);
  await page.waitForTimeout(250);
  await open();
  await block(2);
  const immediate = await page.evaluate((time) => {
    const main = document.querySelector(".section-main"),
      media = document.querySelector("audio:not([data-preview-audio])");
    const before = main.scrollTop;
    media.currentTime = time;
      document.activeElement.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    return {
      before,
      after: main.scrollTop,
      seeking: media.seeking,
      time: media.currentTime,
    };
  }, finalStart + 1);
  assert.equal(immediate.after, immediate.before);
  assert.equal(immediate.seeking, true);
  await block(timing.chunks.length);
  await page.waitForTimeout(250);
  log("same-task-native-seek-before-Escape-never-follows-stale-cue", immediate);

  await page.evaluate(() => {
    window.__scrollCalls = [];
    const main = document.querySelector(".section-main"),
      original = main.scrollTo.bind(main);
    main.scrollTo = (...args) => {
      window.__scrollCalls.push(args[0]);
      original(...args);
    };
    window.__restoreScroll = () => {
      main.scrollTo = original;
    };
  });
  for (const target of [0, 0]) {
    await page
      .locator(".rl-body p[data-start]")
      .nth(target)
      .evaluate((p) => p.focus({ preventScroll: true }));
    await page.evaluate(() => {
      window.__scrollCalls = [];
    });
    await page.keyboard.press("Enter");
    await block(1);
    await page.waitForTimeout(250);
    const calls = await page.evaluate(() => window.__scrollCalls);
    assert.equal(calls.length, 1, JSON.stringify(calls));
    log("trusted-Enter-single-program-scroll", { target, calls });
  }
  await page.evaluate(() => window.__restoreScroll());

  // End the actual generated MP3 and let PlayerEngine hand off automatically.
  await nativeSeek(finalStart + 0.1);
  await block(timing.chunks.length);
  await page.waitForTimeout(250);
  await open();
  await page.locator(".rl-pill").focus();
  const reader = await page.locator(".rl-body").elementHandle();
  const durationBeforeHandoff = await audio().evaluate((a) => {
    const d = a.duration;
    a.currentTime = d - 1;
    return d;
  });
  await page.locator(".player-waiting").waitFor({ timeout: 10000 });
  assert.equal(await row.count(), 0);
  assert.equal(
    await reader.evaluate(
      (n) =>
        n.isConnected &&
        (n === document.activeElement || n.contains(document.activeElement)),
    ),
    true,
  );
  log("real-audio-automatic-handoff-restores-focused-pill-in-place", {
    duration: durationBeforeHandoff,
  });
  await page.getByRole("button", { name: "播放本节", exact: true }).click();
  await page.waitForFunction(
    () => !document.querySelector("audio:not([data-preview-audio])").paused,
  );
  await nativeSeek(finalStart + 0.1);
  await block(timing.chunks.length);
  await page.waitForTimeout(250);

  await nativeSeek(finalStart - 2.5);
  await block(timing.chunks.length - 1);
  await page.waitForTimeout(200);
  await open();
  await block(timing.chunks.length);
  await main.hover();
  await page.mouse.wheel(0, 100);
  await rejoin().waitFor();
  await page.waitForTimeout(250);
  const manual = await position();
  await page.keyboard.press("Escape");
  await page.waitForTimeout(250);
  assert.ok(Math.abs((await position()) - manual) <= 1);
  await rejoin().click();
  await page.waitForTimeout(250);
  log("manual-scroll-cancels-deferred-follow");

  await open();
  await page.locator(".rl-pill").hover();
  await page.locator(".rl-pill").focus();
  await page.waitForTimeout(3500);
  await page.mouse.move(0, 0);
  await page.waitForTimeout(800);
  assert.equal(await row.count(), 1, "focus still protects after hover ends");
  await main.focus();
  await page.waitForTimeout(3300);
  assert.equal(
    await row.count(),
    1,
    "fresh four seconds after both protections end",
  );
  await page.waitForTimeout(950);
  assert.equal(await row.count(), 0);
  log("pill-expiry-restarts-after-hover-and-focus-end");

  await supportedTail();
  async function supportedTail() {
  await toggle().click();
  const duration = await audio().evaluate((a) => a.duration);
  const end = Math.floor((duration - 8) * 1000);
  assert.ok(end > timing.chunks.at(-1).start_ms);
  await page.route("**/api/v1/audio/*/timings*", async (route) => {
    if(new URL(route.request().url()).searchParams.get('format')!=='stored-chunks-v1')return route.fulfill({status:404,contentType:'application/json',body:'{}'});
    const response = await route.fetch(),
      body = await response.json();
    await route.fulfill({
      response,
      json: {
        ...body,
        chunks: body.chunks.map((c, i, all) =>
          i === all.length - 1 ? { ...c, end_ms: end } : c,
        ),
      },
    });
  });
  await toggle().click();
  await nativeSeek(end / 1000 - 2);
  await block(timing.chunks.length);
  await page.waitForTimeout(200);
  await main.hover();
  await page.mouse.wheel(0, 500);
  await rejoin().waitFor();
  await rejoin().focus();
  await page.waitForFunction(() => !document.querySelector(".rl-block"));
  assert.equal(await rejoin().count(), 0);
  assert.equal(
    await page.evaluate(() => document.activeElement.matches(".rl-body")),
    true,
  );
  assert.equal(
    await page.locator(".rl-body").getAttribute("aria-label"),
    "正文，跟读已打开。方向键选择段落，Enter 从这里播放",
  );
  await page.mouse.wheel(0, 50);
  await page.waitForTimeout(300); // Let the trusted wheel's compositor scroll settle.
  assert.equal(
    await rejoin().count(),
    0,
    "native supported tail has no rejoin target",
  );
  const tail = await state();
  // Click an already published control after the native clock loses its cue,
  // synchronously before React receives the next timeupdate.
  await nativeSeek(end / 1000 - 5);
  await page.waitForFunction(() => !!document.querySelector(".rl-block"));
  await rejoin().waitFor();
  const staleBefore = await position();
  await page.evaluate(
    (tail) => {
      const b = document.querySelector(".rl-rejoin");
      b.focus({ preventScroll: true });
      document.querySelector("audio:not([data-preview-audio])").currentTime =
        tail;
      b.click();
    },
    end / 1000 + 1,
  );
  await page.waitForTimeout(300);
  const staleAfter = await position();
  assert.ok(
    Math.abs(staleAfter - staleBefore) <= 1,
    JSON.stringify({ staleBefore, staleAfter, state: await state() }),
  );
  assert.equal(
    await page.evaluate(() => document.activeElement.matches(".rl-body")),
    true,
  );
  assert.equal(await page.locator('.sr[role="status"]').innerText(), "");
  await nativeSeek(end / 1000 - 6);
  await page.waitForFunction(() => !!document.querySelector(".rl-block"));
  await rejoin().waitFor();
  const focusingBefore = await position();
  await page
    .locator(".rl-block")
    .first()
    .evaluate(
      (p, tail) => {
        p.addEventListener(
          "focus",
          () => {
            document.querySelector(
              "audio:not([data-preview-audio])",
            ).currentTime = tail;
          },
          { once: true },
        );
      },
      end / 1000 + 1,
    );
  await rejoin().click();
  await page.waitForTimeout(250);
  assert.ok(Math.abs((await position()) - focusingBefore) <= 1);
  assert.equal(
    await page.evaluate(() => document.activeElement.matches(".rl-body")),
    true,
  );
  assert.equal(await page.locator('.sr[role="status"]').innerText(), "");
  log("cue-vanishing-during-rejoin-focus-preserves-reader-without-success");
  log(
    "native-supported-tail-and-stale-rejoin-preserve-reader-focus-without-success",
    {
      duration,
      originalEnd: timing.chunks.at(-1).end_ms,
      controlledEnd: end,
      tail,
    },
  );
  await page.unroute("**/api/v1/audio/*/timings*");
  await toggle().click();
  await nativeSeek(timing.chunks[1].start_ms / 1000 + 0.1);
  await toggle().click();
  await block(2);
  // Real rejoin with reduced motion focuses a real cue, owns the scroll and
  // leaves playback running. Toggling cleared the previous manual hold.
  await main.hover();
  await page.mouse.wheel(0, 500);
  await rejoin().waitFor();
  await rejoin().click();
  await page.waitForTimeout(250);
  assert.equal(
    await page.evaluate(() => document.activeElement.matches(".rl-block")),
    true,
  );
  assert.equal(await rejoin().count(), 0);
  log("genuine-rejoin-under-reduced-motion-focuses-cue-without-hold");
  await page.emulateMedia({ reducedMotion: "no-preference" });
  }
};
